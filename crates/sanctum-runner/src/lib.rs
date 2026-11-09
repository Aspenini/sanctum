//! The runner: compiles one HolyC program and runs it against the TempleOS
//! compatibility layer, streaming frames to the app and taking input from it.
//!
//! A runner owns its whole process: the compatibility runtime keeps
//! process-wide state, and HolyC is unchecked native code. Desktop starts it as
//! `sanctum --runner <entry>` ([`run_child`]); Android starts it in a separate
//! service process ([`run_session`]).

use holyc::CompileOptions;
use sanctum_core::protocol;
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::Duration;
use templeos_compat::{HostMode, HostSession};

/// Where to connect and how to run, as passed by the app.
pub struct SessionConfig {
    pub entry: PathBuf,
    pub address: String,
    pub token: String,
    pub templeos_root: Option<PathBuf>,
    pub data_root: Option<PathBuf>,
}

impl SessionConfig {
    /// Read the configuration a desktop parent passes through the environment.
    pub fn from_env(entry: PathBuf) -> Result<Self, String> {
        let address = std::env::var(protocol::ENV_ADDRESS).map_err(|_| "missing runner address")?;
        let token = std::env::var(protocol::ENV_TOKEN).map_err(|_| "missing runner token")?;
        Ok(Self {
            entry,
            address,
            token,
            templeos_root: std::env::var_os(protocol::ENV_TEMPLEOS_ROOT).map(PathBuf::from),
            data_root: std::env::var_os(protocol::ENV_DATA_DIR)
                .map(PathBuf::from)
                .filter(|path| !path.as_os_str().is_empty()),
        })
    }
}

/// Entry point for `sanctum --runner <entry>`.
pub fn run_child(entry: PathBuf) -> Result<(), String> {
    run_session(SessionConfig::from_env(entry)?)
}

/// Connect to the app, compile and run the program, and report the outcome.
pub fn run_session(config: SessionConfig) -> Result<(), String> {
    let SessionConfig {
        entry,
        address,
        token,
        templeos_root,
        data_root,
    } = config;
    templeos_compat::host::set_data_root(data_root);
    let stream = TcpStream::connect(address).map_err(|error| error.to_string())?;
    stream
        .set_nodelay(true)
        .map_err(|error| error.to_string())?;
    let mut hello_stream = stream.try_clone().map_err(|error| error.to_string())?;
    // Authenticate before any other message can reach the socket.
    protocol::write_message(
        &mut hello_stream,
        protocol::HELLO,
        &protocol::hello_payload(&token),
    )
    .map_err(|error| error.to_string())?;
    // Ordered control messages go through a writer thread so HolyC never
    // blocks on the GUI. Frames bypass the queue (see the frame thread) and
    // share the socket through this lock, one whole message at a time.
    let socket = Arc::new(Mutex::new(hello_stream));
    let writer_socket = socket.clone();
    let (writer, outbound) = mpsc::sync_channel::<(u8, Vec<u8>)>(64);
    let writer_thread = thread::spawn(move || {
        while let Ok((kind, payload)) = outbound.recv() {
            let mut stream = writer_socket.lock().unwrap_or_else(PoisonError::into_inner);
            if let Err(error) = protocol::write_message(&mut *stream, kind, &payload) {
                eprintln!("runner IPC writer failed: {error}");
                break;
            }
        }
    });

    queue_message(&writer, protocol::STATUS, b"Compiling".to_vec())?;
    queue_message(
        &writer,
        protocol::LOG,
        format!("Compiling {}\n", entry.display()).into_bytes(),
    )?;
    let options = CompileOptions {
        system_root: templeos_root.clone(),
        ..CompileOptions::default()
    };
    let program = match holyc::compile_file(&entry, &options) {
        Ok(program) => program,
        Err(error) => {
            let message = error.to_string();
            let _ = queue_message(&writer, protocol::ERROR, message.clone().into_bytes());
            let _ = queue_message(&writer, protocol::EXITED, vec![0]);
            drop(writer);
            let _ = writer_thread.join();
            return Err(message);
        }
    };
    queue_message(&writer, protocol::LOG, b"Compilation finished\n".to_vec())?;
    templeos_compat::host::set_file_roots(entry.parent().map(PathBuf::from), templeos_root);
    // The program's input queue, mouse and frames. This runner's threads
    // talk to it directly; nothing else in the process shares it.
    let session = HostSession::new(HostMode::External);
    spawn_command_reader(stream, session.clone());
    queue_message(&writer, protocol::STATUS, b"Running".to_vec())?;
    let done = Arc::new(AtomicBool::new(false));
    let frame_thread = spawn_frame_sender(session.clone(), socket, writer.clone(), done.clone());
    let result = holyc::run_program_in(program, session);
    done.store(true, Ordering::Release);
    let _ = frame_thread.join();
    if let Err(error) = &result {
        let _ = queue_message(&writer, protocol::ERROR, error.to_string().into_bytes());
    }
    let _ = queue_message(&writer, protocol::EXITED, vec![u8::from(result.is_ok())]);
    drop(writer);
    let _ = writer_thread.join();
    result.map_err(|error| error.to_string())
}

