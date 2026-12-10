//! `full_moon` behind a small API: [`parse_source`] gives the AST, and [`lower()`] and
//! [`parse_and_lower`] give a plain-data [`FileSyntax`]. Nothing here panics on any input;
//! parser panics become a [`SyntaxError`].

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

pub use full_moon;

mod lower;
pub mod model;
mod print;

pub use model::*;
pub use print::{expr_text, join_tokens};

/// A parse error with a 1-based position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

/// One parsed source file; when `errors` is non-empty, `ast` is a best-effort recovery.
pub struct ParsedFile {
    pub path: PathBuf,
    pub source: String,
    pub ast: full_moon::ast::Ast,
    pub errors: Vec<SyntaxError>,
}

impl ParsedFile {
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }
}

/// Parses Luau source. Never panics on bad input; errors are collected.
pub fn parse_source(path: impl Into<PathBuf>, source: String) -> ParsedFile {
    let path = path.into();
    let parsed = catch_unwind(AssertUnwindSafe(|| {
        full_moon::parse_fallible(&source, full_moon::LuaVersion::luau())
    }));
    let result = match parsed {
        Ok(result) => result,
        Err(_) => {
            let ast = full_moon::parse_fallible("", full_moon::LuaVersion::luau()).into_ast();
            return ParsedFile {
                path,
                source,
                ast,
                errors: vec![SyntaxError {
                    message: "the parser panicked on this file".to_string(),
                    line: 1,
                    column: 1,
                }],
            };
        }
    };
    let errors = result
        .errors()
        .iter()
        .map(|error| {
            let (start, _end) = error.range();
            SyntaxError {
                message: error.error_message().to_string(),
                line: start.line(),
                column: start.character(),
            }
        })
        .collect();
    let ast = result.into_ast();
    ParsedFile { path, source, ast, errors }
}

/// Lowers a parsed file to its [`FileSyntax`]. Never panics.
pub fn lower(parsed: &ParsedFile) -> FileSyntax {
    let lowered = catch_unwind(AssertUnwindSafe(|| {
        lower::lower_ast(&parsed.path, &parsed.source, &parsed.ast, parsed.errors.clone())
    }));
    lowered.unwrap_or_else(|_| {
        let mut errors = parsed.errors.clone();
        errors.push(SyntaxError {
            message: "lowering panicked on this file".to_string(),
            line: 1,
            column: 1,
        });
        FileSyntax { path: parsed.path.clone(), errors, ..FileSyntax::default() }
    })
}

/// [`parse_source`] then [`lower`], dropping the AST.
pub fn parse_and_lower(path: impl Into<PathBuf>, source: String) -> FileSyntax {
    lower(&parse_source(path, source))
}

/// Runs `f` on a thread with a large stack, since deep input can overflow `full_moon`'s parser.
/// Returns `None` if `f` panics.
pub fn with_large_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    const STACK: usize = 256 * 1024 * 1024;
    std::thread::Builder::new()
        .name("gloss-parse".to_string())
        .stack_size(STACK)
        .spawn(f)
        .ok()?
        .join()
        .ok()
}
