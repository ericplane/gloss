//! Shell commands, simply: command names, keywords, flags, strings, variables, operators and
//! comments. In a `console` block only lines after a prompt (`$`, `%`, `>`, `❯`) are commands;
//! the rest is output and stays plain.

use crate::script::char_len;
use crate::{Class, Spans};

/// What carries over from one line to the next.
#[derive(Default)]
struct State {
    /// The quote of a string still open.
    quote: Option<u8>,
    /// The line ended with `\`.
    continued: bool,
}

pub(crate) fn spans(code: &str, console: bool) -> Spans {
    let mut spans = Spans::default();
    let mut state = State::default();
    let mut offset = 0;
    for line in code.split_inclusive('\n') {
        let mut start = offset;
        let command = if !console || state.quote.is_some() || state.continued {
            true
        } else if let Some(prompt) = prompt(line) {
            spans.push(offset, offset + prompt, Class::Punctuation);
            start += prompt;
            true
        } else {
            false
        };
        if command {
            let fresh = state.quote.is_none() && !state.continued;
            lex(code, start, offset + line.len(), fresh, &mut state, &mut spans);
        } else {
            state = State::default();
        }
        offset += line.len();
    }
    spans
}

/// The length of the prompt at the start of a console line, with the space after it.
fn prompt(line: &str) -> Option<usize> {
    ["$ ", "% ", "> ", "❯ "].iter().find(|prompt| line.starts_with(**prompt)).map(|prompt| prompt.len())
}

/// Lexes one line, `code[from..to]`. `fresh`: a new command starts at `from`.
fn lex(code: &str, from: usize, to: usize, fresh: bool, state: &mut State, spans: &mut Spans) {
    let bytes = &code.as_bytes()[..to];
    let mut command = fresh;
    let mut at = from;
    state.continued = false;
    if let Some(quote) = state.quote.take() {
        at = string_end(bytes, at, quote, state);
        spans.push(from, at, Class::String);
    }
    while at < to {
        let start = at;
        let byte = bytes[at];
        match byte {
            b' ' | b'\t' | b'\r' => at += 1,
            b'\n' => {
                at += 1;
                command = true;
            }
            b'\\' => {
                if matches!(bytes.get(at + 1), Some(b'\n') | None)
                    || (bytes.get(at + 1) == Some(&b'\r') && matches!(bytes.get(at + 2), Some(b'\n') | None))
                {
                    state.continued = true;
                }
                // Skip the escaped character whole, so the next token starts on a boundary.
                at = (at + 1 + bytes.get(at + 1).map_or(0, |&next| char_len(next))).min(to);
            }
            b'#' if at == from || matches!(bytes[at - 1], b' ' | b'\t') => {
                at = to;
                while at > start && matches!(bytes[at - 1], b'\n' | b'\r') {
                    at -= 1;
                }
                spans.push(start, at, Class::Comment);
                at = to;
            }
            b'\'' | b'"' => {
                at = string_end(bytes, at + 1, byte, state);
                spans.push(start, at, Class::String);
                command = false;
            }
            b'$' => {
                at = variable_end(bytes, at);
                if bytes.get(start + 1) == Some(&b'(') {
                    spans.push(start, at, Class::Punctuation);
                    command = true;
                } else {
                    spans.push(start, at, Class::Constant);
                    command = false;
                }
            }
            b'|' | b'&' | b';' => {
                while at < to && matches!(bytes[at], b'|' | b'&' | b';') {
                    at += 1;
                }
                // `&>` and `>&` redirect.
                if at < to && bytes[at] == b'>' {
                    at += 1;
                } else {
                    command = true;
                }
                spans.push(start, at, Class::Operator);
            }
            b'<' | b'>' => {
                while at < to && matches!(bytes[at], b'<' | b'>' | b'&') {
                    at += 1;
                }
                spans.push(start, at, Class::Operator);
            }
            b'(' | b')' | b'`' => {
                at += 1;
                spans.push(start, at, Class::Punctuation);
                command = byte != b')';
            }
            _ => {
                while at < to && !word_break(bytes[at]) {
                    at += char_len(bytes[at]);
                }
                at = at.min(to);
                let word = &code[start..at];
                let (class, next_command) = word_class(word, command);
                if let Some(eq) = word.find('=').filter(|_| command && assignment(word)) {
                    spans.push(start, start + eq, Class::Constant);
                    spans.push(start + eq, start + eq + 1, Class::Operator);
                } else if let Some(class) = class {
                    spans.push(start, at, class);
                }
                command = next_command;
            }
        }
    }
}