/// Apply input and control messages from the app. A closed connection
/// stops the program.
fn spawn_command_reader(mut stream: TcpStream, session: Arc<HostSession>) {
    thread::spawn(move || {
        while let Ok((kind, payload)) = protocol::read_message(&mut stream) {
            match kind {
                protocol::KEY => {
                    if let Some((ch, scan)) = protocol::decode_key(&payload) {
                        session.push_key_event(ch, scan);
                    }
                }
                protocol::MOUSE => {
                    if let Some((x, y, left, right)) = protocol::decode_mouse(&payload) {
                        session.set_mouse(x, y, left, right);
                    }
                }
                protocol::STOP => session.request_exit(),
                protocol::MUTE => templeos_compat::host::set_muted(payload.first() == Some(&1)),
                _ => {}
            }
        }
        session.request_exit();
    });
}

/// Send each newly published frame (and menu changes) until `done`.
fn spawn_frame_sender(
    session: Arc<HostSession>,
    socket: Arc<Mutex<TcpStream>>,
    writer: mpsc::SyncSender<(u8, Vec<u8>)>,
    done: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut sequence = 0;
        let mut menu = None;
        let mut payload = Vec::new();
        while !done.load(Ordering::Acquire) {
            // Wake as soon as HolyC publishes a frame. Serializing under the
            // snapshot lock avoids an intermediate copy of the framebuffer.
            let Some(frame_menu) =
                session.with_frame_after(sequence, Duration::from_millis(50), |frame| {
                    sequence = frame.sequence;
                    payload.clear();
                    payload.extend_from_slice(&frame.sequence.to_le_bytes());
                    payload.extend_from_slice(&frame.width.to_le_bytes());
                    payload.extend_from_slice(&frame.height.to_le_bytes());
                    payload.extend_from_slice(&frame.indexed);
                    (frame.menu != menu).then(|| frame.menu.clone())
                })
            else {
                continue;
            };
            // Frames are replaceable: writing directly (rather than queueing)
            // means a slow GUI only delays this thread, never HolyC, and the
            // next frame sent is always the newest one.
            let written = protocol::write_message(
                &mut *socket.lock().unwrap_or_else(PoisonError::into_inner),
                protocol::FRAME,
                &payload,
            );
            if written.is_err() {
                break;
            }
            if let Some(frame_menu) = frame_menu {
                menu = frame_menu;
                let source = menu.as_deref().unwrap_or_default();
                let _ = queue_message(&writer, protocol::MENU, source.to_vec());
            }
        }
    })
}

fn queue_message(
    writer: &mpsc::SyncSender<(u8, Vec<u8>)>,
    kind: u8,
    payload: impl Into<Vec<u8>>,
) -> Result<(), String> {
    writer
        .send((kind, payload.into()))
        .map_err(|_| "runner IPC writer disconnected".to_string())
}
