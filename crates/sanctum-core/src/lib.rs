//! Sanctum's core, shared by every frontend.
//!
//! Nothing here depends on a UI toolkit or on the HolyC compiler: the library
//! model and settings ([`model`]), input mapping ([`controls`]), the runner
//! wire protocol ([`protocol`]), and the app-side runner client ([`client`]).
//! Programs themselves run in `sanctum-runner`, in a process of their own.

pub mod client;
pub mod controls;
pub mod model;
pub mod protocol;
pub mod storage;

pub use model::{LibraryEntry, SanctumConfig, ScaleMode, StorageMode};
pub use protocol::{IndexedFrame, KeyEvent};
