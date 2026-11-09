use crate::error::SyntaxError;
use crate::lexer::Lexer;
use crate::span::{FileId, SourceFile, Span};
use crate::token::{Token, TokenKind};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

// TempleOS source files use Code Page 437 and may have a NUL-delimited binary
// DolDoc payload appended after the source text.
const CP437_HIGH: &str = concat!(
    "ÇüéâäàåçêëèïîìÄÅ",
    "ÉæÆôöòûùÿÖÜ¢£¥₧ƒ",
    "áíóúñÑªº¿⌐¬½¼¡«»",
    "░▒▓│┤╡╢╖╕╣║╗╝╜╛┐",
    "└┴┬├─┼╞╟╚╔╩╦╠═╬╧",
    "╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀",
    "αßΓπΣσµτΦΘΩδ∞φε∩",
    "≡±≥≤⌠⌡÷≈°∙·√ⁿ²■ ",
);

/// Decode TempleOS text as UTF-8 when possible and otherwise as Code Page 437.
/// A NUL and any following DolDoc binary payload are not part of the text.
pub fn decode_cp437(bytes: &[u8]) -> String {
    let text = bytes
        .iter()
        .position(|byte| *byte == 0)
        .map_or(bytes, |end| &bytes[..end]);
    if let Ok(utf8) = std::str::from_utf8(text) {
        return utf8.to_owned();
    }
    let high: Vec<char> = CP437_HIGH.chars().collect();
    text.iter()
        .map(|byte| {
            if byte.is_ascii() {
                char::from(*byte)
            } else {
                high[usize::from(*byte) - 0x80]
            }
        })
        .collect()
}

fn read_source(path: &Path) -> Result<(String, Vec<u8>), SyntaxError> {
    let bytes = std::fs::read(path).map_err(|e| SyntaxError::Io(format!("{path:?}: {e}")))?;
    let binary_tail = bytes
        .iter()
        .position(|byte| *byte == 0)
        .map_or_else(Vec::new, |end| bytes[end + 1..].to_vec());
    Ok((decode_cp437(&bytes), binary_tail))
}

#[derive(Default)]
pub struct PreprocessOpts {
    pub include_dirs: Vec<PathBuf>,
    /// `::/` → this directory (vendored TempleOS root).
    pub system_root: Option<PathBuf>,
}

pub struct Session {
    pub files: Vec<SourceFile>,
    next_id: u32,
    /// Source preprocessed before every program in the same macro context,
    /// so its declarations and `#define`s are visible to the program.
    prelude: Option<(PathBuf, String)>,
}

impl Session {
    pub fn new() -> Self {
        Self {
            files: Vec::new(),
            next_id: 0,
            prelude: None,
        }
    }

    /// A session whose programs are preceded by `src` (reported as `path`).
    pub fn with_prelude(path: impl Into<PathBuf>, src: impl Into<String>) -> Self {
        Self {
            prelude: Some((path.into(), src.into())),
            ..Self::new()
        }
    }

    /// The program's own source file (the first file that is not the prelude).
    pub fn root_file(&self) -> Option<&SourceFile> {
        let skip = usize::from(self.prelude.is_some());
        self.files.get(skip)
    }

    pub fn add_file(&mut self, path: PathBuf, src: String) -> FileId {
        self.add_file_with_binary(path, src, Vec::new())
    }

    fn add_file_with_binary(&mut self, path: PathBuf, src: String, binary_tail: Vec<u8>) -> FileId {
        let id = FileId(self.next_id);
        self.next_id += 1;
        self.files.push(SourceFile {
            id: FileId(id.0),
            path,
            src,
            binary_tail,
        });
        id
    }

    pub fn file(&self, id: u32) -> Option<&SourceFile> {
        self.files.iter().find(|f| f.id.0 == id)
    }

