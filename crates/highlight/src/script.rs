//! TypeScript and JavaScript, simply: comments, strings and template strings, regex literals,
//! numbers, keywords, decorators, and names told apart by their neighbours.

use crate::{Class, Spans};

/// What the last token was, for regex literals and names.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Prev<'a> {
    Start,
    Name,
    Keyword(&'a str),
    /// A number, string, `)`, `]` or `}`: a `/` after it divides.
    Value,
    /// `.` or `?.`.
    Dot,
    /// `(`, `[`, `{`, `,`, `;` or `:`.
    Open(u8),
    Operator,
}

pub(crate) fn spans(code: &str) -> Spans {
    let bytes = code.as_bytes();
    let mut spans = Spans::default();
    let mut prev = Prev::Start;
    // Open brackets: `(`, `[`, `{`, and `$` for a `${` whose `}` goes back into a template string.
    let mut opens: Vec<u8> = Vec::new();
    // A newline came since the last token.
    let mut line_start = true;
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        let start = at;
        match byte {
            b'\n' => {
                line_start = true;
                at += 1;
                continue;
            }
            b' ' | b'\t' | b'\r' => {
                at += 1;
                continue;
            }
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                at = line_end(bytes, at);
                spans.push(start, at, Class::Comment);
                continue;
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                at = find(bytes, at + 2, b"*/").map_or(bytes.len(), |end| end + 2);
                spans.push(start, at, Class::Comment);
                continue;
            }
            b'"' | b'\'' => {
                at = quoted(bytes, at);
                spans.push(start, at, Class::String);
                prev = Prev::Value;
            }
            b'`' => {
                at = template(bytes, at + 1, &mut spans, start, &mut opens);
                prev = Prev::Value;
            }
            b'}' if opens.last() == Some(&b'$') => {
                opens.pop();
                spans.push(at, at + 1, Class::Punctuation);
                at = template(bytes, at + 1, &mut spans, at + 1, &mut opens);
                prev = Prev::Value;
            }
            b'0'..=b'9' => {
                at = number(bytes, at);
                spans.push(start, at, Class::Number);
                prev = Prev::Value;
            }
            b'.' if bytes.get(at + 1).is_some_and(u8::is_ascii_digit) => {
                at = number(bytes, at);
                spans.push(start, at, Class::Number);
                prev = Prev::Value;
            }
            b'/' if regex_may_follow(prev) && let Some(end) = regex(bytes, at) => {
                at = end;
                spans.push(start, at, Class::String);
                prev = Prev::Value;
            }
            b'@' if bytes.get(at + 1).is_some_and(|&next| name_start(next)) => {
                at = name_end(bytes, at + 1);
                spans.push(start, at, Class::Attribute);
                prev = Prev::Name;
            }
            _ if name_start(byte) => {
                at = name_end(bytes, at);
                let word = &code[start..at];
                // Object keys and members: in `{}`, or at the top level of a snippet.
                let keys = opens.last().is_none_or(|&open| open == b'{');
                let class = classify(word, prev, keys && line_start, keys, after_spaces(bytes, at));
                if let Some(class) = class {
                    spans.push(start, at, class);
                }
                prev = if class == Some(Class::Keyword) { Prev::Keyword(word) } else { Prev::Name };
            }
            b'{' | b'(' | b'[' | b',' | b';' | b':' => {
                if matches!(byte, b'{' | b'(' | b'[') {
                    opens.push(byte);
                }
                at += 1;
                spans.push(start, at, Class::Punctuation);
                prev = Prev::Open(byte);
            }
            b'}' | b')' | b']' => {
                let open = if byte == b'}' { b'{' } else if byte == b')' { b'(' } else { b'[' };
                if opens.last() == Some(&open) {
                    opens.pop();
                }
                at += 1;
                spans.push(start, at, Class::Punctuation);
                prev = Prev::Value;
            }
            b'.' if bytes.get(at + 1..at + 3) == Some(b"..".as_slice()) => {
                at += 3;
                spans.push(start, at, Class::Operator);
                prev = Prev::Operator;
            }
            b'.' => {
                at += 1;
                spans.push(start, at, Class::Punctuation);
                prev = Prev::Dot;
            }
            b'?' if bytes.get(at + 1) == Some(&b'.') && !bytes.get(at + 2).is_some_and(u8::is_ascii_digit) => {
                at += 2;
                spans.push(start, at, Class::Punctuation);
                prev = Prev::Dot;
            }
            b'+' | b'-' | b'*' | b'/' | b'%' | b'=' | b'!' | b'<' | b'>' | b'&' | b'|' | b'^' | b'~' | b'?' => {
                at += 1;
                // A run of operator characters, stopping before a comment.
                while let Some(&next) = bytes.get(at)
                    && b"+-*/%=!<>&|^~?".contains(&next)
                    && !(next == b'/' && matches!(bytes.get(at + 1), Some(b'/' | b'*')))
                {
                    at += 1;
                }
                spans.push(start, at, Class::Operator);
                prev = Prev::Operator;
            }
            _ => {
                at += char_len(byte);
                continue;
            }
        }
        line_start = false;
    }
    spans
}

