//! Per-run host state: what one HolyC program shares with the outside world.
//!
//! A [`HostSession`] is created for each program run and holds its input
//! queue, mouse, published frames, refresh pacing and bound globals. The
//! program reaches it through the native `tos_*` functions (via [`current`]);
//! a host such as the Sanctum runner holds an `Arc` to the same session to
//! feed input and read frames. Because the state lives in one object made
//! fresh for each run, nothing has to be reset field by field between runs.
//!
//! One session is installed per process at a time (the runner runs one
//! program per process). Remaining process-wide runtime state — exception
//! delivery, background-task bookkeeping, audio, the screen DC — still lives
//! in its own modules.

use crate::{FrameSnapshot, HostMode};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, Instant};
use tos_abi::CMsStateGlbls;

/// TempleOS's window manager updates at 30000/1001 Hz and `Refresh` waits for
/// the next update. Games rely on that for their speed.
const WINMGR_PERIOD: Duration = Duration::from_nanos(1_001_000_000 / 30);

pub struct HostSession {
    mode: HostMode,
    keys: Mutex<VecDeque<(i64, i64)>>,
    frame: Mutex<FrameSnapshot>,
    /// Signalled whenever a new frame snapshot is published.
    frame_ready: Condvar,
    frames_presented: AtomicUsize,
    pacing_epoch: Instant,
    /// Nanoseconds after `pacing_epoch` at which the next `Refresh` may return.
    next_refresh: AtomicU64,
    mouse_x: AtomicI64,
    mouse_y: AtomicI64,
    mouse_buttons: AtomicU8,
    /// Addresses of the program's `ms` and `winmgr` globals, once bound.
    ms_global: AtomicUsize,
    winmgr_global: AtomicUsize,
}

impl HostSession {
    pub fn new(mode: HostMode) -> Arc<Self> {
        Arc::new(Self {
            mode,
            keys: Mutex::new(VecDeque::new()),
            frame: Mutex::new(FrameSnapshot::default()),
            frame_ready: Condvar::new(),
            frames_presented: AtomicUsize::new(0),
            pacing_epoch: Instant::now(),
            next_refresh: AtomicU64::new(0),
            mouse_x: AtomicI64::new(0),
            mouse_y: AtomicI64::new(0),
            mouse_buttons: AtomicU8::new(0),
            ms_global: AtomicUsize::new(0),
            winmgr_global: AtomicUsize::new(0),
        })
    }

    pub fn mode(&self) -> HostMode {
        self.mode
    }

    /// Whether input comes from a user (as opposed to a headless test run).
    pub fn interactive(&self) -> bool {
        self.mode != HostMode::Headless
    }

    // ------------------------------------------------------------ input

    pub fn push_key_event(&self, ch: i64, scan_code: i64) {
        self.keys().push_back((ch, scan_code));
    }

    pub(crate) fn pop_key_event(&self) -> Option<(i64, i64)> {
        self.keys().pop_front()
    }

    fn keys(&self) -> MutexGuard<'_, VecDeque<(i64, i64)>> {
        self.keys.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ask the program to stop: Esc for programs that poll keys, plus an
    /// exception and background-task cancellation for those that don't.
    pub fn request_exit(&self) {
        self.push_key_event(0x1b, 0);
        tos_runtime::request_throw(0x1b);
        tos_runtime::cancel_background_tasks();
    }

    pub fn set_mouse(&self, x: i64, y: i64, left: bool, right: bool) {
        self.mouse_x.store(x, Ordering::Release);
        self.mouse_y.store(y, Ordering::Release);
        self.mouse_buttons
            .store(u8::from(left) | (u8::from(right) << 1), Ordering::Release);
        self.write_bound_mouse();
    }

    pub(crate) fn write_bound_mouse(&self) {
        let address = self.ms_global.load(Ordering::Acquire);
        if address == 0 {
            return;
        }
        let ms = address as *mut CMsStateGlbls;
        let buttons = self.mouse_buttons.load(Ordering::Acquire);
        // The address was bound from the running program's globals and is
        // cleared by `unbind_globals` before that memory can go away.
        unsafe {
            (*ms).pos.x = self.mouse_x.load(Ordering::Acquire);
            (*ms).pos.y = self.mouse_y.load(Ordering::Acquire);
            (*ms).lb = buttons & 1;
            (*ms).rb = (buttons >> 1) & 1;
            (*ms).show = 1;
        }
    }

    // ------------------------------------------------------------ globals

    pub(crate) fn bind_ms(&self, address: usize) {
        self.ms_global.store(address, Ordering::Release);
        self.write_bound_mouse();
    }

    pub(crate) fn bind_winmgr(&self, address: usize) {
        self.winmgr_global.store(address, Ordering::Release);
    }

    pub(crate) fn unbind_globals(&self) {
        self.ms_global.store(0, Ordering::Release);
        self.winmgr_global.store(0, Ordering::Release);
    }

