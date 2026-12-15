//! JSON, JSONC and JSON5: keys, strings, numbers, `true`, `false` and `null`, and comments.

use crate::script::{after_spaces, char_len, find, line_end, name_end, name_start, quoted};
use crate::{Class, Spans};

pub(crate) fn spans(code: &str) -> Spans {
    let bytes = code.as_bytes();
    let mut spans = Spans::default();
    let mut at = 0;
    while at < bytes.len() {
        let start = at;
        match bytes[at] {
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                at = line_end(bytes, at);
                spans.push(start, at, Class::Comment);
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                at = find(bytes, at + 2, b"*/").map_or(bytes.len(), |end| end + 2);
                spans.push(start, at, Class::Comment);
            }
            b'"' | b'\'' => {
                at = quoted(bytes, at);
                let class = if after_spaces(bytes, at) == Some(b':') { Class::Property } else { Class::String };
                spans.push(start, at, class);
            }
            b'-' | b'+' | b'.' | b'0'..=b'9' => {
                at += 1;
                while let Some(&byte) = bytes.get(at)
                    && (byte.is_ascii_alphanumeric()
                        || byte == b'.'
                        || byte == b'_'
                        || (matches!(byte, b'+' | b'-') && matches!(bytes[at - 1], b'e' | b'E')))
                {
                    at += 1;
                }
                spans.push(start, at, Class::Number);
            }
            b'{' | b'}' | b'[' | b']' | b',' | b':' => {
                at += 1;
                spans.push(start, at, Class::Punctuation);
            }
            byte if name_start(byte) => {
                at = name_end(bytes, at);
                let class = match &code[start..at] {
                    "true" | "false" | "null" => Some(Class::Constant),
                    "NaN" | "Infinity" => Some(Class::Number),
                    _ if after_spaces(bytes, at) == Some(b':') => Some(Class::Property),
                    _ => None,
                };
                if let Some(class) = class {
                    spans.push(start, at, class);
                }
            }
            byte => at += char_len(byte),
        }
    }
    spans
}
