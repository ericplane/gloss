//! Running `luau-lsp analyze` and reading its `--formatter=gnu` output: one
//! `file:l1.c1-l2.c2: Kind: message` line per diagnostic, 1-based, with columns in bytes.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::error::ExampleError;
use crate::paths::slash;

/// One diagnostic from `luau-lsp analyze --formatter=gnu`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GnuDiagnostic {
    /// The file as printed: absolute if in the sourcemap, else relative to the working directory.
    pub file: String,
    /// 1-based line where the diagnostic starts.
    pub start_line: u32,
    /// 1-based column (in bytes) where it starts.
    pub start_col: u32,
    /// 1-based line where it ends.
    pub end_line: u32,
    /// 1-based column (in bytes) where it ends.
    pub end_col: u32,
    /// `TypeError`, `SyntaxError`, or a lint name such as `LocalUnused`.
    pub kind: String,
    /// The message. Continuation lines are joined with single spaces, trimmed.
    pub message: String,
}

impl GnuDiagnostic {
    /// A type or syntax error, not a lint.
    pub fn is_error(&self) -> bool {
        self.kind == "TypeError" || self.kind == "SyntaxError"
    }
}

/// Parses `luau-lsp analyze --formatter=gnu` output, skipping log lines such as `[INFO]`.
pub fn parse_gnu(output: &str) -> Vec<GnuDiagnostic> {
    let mut out: Vec<GnuDiagnostic> = Vec::new();
    let mut continuing = false;
    for line in output.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(diagnostic) = parse_line(line) {
            out.push(diagnostic);
            continuing = true;
        } else if line.starts_with('[') {
            continuing = false;
        } else if continuing
            && !line.trim().is_empty()
            && let Some(last) = out.last_mut()
        {
            last.message.push(' ');
            last.message.push_str(line.trim());
        }
    }
    out
}

fn parse_line(line: &str) -> Option<GnuDiagnostic> {
    for (at, _) in line.match_indices(':') {
        if at == 0 {
            continue;
        }
        if let Some((start_line, start_col, end_line, end_col, kind, message)) =
            parse_tail(&line[at + 1..])
        {
            return Some(GnuDiagnostic {
                file: strip_instance_suffix(&line[..at]).to_owned(),
                start_line,
                start_col,
                end_line,
                end_col,
                kind: kind.to_owned(),
                message: message.to_owned(),
            });
        }
    }
    None
}

type Tail<'a> = (u32, u32, u32, u32, &'a str, &'a str);

/// `l1.c1-l2.c2: Kind: message`
fn parse_tail(text: &str) -> Option<Tail<'_>> {
    let (start_line, rest) = number(text)?;
    let (start_col, rest) = number(rest.strip_prefix('.')?)?;
    let (end_line, rest) = number(rest.strip_prefix('-')?)?;
    let (end_col, rest) = number(rest.strip_prefix('.')?)?;
    let rest = rest.strip_prefix(": ")?;
    let kind_len = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    if kind_len == 0 {
        return None;
    }
    let (kind, rest) = rest.split_at(kind_len);
    let message = match rest.strip_prefix(':') {
        Some(message) => message.strip_prefix(' ').unwrap_or(message),
        None if rest.is_empty() => "",
        None => return None,
    };
    Some((start_line, start_col, end_line, end_col, kind, message))
}

fn number(text: &str) -> Option<(u32, &str)> {
    let len = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    if len == 0 {
        return None;
    }
    Some((text[..len].parse().ok()?, &text[len..]))
}

/// `c:\x\a.luau [game/ReplicatedStorage/A]` -> `c:\x\a.luau`.
fn strip_instance_suffix(file: &str) -> &str {
    match file.rfind(" [") {
        Some(at) if file.ends_with(']') => &file[..at],
        _ => file,
    }
}

/// What one `luau-lsp analyze` run printed.
pub(crate) struct Analysis {
    pub diagnostics: Vec<GnuDiagnostic>,
    /// `[ERROR]` log lines, which mean the results cannot be trusted.
    pub errors: Vec<String>,
    /// Standard output as printed: with `--annotate`, the reprinted modules.
    pub stdout: String,
    pub elapsed: Duration,
}

/// The arguments for one run, from the working directory `work`.
pub(crate) struct Invocation<'a> {
    pub luau_lsp: &'a Path,
    pub work: &'a Path,
    pub sourcemap: &'a Path,
    pub definitions: &'a Path,
    pub settings: &'a Path,
    pub ignore: &'a [String],
    /// More arguments, before the targets: `--annotate`, `--flag:Name=Value`.
    pub extra_args: &'a [String],
    pub targets: &'a [PathBuf],
}