    /// Count one window-manager update in the program's `winmgr.updates`.
    pub(crate) fn advance_window_update(&self) {
        let address = self.winmgr_global.load(Ordering::Acquire);
        if address != 0 {
            let updates = address as *mut i64;
            unsafe {
                updates.write_unaligned(updates.read_unaligned().wrapping_add(1));
            }
        }
    }

    // ------------------------------------------------------------ frames

    pub fn frames_presented(&self) -> usize {
        self.frames_presented.load(Ordering::Acquire)
    }

    /// Reserve the sequence number of the next published frame.
    pub(crate) fn next_frame_sequence(&self) -> u64 {
        self.frames_presented.fetch_add(1, Ordering::AcqRel) as u64 + 1
    }

    /// Publish a frame: copy `indexed` into the shared snapshot (reusing its
    /// buffer) and wake waiting readers.
    pub(crate) fn publish_frame(
        &self,
        sequence: u64,
        width: u32,
        height: u32,
        indexed: &[u8],
        menu: Option<Vec<u8>>,
    ) {
        {
            let mut snapshot = self.frame_lock();
            snapshot.sequence = sequence;
            snapshot.width = width;
            snapshot.height = height;
            snapshot.indexed.clear();
            snapshot.indexed.extend_from_slice(indexed);
            snapshot.menu = menu;
        }
        self.frame_ready.notify_all();
    }

    fn frame_lock(&self) -> MutexGuard<'_, FrameSnapshot> {
        self.frame.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait up to `timeout` for a frame newer than `sequence`, then run `read`
    /// on it while the snapshot is locked. This avoids copying the
    /// framebuffer for consumers that immediately serialize it.
    pub fn with_frame_after<R>(
        &self,
        sequence: u64,
        timeout: Duration,
        read: impl FnOnce(&FrameSnapshot) -> R,
    ) -> Option<R> {
        let guard = self.frame_lock();
        let (guard, _) = self
            .frame_ready
            .wait_timeout_while(guard, timeout, |snapshot| snapshot.sequence <= sequence)
            .unwrap_or_else(PoisonError::into_inner);
        (guard.sequence > sequence).then(|| read(&guard))
    }

    pub fn frame_snapshot_after(&self, sequence: u64) -> Option<FrameSnapshot> {
        let snapshot = self.frame_lock();
        (snapshot.sequence > sequence).then(|| snapshot.clone())
    }

    /// The last published frame through the standard TempleOS palette.
    pub fn framebuffer_rgb(&self) -> Vec<u8> {
        let snapshot = self.frame_lock();
        let mut rgb = Vec::with_capacity(snapshot.indexed.len() * 3);
        for &pixel in &snapshot.indexed {
            rgb.extend_from_slice(&tos_gr::palette_rgb(pixel));
        }
        rgb
    }

    /// Sleep until the next window-manager update, like TempleOS's `Refresh`.
    /// Headless runs (tests, compile checks) are never paced.
    pub(crate) fn pace_refresh(&self) {
        if self.mode == HostMode::Headless {
            return;
        }
        let period = WINMGR_PERIOD.as_nanos() as u64;
        let now = self.pacing_epoch.elapsed().as_nanos() as u64;
        let next = self.next_refresh.load(Ordering::Acquire);
        // Resynchronize after a stall instead of returning immediately for
        // every missed update.
        let target = if next == 0 || now > next.saturating_add(period) {
            now
        } else {
            next
        };
        self.next_refresh
            .store(target.saturating_add(period), Ordering::Release);
        if target > now {
            std::thread::sleep(Duration::from_nanos(target - now));
        }
    }
}

static CURRENT: RwLock<Option<Arc<HostSession>>> = RwLock::new(None);

/// Make `session` the one the program's native calls use.
pub fn install(session: Arc<HostSession>) {
    *CURRENT.write().unwrap_or_else(PoisonError::into_inner) = Some(session);
}

/// The installed session. Outside a run (unit tests calling `tos_*`
/// functions directly) a headless session is created on first use.
pub fn current() -> Arc<HostSession> {
    if let Some(session) = CURRENT
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        return session.clone();
    }
    let mut slot = CURRENT.write().unwrap_or_else(PoisonError::into_inner);
    slot.get_or_insert_with(|| HostSession::new(HostMode::Headless))
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_do_not_share_input_or_frames() {
        let first = HostSession::new(HostMode::External);
        let second = HostSession::new(HostMode::External);
        first.push_key_event(1, 2);
        let sequence = first.next_frame_sequence();
        first.publish_frame(sequence, 1, 1, &[7], None);
        assert_eq!(second.pop_key_event(), None);
        assert_eq!(second.frames_presented(), 0);
        assert!(second.frame_snapshot_after(0).is_none());
        assert_eq!(first.pop_key_event(), Some((1, 2)));
        assert_eq!(
            first.with_frame_after(0, Duration::ZERO, |frame| frame.indexed.clone()),
            Some(vec![7])
        );
    }
}
