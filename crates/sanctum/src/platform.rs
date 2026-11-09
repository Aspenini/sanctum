//! What the UI needs from the platform it runs on.
//!
//! The UI is shared by desktop and Android. Anything that differs between
//! them — how a file is picked, how a program's runner is started — comes in
//! through [`Platform`], so the UI has no platform-specific code paths.

use sanctum_core::client::RunnerLauncher;
use std::path::PathBuf;

/// What a pick is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PickKind {
    LibraryFolder,
    TempleOsFolder,
    HolyCFile,
    CoverImage,
}

/// Receives a picked path, or `None` if the user cancelled.
pub type PickResult = Box<dyn FnOnce(Option<PathBuf>)>;

/// Lets the user choose a file or folder.
pub trait Picker {
    /// Start a pick. `deliver` runs on the UI thread, either before `pick`
    /// returns (modal desktop dialogs) or later (Android).
    fn pick(&self, kind: PickKind, deliver: PickResult);
}

pub struct Platform {
    pub launcher: Box<dyn RunnerLauncher>,
    pub picker: Box<dyn Picker>,
}

#[cfg(not(target_os = "android"))]
mod desktop {
    use super::*;
    use sanctum_core::client::ChildLauncher;

    /// Native file dialogs.
    pub struct DialogPicker;

    impl Picker for DialogPicker {
        fn pick(&self, kind: PickKind, deliver: PickResult) {
            let dialog = rfd::FileDialog::new();
            let path = match kind {
                PickKind::LibraryFolder | PickKind::TempleOsFolder => dialog.pick_folder(),
                PickKind::HolyCFile => dialog.add_filter("HolyC", &["HC", "hc"]).pick_file(),
                PickKind::CoverImage => dialog
                    .add_filter("Image", &["png", "jpg", "jpeg"])
                    .pick_file(),
            };
            deliver(path);
        }
    }

    impl Platform {
        /// Desktop: native dialogs, and runners as child processes of this
        /// executable (`--runner`).
        pub fn desktop() -> std::io::Result<Self> {
            Ok(Self {
                launcher: Box::new(ChildLauncher::current_exe()?),
                picker: Box::new(DialogPicker),
            })
        }
    }
}

#[cfg(not(target_os = "android"))]
pub use desktop::DialogPicker;