/// The class of a name, from the token before it, the next character after spaces, and whether
/// it starts a line and may be an object key or member.
fn classify(word: &str, prev: Prev, line_start: bool, keys: bool, next: Option<u8>) -> Option<Class> {
    let call = next == Some(b'(');
    if prev == Prev::Dot {
        return Some(if call { Class::Function } else { Class::Property });
    }
    if reserved(word) {
        if word == "void" && matches!(prev, Prev::Open(b':') | Prev::Operator) {
            return Some(Class::Type);
        }
        return Some(Class::Keyword);
    }
    let name_follows = !matches!(next, Some(b'(' | b'=' | b':' | b',' | b')' | b'.' | b';' | b']' | b'}' | b'?'));
    if contextual(word) && name_follows {
        return Some(Class::Keyword);
    }
    if matches!(word, "true" | "false" | "null" | "undefined" | "NaN" | "Infinity") {
        return Some(Class::Constant);
    }
    if let Prev::Keyword(keyword) = prev {
        if keyword == "function" {
            return Some(Class::Function);
        }
        if matches!(keyword, "class" | "interface" | "enum" | "namespace" | "module" | "extends" | "implements" | "type") {
            return Some(Class::Type);
        }
    }
    let key_position = line_start
        || matches!(prev, Prev::Start | Prev::Open(b'{' | b',' | b';'))
        || matches!(prev, Prev::Keyword("readonly" | "static" | "public" | "private" | "protected" | "declare" | "abstract"));
    if keys && key_position && matches!(next, Some(b':' | b'?')) {
        return Some(Class::Property);
    }
    if matches!(word, "string" | "number" | "boolean" | "any" | "unknown" | "never" | "object" | "symbol" | "bigint") {
        return Some(Class::Type);
    }
    if global(word) {
        return Some(Class::Builtin);
    }
    if call {
        return Some(Class::Function);
    }
    // `PascalCase` names and one-letter type parameters such as `T`.
    let mut chars = word.chars();
    let upper = chars.next().is_some_and(|first| first.is_ascii_uppercase());
    (upper && (word.len() == 1 || chars.any(|c| c.is_ascii_lowercase()))).then_some(Class::Type)
}

fn reserved(word: &str) -> bool {
    matches!(
        word,
        "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "debugger"
            | "default"
            | "delete"
            | "do"
            | "else"
            | "enum"
            | "export"
            | "extends"
            | "finally"
            | "for"
            | "function"
            | "if"
            | "import"
            | "in"
            | "instanceof"
            | "let"
            | "new"
            | "return"
            | "super"
            | "switch"
            | "this"
            | "throw"
            | "try"
            | "typeof"
            | "var"
            | "void"
            | "while"
            | "with"
            | "yield"
            | "async"
            | "await"
    )
}

/// Words that are keywords only where a name or value follows them.
fn contextual(word: &str) -> bool {
    matches!(
        word,
        "abstract"
            | "accessor"
            | "as"
            | "asserts"
            | "declare"
            | "from"
            | "get"
            | "global"
            | "implements"
            | "infer"
            | "interface"
            | "is"
            | "keyof"
            | "module"
            | "namespace"
            | "of"
            | "override"
            | "private"
            | "protected"
            | "public"
            | "readonly"
            | "satisfies"
            | "set"
            | "static"
            | "type"
            | "unique"
    )
}

/// JavaScript's globals, roblox-ts's and Roblox's.
fn global(word: &str) -> bool {
    matches!(
        word,
        "console"
            | "Math"
            | "JSON"
            | "Object"
            | "Array"
            | "Promise"
            | "Symbol"
            | "Map"
            | "Set"
            | "WeakMap"
            | "WeakSet"
            | "Error"
            | "TypeError"
            | "RangeError"
            | "Number"
            | "String"
            | "Boolean"
            | "BigInt"
            | "Date"
            | "RegExp"
            | "Reflect"
            | "Proxy"
            | "Intl"
            | "globalThis"
            | "window"
            | "document"
            | "process"
            | "require"
            | "module"
            | "exports"
            | "setTimeout"
            | "setInterval"
            | "clearTimeout"
            | "clearInterval"
            | "fetch"
            | "parseInt"
            | "parseFloat"
            | "isNaN"
            | "isFinite"
            | "typeOf"
            | "typeIs"
            | "classIs"
            | "identity"
    ) || crate::roblox_global(word)
}