    /// Re-anchor a located error to the file its span belongs to.
    ///
    /// Later compiler stages only see the root file's text, so an error in an
    /// included file would otherwise report the root path with a line and
    /// column computed against the wrong source.
    pub fn locate(&self, error: SyntaxError) -> SyntaxError {
        let Some(file) = error.span().and_then(|span| self.file(span.file)) else {
            return error;
        };
        match error {
            SyntaxError::Message { message, span, .. } => {
                SyntaxError::at(&file.path.display().to_string(), &file.src, span, message)
            }
            other => other,
        }
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

/// Expand `#include` / `#define` / `#ifdef` and drop other `#` directives
/// (`#help_index`, `#assert` until implemented, `#exe` skipped with a warning-as-skip).
pub fn preprocess(
    session: &mut Session,
    path: &Path,
    opts: &PreprocessOpts,
) -> Result<Vec<Token>, SyntaxError> {
    let mut out = expand_prelude(session, opts)?;
    let (src, binary_tail) = read_source(path)?;
    let id = session.add_file_with_binary(path.to_path_buf(), src, binary_tail);
    let file = session.file(id.0).unwrap();
    let src = file.src.clone();
    let path_str = path.display().to_string();
    let tokens = Lexer::new(&src, &path_str, id.0).tokenize()?;
    let (defines, mut prelude) = out.take().unwrap_or_default();
    let mut ctx = PpCtx {
        session,
        opts,
        defines,
        include_stack: vec![path.to_path_buf()],
    };
    prelude.extend(ctx.expand(&tokens, path)?);
    Ok(prelude)
}

type Expanded = (HashMap<String, Vec<Token>>, Vec<Token>);

/// Preprocess the session's prelude, if any, returning its macros and tokens.
fn expand_prelude(
    session: &mut Session,
    opts: &PreprocessOpts,
) -> Result<Option<Expanded>, SyntaxError> {
    let Some((path, src)) = session.prelude.clone() else {
        return Ok(None);
    };
    let id = session.add_file(path.clone(), src.clone());
    let path_str = path.display().to_string();
    let tokens = Lexer::new(&src, &path_str, id.0).tokenize()?;
    let mut ctx = PpCtx {
        session,
        opts,
        defines: HashMap::new(),
        include_stack: vec![path.clone()],
    };
    let out = ctx.expand(&tokens, &path)?;
    Ok(Some((ctx.defines, out)))
}

struct PpCtx<'a> {
    session: &'a mut Session,
    opts: &'a PreprocessOpts,
    defines: HashMap<String, Vec<Token>>,
    include_stack: Vec<PathBuf>,
}

/// One `#if`/`#ifdef`/`#ifndef` frame.
struct Cond {
    /// Whether the enclosing region emits tokens.
    parent: bool,
    /// Whether a branch of this conditional has already been taken.
    taken: bool,
    /// Whether the current branch emits tokens.
    emitting: bool,
}

/// For each token, whether a newline separates it from the previous token.
/// Directives end just before the first token that starts a new line.
fn line_starts(src: &str, tokens: &[Token]) -> Vec<bool> {
    let bytes = src.as_bytes();
    let mut prev_end = 0usize;
    tokens
        .iter()
        .enumerate()
        .map(|(index, token)| {
            let start = (token.span.start as usize).min(bytes.len());
            let starts = index == 0 || bytes[prev_end.min(start)..start].contains(&b'\n');
            prev_end = token.span.end as usize;
            starts
        })
        .collect()
}

/// Index of the first token at or after `i` that begins a new line (or Eof).
fn line_end(starts: &[bool], tokens: &[Token], mut i: usize) -> usize {
    while i < tokens.len() && !starts[i] && !matches!(tokens[i].kind, TokenKind::Eof) {
        i += 1;
    }
    i
}

/// The directive argument at `i`, if it is an identifier on the directive line.
fn directive_ident<'t>(tokens: &'t [Token], starts: &[bool], i: usize) -> Option<&'t str> {
    tokens
        .get(i)
        .filter(|_| !starts[i])
        .and_then(|token| token.kind.ident())
}

