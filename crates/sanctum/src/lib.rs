//! Sanctum's Slint UI, shared by the desktop executable and the Android shell.
//!
//! Platform differences come in through [`platform::Platform`]; the library,
//! settings, input mapping and runner client live in `sanctum-core`.

pub mod app;
pub mod platform;
