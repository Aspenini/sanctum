#![cfg_attr(windows, windows_subsystem = "windows")]

use sanctum_core::protocol::RUNNER_FLAG;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    // The same executable is its own runner: the UI re-launches it with
    // `--runner <entry>` so each HolyC program gets an isolated process.
    if args.next().as_deref() == Some(std::ffi::OsStr::new(RUNNER_FLAG)) {
        let Some(entry) = args.next().map(PathBuf::from) else {
            std::process::exit(2)
        };
        if let Err(error) = sanctum_runner::run_child(entry) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    sanctum::app::run(sanctum::platform::Platform::desktop()?)?;
    Ok(())
}