fn regex_may_follow(prev: Prev) -> bool {
    match prev {
        Prev::Start | Prev::Open(_) | Prev::Operator => true,
        Prev::Keyword(word) => !matches!(word, "this" | "super"),
        Prev::Name | Prev::Value | Prev::Dot => false,
    }
}

/// The end of a regex literal starting at `at`, if one closes on its line.
fn regex(bytes: &[u8], at: usize) -> Option<usize> {
    let mut index = at + 1;
    let mut class = false;
    loop {
        match *bytes.get(index)? {
            b'\n' | b'\r' => return None,
            b'\\' => index += 1,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => break,
            _ => {}
        }
        index += 1;
    }
    if index == at + 1 {
        return None;
    }
    index += 1;
    while bytes.get(index).is_some_and(u8::is_ascii_alphabetic) {
        index += 1;
    }
    Some(index)
}

/// Scans a template string from `at`, just after its `` ` `` or a `}`, pushing its spans from
/// `start`. Returns where the code after it starts: after the closing `` ` ``, or after a `${`.
fn template(bytes: &[u8], mut at: usize, spans: &mut Spans, start: usize, opens: &mut Vec<u8>) -> usize {
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'`' => {
                spans.push(start, at + 1, Class::String);
                return at + 1;
            }
            b'$' if bytes.get(at + 1) == Some(&b'{') => {
                spans.push(start, at, Class::String);
                spans.push(at, at + 2, Class::Punctuation);
                opens.push(b'$');
                return at + 2;
            }
            _ => at += 1,
        }
    }
    spans.push(start, bytes.len(), Class::String);
    bytes.len()
}

/// The end of a `'` or `"` string starting at `at`; an unclosed one ends with its line.
pub(crate) fn quoted(bytes: &[u8], at: usize) -> usize {
    let quote = bytes[at];
    let mut index = at + 1;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'\\' => index += 2,
            b'\n' => return index,
            _ if byte == quote => return index + 1,
            _ => index += 1,
        }
    }
    bytes.len()
}

/// The end of a number starting at `at`: decimal, hex, binary or octal, with `_` and `n`.
fn number(bytes: &[u8], at: usize) -> usize {
    let mut index = at;
    let digits = |index: &mut usize| {
        while bytes.get(*index).is_some_and(|&byte| byte.is_ascii_digit() || byte == b'_') {
            *index += 1;
        }
    };
    if bytes[at] == b'0' && matches!(bytes.get(at + 1), Some(b'x' | b'X' | b'b' | b'B' | b'o' | b'O')) {
        index += 2;
        while bytes.get(index).is_some_and(|&byte| byte.is_ascii_alphanumeric() || byte == b'_') {
            index += 1;
        }
        return index;
    }
    digits(&mut index);
    if bytes.get(index) == Some(&b'.') && bytes.get(index + 1) != Some(&b'.') {
        index += 1;
        digits(&mut index);
    }
    if matches!(bytes.get(index), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(index + 1), Some(b'+' | b'-')));
        if bytes.get(index + 1 + sign).is_some_and(u8::is_ascii_digit) {
            index += 1 + sign;
            digits(&mut index);
        }
    }
    if bytes.get(index) == Some(&b'n') {
        index += 1;
    }
    index
}

pub(crate) fn name_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte == b'$' || byte >= 0x80
}

/// The end of a name starting at `at`. Non-ASCII characters count as letters, so it always
/// ends on a character boundary.
pub(crate) fn name_end(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at).is_some_and(|&byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' || byte >= 0x80) {
        at += 1;
    }
    at
}

/// The first character after spaces and tabs from `at`.
pub(crate) fn after_spaces(bytes: &[u8], mut at: usize) -> Option<u8> {
    while matches!(bytes.get(at), Some(b' ' | b'\t')) {
        at += 1;
    }
    bytes.get(at).copied()
}

/// Where the line at `at` ends, before its `\n`.
pub(crate) fn line_end(bytes: &[u8], at: usize) -> usize {
    find(bytes, at, b"\n").unwrap_or(bytes.len())
}

pub(crate) fn find(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    let rest = bytes.get(from..)?;
    rest.windows(needle.len()).position(|window| window == needle).map(|index| from + index)
}

/// The length of the UTF-8 character that starts with `byte` (1 for a stray continuation byte).
pub(crate) fn char_len(byte: u8) -> usize {
    match byte {
        0xf0..=0xff => 4,
        0xe0..=0xef => 3,
        0xc0..=0xdf => 2,
        _ => 1,
    }
}