/// What a word is, and whether a command name can come after it.
fn word_class(word: &str, command: bool) -> (Option<Class>, bool) {
    if command {
        if assignment(word) {
            return (None, true);
        }
        if keyword(word) {
            // After these, a command follows; after `for`, `case` and `function`, a name.
            let then_command = !matches!(word, "for" | "case" | "function" | "select" | "in" | "esac" | "done" | "fi");
            return (Some(Class::Keyword), then_command);
        }
        if builtin(word) {
            return (Some(Class::Builtin), false);
        }
        // `sudo cmd` and the like run the next word.
        let prefix = matches!(word, "sudo" | "env" | "exec" | "nohup" | "time" | "command" | "xargs" | "npx");
        return (Some(Class::Function), prefix);
    }
    if word.len() > 1 && word.starts_with('-') {
        return (Some(Class::Attribute), false);
    }
    if word.bytes().all(|byte| byte.is_ascii_digit()) {
        return (Some(Class::Number), false);
    }
    (None, false)
}

/// `NAME=value` at the start of a command.
fn assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else { return false };
    let mut chars = name.chars();
    chars.next().is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn word_break(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | b'|' | b'&' | b';' | b'<' | b'>' | b'(' | b')' | b'`' | b'\'' | b'"' | b'$' | b'\\')
}

fn keyword(word: &str) -> bool {
    matches!(
        word,
        "if" | "then"
            | "else"
            | "elif"
            | "fi"
            | "for"
            | "while"
            | "until"
            | "do"
            | "done"
            | "case"
            | "esac"
            | "in"
            | "function"
            | "select"
            | "!"
            | "{"
            | "}"
            | "[["
            | "]]"
    )
}

fn builtin(word: &str) -> bool {
    matches!(
        word,
        "cd" | "echo"
            | "export"
            | "source"
            | "."
            | "alias"
            | "unalias"
            | "set"
            | "unset"
            | "exit"
            | "return"
            | "read"
            | "printf"
            | "test"
            | "["
            | "eval"
            | "shift"
            | "trap"
            | "type"
            | "ulimit"
            | "umask"
            | "wait"
            | "jobs"
            | "fg"
            | "bg"
            | "kill"
            | "pwd"
            | "pushd"
            | "popd"
            | "declare"
            | "local"
            | "readonly"
            | "let"
            | "true"
            | "false"
            | "break"
            | "continue"
    )
}

/// The end of a string whose opening `quote` came before `at`. An unclosed one runs to the end
/// of the line and stays open in `state`.
fn string_end(bytes: &[u8], mut at: usize, quote: u8, state: &mut State) -> usize {
    while at < bytes.len() {
        match bytes[at] {
            b'\\' if quote == b'"' => at += 2,
            byte if byte == quote => return at + 1,
            _ => at += 1,
        }
    }
    state.quote = Some(quote);
    bytes.len()
}

/// The end of `$name`, `${...}`, `$(` or a special parameter such as `$?` starting at `at`.
fn variable_end(bytes: &[u8], at: usize) -> usize {
    match bytes.get(at + 1) {
        Some(b'{') => bytes[at..].iter().position(|&byte| byte == b'}' || byte == b'\n').map_or(bytes.len(), |end| {
            at + end + usize::from(bytes[at + end] == b'}')
        }),
        Some(b'(') => at + 2,
        Some(byte) if byte.is_ascii_alphabetic() || *byte == b'_' => {
            let mut end = at + 1;
            while bytes.get(end).is_some_and(|&byte| byte.is_ascii_alphanumeric() || byte == b'_') {
                end += 1;
            }
            end
        }
        Some(byte) if byte.is_ascii_digit() || b"?#@*$!-".contains(byte) => at + 2,
        _ => at + 1,
    }
}