impl PpCtx<'_> {
    fn expand(&mut self, tokens: &[Token], from: &Path) -> Result<Vec<Token>, SyntaxError> {
        let src = tokens
            .first()
            .and_then(|token| self.session.file(token.span.file))
            .map(|file| file.src.clone())
            .unwrap_or_default();
        let starts = line_starts(&src, tokens);
        let path_str = from.display().to_string();
        let error = |span: Span, message: &str| SyntaxError::at(&path_str, &src, span, message);
        let mut out = Vec::new();
        let mut conds: Vec<Cond> = Vec::new();
        let mut i = 0;

        while i < tokens.len() {
            if matches!(tokens[i].kind, TokenKind::Eof) {
                break;
            }
            let emitting = conds.last().is_none_or(|cond| cond.emitting);
            if !matches!(tokens[i].kind, TokenKind::Hash) {
                if emitting {
                    self.emit(&tokens[i], &mut out, &mut Vec::new());
                }
                i += 1;
                continue;
            }

            let hash = tokens[i].span;
            i += 1;
            let Some(name) = directive_ident(tokens, &starts, i).map(str::to_string) else {
                return Err(error(hash, "expected preprocessor directive name"));
            };
            i += 1;
            match name.as_str() {
                "include" if emitting => {
                    let Some(TokenKind::Str(inc)) = tokens
                        .get(i)
                        .filter(|_| !starts[i])
                        .map(|token| token.kind.clone())
                    else {
                        return Err(error(hash, "#include expects a string"));
                    };
                    i += 1;
                    let nested = self.include_file(from, &inc)?;
                    out.extend(nested);
                    i = line_end(&starts, tokens, i);
                }
                "define" if emitting => {
                    let Some(ident) = directive_ident(tokens, &starts, i).map(str::to_string)
                    else {
                        return Err(error(hash, "#define needs a name"));
                    };
                    i += 1;
                    let mut body = Vec::new();
                    while i < tokens.len()
                        && !starts[i]
                        && !matches!(tokens[i].kind, TokenKind::Eof)
                    {
                        if matches!(tokens[i].kind, TokenKind::Semicolon) {
                            // A `;` on the define line ends the body (TOS macros).
                            i += 1;
                            break;
                        }
                        body.push(tokens[i].clone());
                        i += 1;
                    }
                    self.defines.insert(ident, body);
                }
                "undef" if emitting => {
                    if let Some(ident) = directive_ident(tokens, &starts, i) {
                        self.defines.remove(ident);
                    }
                    i = line_end(&starts, tokens, i);
                }
                "ifdef" | "ifndef" | "if" => {
                    let end = line_end(&starts, tokens, i);
                    let cond = self
                        .eval_if(&name, &tokens[i..end])
                        .ok_or_else(|| error(hash, "unsupported #if expression"))?;
                    i = end;
                    let cond = emitting && cond;
                    conds.push(Cond {
                        parent: emitting,
                        taken: cond,
                        emitting: cond,
                    });
                }
                "else" => {
                    i = line_end(&starts, tokens, i);
                    if let Some(cond) = conds.last_mut() {
                        cond.emitting = cond.parent && !cond.taken;
                        cond.taken = true;
                    }
                }
                "endif" => {
                    i = line_end(&starts, tokens, i);
                    conds.pop();
                }
                // `#exe { ... }` is compile-time code, which is unsupported: skip it.
                "exe" => skip_exe_block(tokens, &mut i),
                // Ignored compiler directives (`#help_index`, `#assert`, ...) and
                // `#include`/`#define` inside a disabled region.
                _ => i = line_end(&starts, tokens, i),
            }
        }
        Ok(out)
    }

    /// Emit `token`, expanding object-like macros recursively. `active` holds
    /// macros currently being expanded so self-references stay literal.
    fn emit(&self, token: &Token, out: &mut Vec<Token>, active: &mut Vec<String>) {
        if let Some(name) = token.kind.ident()
            && !active.iter().any(|item| item == name)
            && let Some(body) = self.defines.get(name)
        {
            active.push(name.to_string());
            for item in body {
                self.emit(item, out, active);
            }
            active.pop();
            return;
        }
        out.push(token.clone());
    }

    /// Evaluate a conditional directive's line. `None` means the `#if`
    /// expression could not be evaluated.
    fn eval_if(&self, kind: &str, line: &[Token]) -> Option<bool> {
        let name = line.first().and_then(|token| token.kind.ident());
        match kind {
            "ifdef" => Some(name.is_some_and(|name| self.defines.contains_key(name))),
            "ifndef" => Some(name.is_none_or(|name| !self.defines.contains_key(name))),
            _ => {
                let mut expanded = Vec::new();
                let mut index = 0;
                while index < line.len() {
                    if line[index].kind.ident() == Some("defined") {
                        index += 1;
                        let parens = matches!(
                            line.get(index).map(|token| &token.kind),
                            Some(TokenKind::LParen)
                        );
                        if parens {
                            index += 1;
                        }
                        let defined = line
                            .get(index)
                            .and_then(|token| token.kind.ident())
                            .is_some_and(|name| self.defines.contains_key(name));
                        index += 1;
                        if parens
                            && matches!(
                                line.get(index).map(|token| &token.kind),
                                Some(TokenKind::RParen)
                            )
                        {
                            index += 1;
                        }
                        expanded.push(TokenKind::Int(i64::from(defined)));
                        continue;
                    }
                    let mut tokens = Vec::new();
                    self.emit(&line[index], &mut tokens, &mut Vec::new());
                    expanded.extend(tokens.into_iter().map(|token| token.kind));
                    index += 1;
                }
                let mut expr = CondExpr {
                    tokens: &expanded,
                    pos: 0,
                };
                let value = expr.binary(1)?;
                (expr.pos == expanded.len()).then_some(value != 0)
            }
        }
    }

    fn include_file(&mut self, from: &Path, inc: &str) -> Result<Vec<Token>, SyntaxError> {
        let path = resolve_include(from, inc, self.opts)?;
        if self.include_stack.iter().any(|p| p == &path) {
            return Err(SyntaxError::Io(format!(
                "cyclic #include of {}",
                path.display()
            )));
        }
        let (src, binary_tail) = read_source(&path)?;
        let id = self
            .session
            .add_file_with_binary(path.clone(), src, binary_tail);
        let file = self.session.file(id.0).unwrap();
        let src = file.src.clone();
        let path_str = path.display().to_string();
        let tokens = Lexer::new(&src, &path_str, id.0).tokenize()?;
        self.include_stack.push(path.clone());
        let out = self.expand(&tokens, &path)?;
        self.include_stack.pop();
        Ok(out)
    }
}

