//! TOML: table headers, keys, strings, numbers and dates, booleans and comments.

use crate::script::{char_len, find, line_end, quoted};
use crate::{Class, Spans};

pub(crate) fn spans(code: &str) -> Spans {
    let bytes = code.as_bytes();
    let mut spans = Spans::default();
    // Open arrays (`[`) and inline tables (`{`).
    let mut opens: Vec<u8> = Vec::new();
    // A key comes next, not a value.
    let mut key = true;
    // Only spaces since the start of the line.
    let mut line_start = true;
    let mut at = 0;
    while at < bytes.len() {
        let start = at;
        match bytes[at] {
            b'\n' => {
                if opens.is_empty() {
                    key = true;
                }
                line_start = true;
                at += 1;
                continue;
            }
            b' ' | b'\t' | b'\r' => {
                at += 1;
                continue;
            }
            b'#' => {
                at = line_end(bytes, at);
                spans.push(start, at, Class::Comment);
            }
            b'[' if line_start && opens.is_empty() => {
                // A table header: `[name]` or `[[name]]`.
                let end = line_end(bytes, at);
                let depth = if bytes.get(at + 1) == Some(&b'[') { 2 } else { 1 };
                let close: &[u8] = if depth == 2 { b"]]" } else { b"]" };
                let name_end = find(&bytes[..end], at + depth, close).unwrap_or(end);
                spans.push(at, at + depth, Class::Punctuation);
                spans.push(at + depth, name_end, Class::Type);
                at = (name_end + close.len()).min(end);
                spans.push(name_end, at, Class::Punctuation);
                key = true;
            }
            quote @ (b'"' | b'\'') => {
                let triple = [quote; 3];
                at = if bytes.get(at..at + 3) == Some(triple.as_slice()) {
                    find(bytes, at + 3, &triple).map_or(bytes.len(), |end| end + 3)
                } else if quote == b'\'' {
                    find(&bytes[..line_end(bytes, at)], at + 1, b"'").map_or(line_end(bytes, at), |end| end + 1)
                } else {
                    quoted(bytes, at)
                };
                // Closing quotes of a multi-line string can run on: `""""` ends the string with a quote.
                while bytes.get(at) == Some(&quote) && bytes.get(start..start + 3) == Some(triple.as_slice()) {
                    at += 1;
                }
                spans.push(start, at, if key { Class::Property } else { Class::String });
            }
            b'=' => {
                at += 1;
                spans.push(start, at, Class::Operator);
                key = false;
            }
            b'.' if key => {
                at += 1;
                spans.push(start, at, Class::Punctuation);
            }
            byte @ (b'[' | b'{') => {
                at += 1;
                spans.push(start, at, Class::Punctuation);
                opens.push(byte);
                key = byte == b'{';
            }
            byte @ (b']' | b'}') => {
                at += 1;
                spans.push(start, at, Class::Punctuation);
                let open = if byte == b']' { b'[' } else { b'{' };
                if opens.last() == Some(&open) {
                    opens.pop();
                }
                key = false;
            }
            b',' => {
                at += 1;
                spans.push(start, at, Class::Punctuation);
                key = opens.last() == Some(&b'{');
            }
            byte if byte >= 0x80 || byte.is_ascii_graphic() => {
                // A bare key or value: up to a space or a character with a meaning of its own.
                while let Some(&byte) = bytes.get(at)
                    && !matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | b'=' | b',' | b'[' | b']' | b'{' | b'}' | b'#' | b'"' | b'\'')
                    && !(key && byte == b'.')
                {
                    at += char_len(byte);
                }
                at = at.min(bytes.len());
                let word = &code.as_bytes()[start..at];
                let class = if key {
                    Some(Class::Property)
                } else if word == b"true" || word == b"false" {
                    Some(Class::Constant)
                } else if word.first().is_some_and(|first| first.is_ascii_digit() || matches!(first, b'+' | b'-'))
                    || matches!(word, b"inf" | b"nan")
                {
                    Some(Class::Number)
                } else {
                    None
                };
                if let Some(class) = class {
                    spans.push(start, at, class);
                }
            }
            byte => at += char_len(byte),
        }
        line_start = false;
    }
    spans
}
