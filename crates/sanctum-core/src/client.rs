//! The app side of a runner: launch it, authenticate it, exchange messages.
//!
//! A runner is the process that compiles and runs one HolyC program
//! (`sanctum-runner`). How it is started is platform policy, supplied as a
//! [`RunnerLauncher`]: a child process on desktop ([`ChildLauncher`]), a
//! separate Android process elsewhere. Every runner connects back over an
//! authenticated localhost socket using [`crate::protocol`].

use crate::protocol;
use std::io::{self, BufRead, BufReader, Read};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// How long a runner may take to connect after launch.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// How long a runner may take to exit after Stop before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub enum RunnerEvent {
    Status(String),
    Frame {
        sequence: u64,
        width: u32,
        height: u32,
        indexed: Vec<u8>,
    },
    Menu(Option<String>),
    Log(String),
    Warning(String),
    Error(String),
    Exited(bool),
}

/// Everything a launcher needs to start one runner.
pub struct LaunchRequest<'a> {
    pub entry: &'a Path,
    pub templeos_root: Option<&'a Path>,
    pub data_root: &'a Path,
    /// Address the runner must connect to.
    pub address: SocketAddr,
    /// Secret the runner must present in its HELLO message.
    pub token: &'a str,
}

/// Starts runners. Implemented per platform.
pub trait RunnerLauncher {
    fn launch(&self, request: &LaunchRequest<'_>) -> io::Result<Box<dyn RunnerProcess>>;
}

/// A started runner, as seen by its launcher.
pub trait RunnerProcess: Send {
    /// Whether the runner has ended. Launchers that cannot observe this may
    /// return `false`: a closed connection also ends the session.
    fn has_exited(&mut self) -> io::Result<bool>;
    /// End the runner forcefully.
    fn kill(&mut self);
    /// Output streams to forward as log lines (`true` marks stderr).
    fn take_output(&mut self) -> Vec<(Box<dyn Read + Send>, bool)> {
        Vec::new()
    }
}

/// Desktop launcher: runs `<executable> --runner <entry>` as a child process.
pub struct ChildLauncher {
    executable: PathBuf,
}

impl ChildLauncher {
    pub fn new(executable: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
        }
    }

    /// Re-run the current executable in runner mode.
    pub fn current_exe() -> io::Result<Self> {
        Ok(Self::new(std::env::current_exe()?))
    }
}

impl RunnerLauncher for ChildLauncher {
    fn launch(&self, request: &LaunchRequest<'_>) -> io::Result<Box<dyn RunnerProcess>> {
        let mut command = Command::new(&self.executable);
        command
            .arg(protocol::RUNNER_FLAG)
            .arg(request.entry)
            .env(protocol::ENV_ADDRESS, request.address.to_string())
            .env(protocol::ENV_TOKEN, request.token)
            .env(protocol::ENV_DATA_DIR, request.data_root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(root) = request.templeos_root {
            command.env(protocol::ENV_TEMPLEOS_ROOT, root);
        } else {
            command.env_remove(protocol::ENV_TEMPLEOS_ROOT);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        Ok(Box::new(ChildProcess(command.spawn()?)))
    }
}

struct ChildProcess(Child);

impl RunnerProcess for ChildProcess {
    fn has_exited(&mut self) -> io::Result<bool> {
        Ok(self.0.try_wait()?.is_some())
    }

    fn kill(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }

    fn take_output(&mut self) -> Vec<(Box<dyn Read + Send>, bool)> {
        let mut streams: Vec<(Box<dyn Read + Send>, bool)> = Vec::new();
        if let Some(stdout) = self.0.stdout.take() {
            streams.push((Box::new(stdout), false));
        }
        if let Some(stderr) = self.0.stderr.take() {
            streams.push((Box::new(stderr), true));
        }
        streams
    }
}

pub struct RunnerSession {
    process: Box<dyn RunnerProcess>,
    writer: Arc<Mutex<TcpStream>>,
    events: mpsc::Receiver<RunnerEvent>,
    connected: Arc<AtomicBool>,
    stopping_since: Option<Instant>,
}

impl RunnerSession {
    /// Launch a runner for `entry` and wait until it has authenticated.
    pub fn launch(
        launcher: &dyn RunnerLauncher,
        entry: &Path,
        templeos_root: Option<&Path>,
        data_root: &Path,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let token = Uuid::new_v4().to_string();
        let mut process = launcher.launch(&LaunchRequest {
            entry,
            templeos_root,
            data_root,
            address: listener.local_addr()?,
            token: &token,
        })?;
        let stream = match accept_runner(&listener, process.as_mut(), &token) {
            Ok(stream) => stream,
            Err(error) => {
                process.kill();
                return Err(error);
            }
        };
        let (tx, events) = mpsc::channel();
        let connected = Arc::new(AtomicBool::new(true));
        let reader = stream.try_clone()?;
        let event_tx = tx.clone();
        let reader_connected = connected.clone();
        thread::spawn(move || {
            read_events(reader, event_tx);
            reader_connected.store(false, Ordering::Release);
        });
        for (stream, is_stderr) in process.take_output() {
            spawn_log_reader(stream, tx.clone(), is_stderr);
        }
        Ok(Self {
            process,
            writer: Arc::new(Mutex::new(stream)),
            events,
            connected,
            stopping_since: None,
        })
    }

    pub fn try_recv(&self) -> Option<RunnerEvent> {
        self.events.try_recv().ok()
    }

    fn send(&self, kind: u8, payload: &[u8]) -> io::Result<()> {
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        protocol::write_message(&mut *writer, kind, payload)
    }

    pub fn send_key(&self, ch: i64, scan: i64) -> io::Result<()> {
        self.send(protocol::KEY, &protocol::encode_key(ch, scan))
    }

    pub fn send_mouse(&self, x: i64, y: i64, left: bool, right: bool) -> io::Result<()> {
        self.send(protocol::MOUSE, &protocol::encode_mouse(x, y, left, right))
    }

    pub fn set_muted(&self, muted: bool) -> io::Result<()> {
        self.send(protocol::MUTE, &[u8::from(muted)])
    }

    /// Ask the program to stop. It is killed if it has not ended after a
    /// short grace period (see [`Self::update_lifecycle`]).
    pub fn stop(&mut self) -> io::Result<()> {
        if self.stopping_since.is_none() {
            self.send(protocol::STOP, &[])?;
            self.stopping_since = Some(Instant::now());
        }
        Ok(())
    }

    /// `Ok(true)` while the runner is alive. Once this returns `Ok(false)`,
    /// every event the runner sent is already available from `try_recv`.
    pub fn update_lifecycle(&mut self) -> io::Result<bool> {
        if !self.connected.load(Ordering::Acquire) || self.process.has_exited()? {
            return Ok(false);
        }
        if self
            .stopping_since
            .is_some_and(|started| started.elapsed() >= STOP_GRACE)
        {
            self.kill();
            return Ok(false);
        }
        Ok(true)
    }

    pub fn kill(&mut self) {
        self.process.kill();
    }
}

impl Drop for RunnerSession {
    fn drop(&mut self) {
        self.kill();
    }
}

fn spawn_log_reader(stream: Box<dyn Read + Send>, tx: mpsc::Sender<RunnerEvent>, error: bool) {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            let count = reader.read_until(b'\n', &mut bytes).unwrap_or(0);
            if count == 0 {
                break;
            }
            let text = holyc_syntax::decode_cp437(&bytes);
            let event = if error && text.starts_with("Sanctum audio unavailable:") {
                RunnerEvent::Warning(text)
            } else if error {
                RunnerEvent::Error(text)
            } else {
                RunnerEvent::Log(text)
            };
            if tx.send(event).is_err() {
                break;
            }
        }
    });
}