/// Skip `#exe { ... }` including its balanced brace block.
fn skip_exe_block(tokens: &[Token], i: &mut usize) {
    while *i < tokens.len()
        && !matches!(
            tokens[*i].kind,
            TokenKind::LBrace | TokenKind::Hash | TokenKind::Eof
        )
    {
        *i += 1;
    }
    if !matches!(tokens.get(*i).map(|t| &t.kind), Some(TokenKind::LBrace)) {
        return;
    }
    let mut depth = 0usize;
    while *i < tokens.len() {
        match tokens[*i].kind {
            TokenKind::LBrace => depth += 1,
            TokenKind::RBrace => {
                depth = depth.saturating_sub(1);
                *i += 1;
                if depth == 0 {
                    return;
                }
                continue;
            }
            TokenKind::Eof => return,
            _ => {}
        }
        *i += 1;
    }
}

/// Integer constant expressions for `#if`. Unknown identifiers are 0, as in C.
struct CondExpr<'t> {
    tokens: &'t [TokenKind],
    pos: usize,
}

impl CondExpr<'_> {
    fn next(&mut self) -> Option<&TokenKind> {
        let token = self.tokens.get(self.pos)?;
        self.pos += 1;
        Some(token)
    }

    fn primary(&mut self) -> Option<i64> {
        match self.next()? {
            TokenKind::Int(value) | TokenKind::Char(value) => Some(*value),
            TokenKind::Ident(_) => Some(0),
            TokenKind::LParen => {
                let value = self.binary(1)?;
                matches!(self.next()?, TokenKind::RParen).then_some(value)
            }
            TokenKind::Bang => Some(i64::from(self.primary()? == 0)),
            TokenKind::Minus => Some(self.primary()?.wrapping_neg()),
            TokenKind::Plus => self.primary(),
            TokenKind::Tilde => Some(!self.primary()?),
            _ => None,
        }
    }

    fn precedence(kind: &TokenKind) -> Option<u8> {
        Some(match kind {
            TokenKind::OrOr => 1,
            TokenKind::AndAnd => 2,
            TokenKind::Pipe => 3,
            TokenKind::Caret => 4,
            TokenKind::Amp => 5,
            TokenKind::EqEq | TokenKind::NotEq => 6,
            TokenKind::Lt | TokenKind::Le | TokenKind::Gt | TokenKind::Ge => 7,
            TokenKind::Shl | TokenKind::Shr => 8,
            TokenKind::Plus | TokenKind::Minus => 9,
            TokenKind::Star | TokenKind::Slash | TokenKind::Percent => 10,
            _ => return None,
        })
    }

    fn binary(&mut self, min: u8) -> Option<i64> {
        let mut lhs = self.primary()?;
        while let Some(op) = self.tokens.get(self.pos) {
            let Some(precedence) = Self::precedence(op) else {
                break;
            };
            if precedence < min {
                break;
            }
            let op = op.clone();
            self.pos += 1;
            let rhs = self.binary(precedence + 1)?;
            lhs = match op {
                TokenKind::OrOr => i64::from(lhs != 0 || rhs != 0),
                TokenKind::AndAnd => i64::from(lhs != 0 && rhs != 0),
                TokenKind::Pipe => lhs | rhs,
                TokenKind::Caret => lhs ^ rhs,
                TokenKind::Amp => lhs & rhs,
                TokenKind::EqEq => i64::from(lhs == rhs),
                TokenKind::NotEq => i64::from(lhs != rhs),
                TokenKind::Lt => i64::from(lhs < rhs),
                TokenKind::Le => i64::from(lhs <= rhs),
                TokenKind::Gt => i64::from(lhs > rhs),
                TokenKind::Ge => i64::from(lhs >= rhs),
                TokenKind::Shl => lhs.wrapping_shl(rhs as u32),
                TokenKind::Shr => lhs.wrapping_shr(rhs as u32),
                TokenKind::Plus => lhs.wrapping_add(rhs),
                TokenKind::Minus => lhs.wrapping_sub(rhs),
                TokenKind::Star => lhs.wrapping_mul(rhs),
                TokenKind::Slash => lhs.checked_div(rhs)?,
                TokenKind::Percent => lhs.checked_rem(rhs)?,
                _ => return None,
            };
        }
        Some(lhs)
    }
}

