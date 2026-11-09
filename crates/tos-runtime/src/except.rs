//! HolyC `try`/`throw`/`catch` as a host-side exception flag.
//!
//! Generated code checks for a pending exception after calls. A pending throw
//! from another thread (Stop, tests) is taken on the HolyC thread at that check.
//!
//! The check is two-tiered: generated code first loads [`EXCEPT_HINT`]
//! directly, which is non-zero whenever any thread may have an active or
//! pending exception, and only then calls `tos_HasExcept` for the exact,
//! per-thread answer. The common no-exception path is a single load.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};

thread_local! {
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static CODE: Cell<i64> = const { Cell::new(0) };
}

static PENDING: AtomicBool = AtomicBool::new(false);
static PENDING_CODE: AtomicI64 = AtomicI64::new(0);

/// Count of threads with an active exception plus one for a pending throw.
/// It is a conservative hint: zero means no thread can observe an exception.
static EXCEPT_HINT: AtomicUsize = AtomicUsize::new(0);

/// Address of the exception hint, imported by generated code as data.
pub fn except_hint_address() -> *const u8 {
    EXCEPT_HINT.as_ptr().cast_const().cast()
}

fn set_active(active: bool) {
    if ACTIVE.replace(active) != active {
        if active {
            EXCEPT_HINT.fetch_add(1, Ordering::AcqRel);
        } else {
            // Saturate: `reset` may have cleared the count while a thread
            // still had an exception active.
            let _ = EXCEPT_HINT.try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                Some(count.saturating_sub(1))
            });
        }
    }
}

pub fn reset() {
    ACTIVE.set(false);
    CODE.set(0);
    PENDING.store(false, Ordering::Release);
    PENDING_CODE.store(0, Ordering::Release);
    EXCEPT_HINT.store(0, Ordering::Release);
}

pub fn request_throw(ch: i64) {
    PENDING_CODE.store(ch, Ordering::Release);
    if !PENDING.swap(true, Ordering::AcqRel) {
        EXCEPT_HINT.fetch_add(1, Ordering::AcqRel);
    }
}

fn take_pending() {
    // Plain load first: the swap is an atomic read-modify-write that every
    // check would otherwise pay for.
    if !PENDING.load(Ordering::Acquire) || !PENDING.swap(false, Ordering::AcqRel) {
        return;
    }
    let _ = EXCEPT_HINT.try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
        Some(count.saturating_sub(1))
    });
    if !ACTIVE.get() {
        CODE.set(PENDING_CODE.load(Ordering::Acquire));
        set_active(true);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn tos_Throw(ch: i64) {
    CODE.set(ch);
    set_active(true);
}

#[unsafe(no_mangle)]
pub extern "C" fn tos_HasExcept() -> i64 {
    take_pending();
    i64::from(ACTIVE.get())
}

#[unsafe(no_mangle)]
pub extern "C" fn tos_ClearExcept() {
    set_active(false);
}

#[unsafe(no_mangle)]
pub extern "C" fn tos_ExceptCh() -> i64 {
    take_pending();
    CODE.get()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // The exception state is process-wide; keep these tests from interleaving.
    static LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn throw_is_visible_until_cleared() {
        let _guard = LOCK.lock().unwrap_or_else(|error| error.into_inner());
        reset();
        tos_Throw(7);
        assert_eq!(tos_HasExcept(), 1);
        assert_eq!(tos_ExceptCh(), 7);
        assert!(EXCEPT_HINT.load(Ordering::Acquire) > 0);
        tos_ClearExcept();
        assert_eq!(tos_HasExcept(), 0);
        reset();
    }

    #[test]
    fn pending_throw_is_taken_on_the_checking_thread() {
        let _guard = LOCK.lock().unwrap_or_else(|error| error.into_inner());
        reset();
        request_throw(11);
        assert!(EXCEPT_HINT.load(Ordering::Acquire) > 0);
        assert_eq!(tos_HasExcept(), 1);
        assert_eq!(tos_ExceptCh(), 11);
        tos_ClearExcept();
        assert_eq!(tos_HasExcept(), 0);
        reset();
    }
}
