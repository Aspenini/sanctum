use holyc_codegen::{CodegenError, JitProgram, compile_jit};
use holyc_parse::Parser;
use holyc_sema::Sema;
use holyc_syntax::{
    PreprocessOpts, Session, SyntaxError, Token, TokenKind, lex_buffer, preprocess,
};
use std::collections::HashMap;
use std::path::Path;
use templeos_compat::doldoc as tos_doldoc;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum HolyCError {
    #[error(transparent)]
    Syntax(#[from] SyntaxError),
    #[error(transparent)]
    Codegen(#[from] CodegenError),
    #[error("{0}")]
    Msg(String),
}

pub struct CompileOptions {
    pub include_dirs: Vec<std::path::PathBuf>,
    pub system_root: Option<std::path::PathBuf>,
    pub cores: u32,
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            include_dirs: Vec::new(),
            system_root: None,
            cores: 1,
        }
    }
}

/// A compile session whose programs see the TempleOS API declarations.
fn new_session() -> Session {
    Session::with_prelude(templeos_compat::PRELUDE_PATH, templeos_compat::PRELUDE)
}

pub fn compile_source(path: &str, src: &str) -> Result<JitProgram, HolyCError> {
    let mut session = new_session();
    let tokens = lex_buffer(&mut session, path, src)?;
    compile_tokens(&session, &tokens, path, src)
}

pub fn compile_file(path: &Path, opts: &CompileOptions) -> Result<JitProgram, HolyCError> {
    let mut session = new_session();
    let pp = PreprocessOpts {
        include_dirs: opts.include_dirs.clone(),
        system_root: opts.system_root.clone(),
    };
    let tokens = preprocess(&mut session, path, &pp).map_err(|e| session.locate(e))?;
    let src = session
        .root_file()
        .map(|f| f.src.clone())
        .unwrap_or_default();
    compile_tokens(&session, &tokens, &path.display().to_string(), &src)
}

/// Parse, check, and JIT-compile preprocessed tokens.
fn compile_tokens(
    session: &Session,
    tokens: &[Token],
    path: &str,
    src: &str,
) -> Result<JitProgram, HolyCError> {
    let mut parser = Parser::new(tokens, path, src);
    let mut ast = parser.parse_module().map_err(|e| session.locate(e))?;
    let mut sema = Sema::new(path, src);
    sema.run(&mut ast).map_err(|e| session.locate(e))?;
    let syms = templeos_compat::jit_symbols();
    let binary_resources = embedded_binaries(session, tokens);
    Ok(compile_jit(&ast, &sema, &syms, &binary_resources)?)
}

/// Collect the DolDoc binary payloads that `$IB$`/`$BS$` tokens refer to.
fn embedded_binaries(session: &Session, tokens: &[Token]) -> HashMap<(u32, i64), Vec<u8>> {
    let mut expected_by_file: HashMap<u32, Vec<i64>> = HashMap::new();
    for token in tokens {
        let idx = match token.kind {
            TokenKind::InsBin { idx } | TokenKind::InsBinSize { idx } => idx,
            _ => continue,
        };
        let indices = expected_by_file.entry(token.span.file).or_default();
        if !indices.contains(&idx) {
            indices.push(idx);
        }
    }
    let mut binary_resources = HashMap::new();
    for file in &session.files {
        let Some(expected) = expected_by_file.get(&file.id.0) else {
            continue;
        };
        for bin in tos_doldoc::parse_embedded_bins(&file.binary_tail, expected) {
            binary_resources.insert((file.id.0, bin.idx), bin.bytes);
        }
    }
    binary_resources
}

pub fn run_source(path: &str, src: &str) -> Result<(), HolyCError> {
    let prog = compile_source(path, src)?;
    run_program(prog, templeos_compat::HostMode::Headless)
}

pub fn run_file(path: &Path, opts: &CompileOptions) -> Result<(), HolyCError> {
    let prog = compile_file(path, opts)?;
    bind_file_roots(path, opts);
    run_program(prog, templeos_compat::HostMode::Headless)
}

pub fn run_file_interactive(path: &Path, opts: &CompileOptions) -> Result<(), HolyCError> {
    let prog = compile_file(path, opts)?;
    bind_file_roots(path, opts);
    run_program(prog, templeos_compat::HostMode::NativeWindow)
}

fn bind_file_roots(path: &Path, opts: &CompileOptions) {
    templeos_compat::host::set_file_roots(
        path.parent().map(Path::to_path_buf),
        opts.system_root.clone(),
    );
}

/// Run a compiled program using the selected compatibility host.
///
/// Interactive JIT modules remain mapped because cooperative background tasks
/// park inside generated code during shutdown. Sanctum isolates such runs in a
/// child process, so all mappings are reclaimed when that process exits.
pub fn run_program(prog: JitProgram, mode: templeos_compat::HostMode) -> Result<(), HolyCError> {
    run_program_in(prog, templeos_compat::HostSession::new(mode))
}

/// Run a compiled program in `session`, which the caller may also hold to
/// feed input and read frames while the program runs.
pub fn run_program_in(
    mut prog: JitProgram,
    session: std::sync::Arc<templeos_compat::HostSession>,
) -> Result<(), HolyCError> {
    let mode = session.mode();
    templeos_compat::prepare_session(session);
    if let Err(error) = bind_program_globals(&mut prog) {
        templeos_compat::shutdown();
        return Err(error);
    }
    let result = prog.run().map_err(HolyCError::from);
    templeos_compat::shutdown();
    if mode != templeos_compat::HostMode::Headless {
        std::mem::forget(prog);
    }
    result
}

fn bind_program_globals(program: &mut JitProgram) -> Result<(), HolyCError> {
    let globals = program.global_bindings()?;
    let bindings = globals
        .iter()
        .map(|global| templeos_compat::GlobalBinding {
            name: &global.name,
            address: global.address,
            size: global.size,
        })
        .collect::<Vec<_>>();
    templeos_compat::bind_globals(&bindings);
    Ok(())
}

#[cfg(test)]
mod tests;