fn resolve_include(from: &Path, inc: &str, opts: &PreprocessOpts) -> Result<PathBuf, SyntaxError> {
    let inc = inc.replace('\\', "/");
    if let Some(rest) = inc.strip_prefix("::/") {
        if let Some(root) = &opts.system_root {
            let p = root.join(rest);
            if p.exists() {
                return Ok(p);
            }
        } else {
            return Err(SyntaxError::Io(format!(
                "TempleOS system files are required by include `{inc}`, but no system root is configured"
            )));
        }
    }
    if let Some(parent) = from.parent() {
        let p = parent.join(&inc);
        if p.exists() {
            return Ok(p);
        }
    }
    for dir in &opts.include_dirs {
        let p = dir.join(&inc);
        if p.exists() {
            return Ok(p);
        }
    }
    Err(SyntaxError::Io(format!("cannot find include `{inc}`")))
}

/// Lex a complete in-memory buffer (no includes). Used by tests and `--run` of snippets.
pub fn lex_buffer(session: &mut Session, path: &str, src: &str) -> Result<Vec<Token>, SyntaxError> {
    let opts = PreprocessOpts::default();
    let (defines, mut out) = expand_prelude(session, &opts)?.unwrap_or_default();
    let id = session.add_file(PathBuf::from(path), src.to_string());
    let file = session.file(id.0).unwrap();
    let owned = file.src.clone();
    let mut ctx = PpCtx {
        session,
        opts: &opts,
        defines,
        include_stack: vec![PathBuf::from(path)],
    };
    let tokens = Lexer::new(&owned, path, id.0).tokenize()?;
    out.extend(ctx.expand(&tokens, Path::new(path))?);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_cp437_and_ignores_appended_binary() {
        assert_eq!(CP437_HIGH.chars().count(), 128);
        assert_eq!(decode_cp437(b"F64 \xE3;\0\xFF\x00"), "F64 π;");
    }

    fn idents(src: &str) -> Vec<String> {
        let mut session = Session::new();
        lex_buffer(&mut session, "test.HC", src)
            .unwrap()
            .into_iter()
            .filter_map(|token| match token.kind {
                TokenKind::Ident(name) => Some(name),
                TokenKind::Int(value) => Some(value.to_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn conditional_directives_end_at_the_line_break() {
        let src =
            "#define FOO 1\n#ifdef FOO\na;\n#else\nb;\n#endif\nc;\n#ifndef FOO\nd;\n#endif\ne;\n";
        assert_eq!(idents(src), ["a", "c", "e"]);
    }

    #[test]
    fn directives_without_semicolons_keep_the_next_statement() {
        let src = "#help_index \"Games\"\na;\n#include_ignored\nb;\n";
        assert_eq!(idents(src), ["a", "b"]);
    }

    #[test]
    fn nested_conditionals_respect_disabled_parents() {
        let src = "#ifdef NOPE\n#ifdef NOPE\na;\n#else\nb;\n#endif\n#else\nc;\n#endif\n";
        assert_eq!(idents(src), ["c"]);
    }

    #[test]
    fn macros_expand_recursively_without_self_reference_loops() {
        let src = "#define A 2\n#define B A+1\n#define SELF SELF\nB; SELF;\n";
        assert_eq!(idents(src), ["2", "1", "SELF"]);
    }

    #[test]
    fn if_evaluates_constant_expressions() {
        let src = "#define LEVEL 3\n#if !defined(FOO) && LEVEL*2>5\na;\n#else\nb;\n#endif\n#if defined FOO || (LEVEL-3)\nc;\n#endif\n";
        assert_eq!(idents(src), ["a"]);
    }

    #[test]
    fn undef_removes_a_macro() {
        let src = "#define X 1\n#undef X\n#ifdef X\na;\n#endif\nX;\n";
        assert_eq!(idents(src), ["X"]);
    }

    #[test]
    fn unsupported_if_expressions_are_errors() {
        let mut session = Session::new();
        let error = lex_buffer(&mut session, "test.HC", "#if 1 +\na;\n#endif\n").unwrap_err();
        assert!(error.to_string().contains("unsupported #if expression"));
    }

    #[test]
    fn preserves_utf8_sources() {
        assert_eq!(decode_cp437("F64 π;".as_bytes()), "F64 π;");
    }

    #[test]
    fn explains_when_a_system_include_needs_templeos_files() {
        let error = resolve_include(
            Path::new("Program.HC"),
            "::/Kernel/KernelA.HH",
            &PreprocessOpts::default(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("no system root is configured"));
    }
}