fn read_events(mut stream: TcpStream, tx: mpsc::Sender<RunnerEvent>) {
    while let Ok((kind, payload)) = protocol::read_message(&mut stream) {
        let event = match kind {
            protocol::STATUS => RunnerEvent::Status(String::from_utf8_lossy(&payload).into_owned()),
            protocol::FRAME => decode_frame(payload),
            protocol::MENU => RunnerEvent::Menu(
                (!payload.is_empty()).then(|| String::from_utf8_lossy(&payload).into_owned()),
            ),
            protocol::LOG => RunnerEvent::Log(String::from_utf8_lossy(&payload).into_owned()),
            protocol::ERROR => RunnerEvent::Error(String::from_utf8_lossy(&payload).into_owned()),
            protocol::EXITED => RunnerEvent::Exited(payload.first() == Some(&1)),
            _ => RunnerEvent::Error("runner sent an unknown message".into()),
        };
        if tx.send(event).is_err() {
            break;
        }
    }
}

fn decode_frame(mut payload: Vec<u8>) -> RunnerEvent {
    let invalid = || RunnerEvent::Error("runner sent an invalid frame".into());
    let Some(header) = payload.get(..16) else {
        return invalid();
    };
    let sequence = u64::from_le_bytes(header[..8].try_into().unwrap());
    let width = u32::from_le_bytes(header[8..12].try_into().unwrap());
    let height = u32::from_le_bytes(header[12..16].try_into().unwrap());
    let pixels = (width as usize).checked_mul(height as usize);
    if pixels != Some(payload.len() - 16) {
        return invalid();
    }
    // Reuse the payload allocation for the pixels.
    payload.drain(..16);
    RunnerEvent::Frame {
        sequence,
        width,
        height,
        indexed: payload,
    }
}

fn accept_runner(
    listener: &TcpListener,
    process: &mut dyn RunnerProcess,
    token: &str,
) -> io::Result<TcpStream> {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "runner connection timed out",
                    ));
                }
                if process.has_exited()? {
                    return Err(io::Error::other("runner exited before connecting"));
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error),
        }
    };
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    let (kind, hello) = protocol::read_message(&mut stream)?;
    if kind != protocol::HELLO || hello != protocol::hello_payload(token) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "runner authentication failed",
        ));
    }
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_must_match_their_declared_size() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&7_u64.to_le_bytes());
        payload.extend_from_slice(&2_u32.to_le_bytes());
        payload.extend_from_slice(&2_u32.to_le_bytes());
        payload.extend_from_slice(&[1, 2, 3, 4]);
        match decode_frame(payload.clone()) {
            RunnerEvent::Frame {
                sequence, indexed, ..
            } => {
                assert_eq!(sequence, 7);
                assert_eq!(indexed, [1, 2, 3, 4]);
            }
            other => panic!("unexpected {other:?}"),
        }
        payload.pop();
        assert!(matches!(decode_frame(payload), RunnerEvent::Error(_)));
        assert!(matches!(decode_frame(vec![0; 8]), RunnerEvent::Error(_)));
    }
}