pub(crate) fn run(invocation: &Invocation<'_>) -> Result<Analysis, ExampleError> {
    let mut command = Command::new(invocation.luau_lsp);
    command
        .arg("analyze")
        .arg("--formatter=gnu")
        .arg("--platform=roblox")
        .arg(format!("--sourcemap={}", slash(invocation.sourcemap)))
        .arg(format!("--defs={}", slash(invocation.definitions)))
        .arg(format!("--settings={}", slash(invocation.settings)));
    for glob in invocation.ignore {
        command.arg(format!("--ignore={glob}"));
    }
    command
        .args(invocation.extra_args)
        .args(invocation.targets)
        .current_dir(invocation.work);
    let started = Instant::now();
    let output = command.output().map_err(|e| ExampleError::Analyze {
        message: format!("could not run {}: {e}", invocation.luau_lsp.display()),
    })?;
    let elapsed = started.elapsed();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut diagnostics = parse_gnu(&stdout);
    diagnostics.extend(parse_gnu(&stderr));
    let errors: Vec<String> = stdout
        .lines()
        .chain(stderr.lines())
        .filter(|line| line.starts_with("[ERROR]"))
        .map(|line| line.trim().to_owned())
        .collect();
    // Exit code 1 means diagnostics were found; other codes without any mean a crash.
    let code = output.status.code();
    if diagnostics.is_empty() && !matches!(code, Some(0) | Some(1)) {
        let tail: Vec<&str> = stderr.lines().rev().take(5).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        return Err(ExampleError::Analyze {
            message: format!(
                "{} exited with {} and printed no diagnostics: {}",
                invocation.luau_lsp.display(),
                code.map_or_else(|| "a signal".to_owned(), |c| format!("code {c}")),
                tail.join(" | ")
            ),
        });
    }
    let stdout = stdout.into_owned();
    Ok(Analysis {
        diagnostics,
        errors,
        stdout,
        elapsed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sourcemap_and_relative_paths() {
        let output = "[INFO] Loading definitions file: @roblox - C:/x/globalTypes.d.luau\n\
            c:\\Users\\me\\work\\blocks\\a_L3.luau [game/ServerScriptService/Examples/a_L3]:7.1-7.12: TypeError: Value of type 'X' could be nil\n\
            blocks/b_L9.luau:5.1-5.8: UninitializedLocal: Variable 'levelBar' defined at line 1 is never initialized\n\
            /tmp/work/blocks/c.luau:2.33-2.67: SyntaxError: Expected 'end' (to close 'function' at line 1), got <eof>\n";
        let parsed = parse_gnu(output);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].file, "c:\\Users\\me\\work\\blocks\\a_L3.luau");
        assert_eq!(
            (
                parsed[0].start_line,
                parsed[0].start_col,
                parsed[0].end_line,
                parsed[0].end_col
            ),
            (7, 1, 7, 12)
        );
        assert_eq!(parsed[0].kind, "TypeError");
        assert_eq!(parsed[0].message, "Value of type 'X' could be nil");
        assert_eq!(parsed[1].file, "blocks/b_L9.luau");
        assert!(!parsed[1].is_error());
        assert!(parsed[2].is_error());
        assert_eq!(
            parsed[2].message,
            "Expected 'end' (to close 'function' at line 1), got <eof>"
        );
    }

    #[test]
    fn continuation_lines_join_the_message() {
        let output = "blocks/a.luau:1.1-1.5: TypeError: Type 'A' could not be converted into 'B'\n\
            caused by:\n  Property 'x' is not compatible.\n\
            [INFO] done\n\
            stray text after a log line\n\
            blocks/a.luau:2.1-2.5: TypeError: second\n";
        let parsed = parse_gnu(output);
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed[0].message,
            "Type 'A' could not be converted into 'B' caused by: Property 'x' is not compatible."
        );
        assert_eq!(parsed[1].message, "second");
    }

    #[test]
    fn messages_may_contain_locations() {
        let line = "blocks/a.luau:3.4-3.9: TypeError: see b.luau:1.1-1.2: Kind: x";
        let parsed = parse_gnu(line);
        assert_eq!(parsed[0].file, "blocks/a.luau");
        assert_eq!(parsed[0].message, "see b.luau:1.1-1.2: Kind: x");
    }
}
