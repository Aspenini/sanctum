//! Reusable TempleOS compatibility services for JIT- and AOT-compiled HolyC.
//!
//! The `tos-*` crates are implementation units. This crate is their public
//! integration boundary: compiler frontends and graphical hosts should depend
//! on `templeos-compat`, not assemble individual subsystems themselves.

pub use tos_abi as abi;
pub use tos_doldoc as doldoc;
pub use tos_gr as graphics;
pub use tos_host as host;
pub use tos_host::GlobalBinding;
pub use tos_host::HostMode;
pub use tos_host::HostSession;
pub use tos_runtime as runtime;

/// Name under which [`PRELUDE`] appears in diagnostics.
pub const PRELUDE_PATH: &str = "templeos-compat/Compat.HH";

/// HolyC declarations of everything this layer provides: constants, class
/// layouts, globals, and `_extern` prototypes for [`jit_symbols`]. Compilers
/// read it before each program.
pub const PRELUDE: &str = include_str!("Compat.HH");

/// Native functions that a HolyC JIT must make available by their ABI names.
///
/// The functions are `#[no_mangle]`, so a future AOT backend can link against
/// them by the same names (re-add a `staticlib` crate type for that).
pub fn jit_symbols() -> Vec<(&'static str, *const u8)> {
    let mut symbols = runtime::jit_symbols();
    symbols.extend(graphics::jit_symbols());
    symbols.extend(host::jit_symbols());
    symbols
}

/// Prepare the compatibility runtime for one compiled program invocation.
pub fn prepare(interactive: bool) {
    prepare_with_mode(if interactive {
        HostMode::NativeWindow
    } else {
        HostMode::Headless
    });
}

pub fn prepare_with_mode(mode: HostMode) -> std::sync::Arc<HostSession> {
    let session = HostSession::new(mode);
    prepare_session(session.clone());
    session
}

/// Prepare a run that uses `session` for input, frames and pacing. A host
/// keeps its own `Arc` to the session to feed input and read frames.
pub fn prepare_session(session: std::sync::Arc<HostSession>) {
    runtime::set_background_tasks_enabled(session.interactive());
    host::begin_session(session);
}

/// Bind finalized compiled globals for TempleOS services such as `RegExe`.
pub fn bind_globals(bindings: &[GlobalBinding<'_>]) {
    host::bind_globals(bindings);
}

/// Quiesce background HolyC tasks before releasing compiled code.
pub fn shutdown() {
    runtime::cancel_background_tasks();
    host::shutdown();
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_prelude_extern_has_a_native_symbol() {
        let symbols = super::jit_symbols();
        let missing = super::PRELUDE
            .lines()
            .filter_map(|line| line.trim().strip_prefix("_extern "))
            .filter_map(|rest| rest.split_whitespace().next())
            .filter(|name| !symbols.iter().any(|(symbol, _)| symbol == name))
            .collect::<Vec<_>>();
        assert!(
            missing.is_empty(),
            "prelude externs without symbols: {missing:?}"
        );
    }

    #[test]
    fn exposes_the_combined_jit_abi() {
        let symbols = super::jit_symbols();
        let unique = symbols
            .iter()
            .map(|(name, _)| *name)
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(
            unique.len(),
            symbols.len(),
            "duplicate compatibility symbol"
        );
        for required in [
            "tos_Print",
            "tos_DCTransform",
            "tos_DCSymmetry3Set",
            "tos_GrArrow3",
            "tos_GrLine3",
            "tos_Line",
            "tos_GrPlot3",
            "tos_GetKey",
            "tos_Sprite2DC",
            "tos_GrCircle3",
            "tos_HasExcept",
            "tos_Throw",
            "tos_Refresh",
            "tos_Play",
            "tos_FileRead",
            "tos_FilesFind",
            "tos_Cd",
        ] {
            assert!(symbols.iter().any(|(name, _)| *name == required));
        }
    }
}
