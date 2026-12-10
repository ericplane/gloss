//! Tokens of Luau type text.

use crate::ParseError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Tok {
    /// An identifier: `number`, `read`, `t1`.
    Name,
    /// A string literal, unescaped.
    Str(String),
    /// A number. Only valid inside `typeof(...)`.
    Number,
    /// One of `( ) { } [ ] < > , : ; ? | & ~ = . @`.
    Punct(u8),
    /// `->`
    Arrow,
    /// `...`
    Ellipsis,
    /// A printer placeholder between stars: `*error-type*`, `*blocked*`.
    Star,
    /// The printer's truncation marker: `... *TRUNCATED*`.
    Truncated,
    /// Any other character. Only valid inside `typeof(...)`.
    Other,
    Eof,
}

#[derive(Debug, Clone)]
pub(crate) struct Token {
    pub kind: Tok,
    /// Byte range in the source.
    pub start: usize,
    pub end: usize,
}

const PUNCT: &[u8] = b"(){}[]<>,:;?|&~=.@";

/// Splits `src` into tokens, ending with [`Tok::Eof`].
pub(crate) fn lex(src: &str) -> Result<Vec<Token>, ParseError> {
    let bytes = src.as_bytes();
    let mut tokens = Vec::with_capacity(src.len() / 3 + 1);
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let start = i;
        let kind = match b {
            b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c => {
                i += 1;
                continue;
            }
            b'A'..=b'Z' | b'a'..=b'z' | b'_' => {
                i = scan_word(bytes, i);
                Tok::Name
            }
            b'0'..=b'9' => {
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'.'))
                {
                    i += 1;
                }
                Tok::Number
            }
            b'"' | b'\'' => {
                let (value, end) = string(src, i)?;
                i = end;
                Tok::Str(value)
            }
            b'-' if bytes.get(i + 1) == Some(&b'>') => {
                i += 2;
                Tok::Arrow
            }
            b'.' if bytes[i..].starts_with(b"...") => {
                i += 3;
                let mut j = i;
                while j < bytes.len() && bytes[j] == b' ' {
                    j += 1;
                }
                if bytes[j..].starts_with(b"*TRUNCATED*") {
                    i = j + "*TRUNCATED*".len();
                    Tok::Truncated
                } else {
                    Tok::Ellipsis
                }
            }
            b'*' => match star_end(bytes, i) {
                Some(end) => {
                    i = end;
                    if &src[start..end] == "*TRUNCATED*" {
                        Tok::Truncated
                    } else {
                        Tok::Star
                    }
                }
                None => {
                    i += 1;
                    Tok::Other
                }
            },
            _ if PUNCT.contains(&b) => {
                i += 1;
                Tok::Punct(b)
            }
            _ => {
                i += src[i..].chars().next().map_or(1, char::len_utf8);
                Tok::Other
            }
        };
        tokens.push(Token {
            kind,
            start,
            end: i,
        });
    }
    tokens.push(Token {
        kind: Tok::Eof,
        start: bytes.len(),
        end: bytes.len(),
    });
    Ok(tokens)
}

fn scan_word(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    i
}

/// The end of `*word*` starting at `i`, where the word is letters, digits, `-` and `_`.
fn star_end(bytes: &[u8], i: usize) -> Option<usize> {
    let mut j = i + 1;
    while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'-' | b'_')) {
        j += 1;
    }
    (j > i + 1 && bytes.get(j) == Some(&b'*')).then_some(j + 1)
}

/// Reads the string literal at `start` and returns its value and the byte after it.
fn string(src: &str, start: usize) -> Result<(String, usize), ParseError> {
    let bytes = src.as_bytes();
    let quote = bytes[start];
    let mut value: Vec<u8> = Vec::new();
    let mut i = start + 1;
    loop {
        let Some(&b) = bytes.get(i) else {
            return Err(ParseError {
                offset: start,
                message: "unterminated string".to_owned(),
            });
        };
        i += 1;
        if b == quote {
            break;
        }
        if b != b'\\' {
            value.push(b);
            continue;
        }
        let Some(&e) = bytes.get(i) else { continue };
        i += 1;
        match e {
            b'n' => value.push(b'\n'),
            b'r' => value.push(b'\r'),
            b't' => value.push(b'\t'),
            b'a' => value.push(0x07),
            b'b' => value.push(0x08),
            b'f' => value.push(0x0c),
            b'v' => value.push(0x0b),
            b'z' => {
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
            }
            b'x' => {
                let hex = src
                    .get(i..i + 2)
                    .and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(byte) => {
                        value.push(byte);
                        i += 2;
                    }
                    None => value.push(b'x'),
                }
            }
            b'0'..=b'9' => {
                let mut code = u32::from(e - b'0');
                let mut digits = 1;
                while digits < 3 && i < bytes.len() && bytes[i].is_ascii_digit() {
                    code = code * 10 + u32::from(bytes[i] - b'0');
                    i += 1;
                    digits += 1;
                }
                value.push(u8::try_from(code).unwrap_or(b'?'));
            }
            b'u' if bytes.get(i) == Some(&b'{') => {
                let close = src[i..].find('}').map(|k| i + k);
                let ch = close
                    .and_then(|close| u32::from_str_radix(&src[i + 1..close], 16).ok())
                    .and_then(char::from_u32);
                match (close, ch) {
                    (Some(close), Some(ch)) => {
                        let mut buf = [0; 4];
                        value.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        i = close + 1;
                    }
                    _ => value.push(b'u'),
                }
            }
            // `\\`, quotes, an escaped line break, or an unknown escape: the character itself.
            other => value.push(other),
        }
    }
    let value = String::from_utf8(value)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    Ok((value, i))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<Tok> {
        lex(src).unwrap().into_iter().map(|t| t.kind).collect()
    }

    #[test]
    fn splits_arrows_dots_and_markers() {
        assert_eq!(
            kinds("(...any) -> T..."),
            [
                Tok::Punct(b'('),
                Tok::Ellipsis,
                Tok::Name,
                Tok::Punct(b')'),
                Tok::Arrow,
                Tok::Name,
                Tok::Ellipsis,
                Tok::Eof
            ]
        );
        assert_eq!(
            kinds("{ A: ... *TRUNCATED*"),
            [
                Tok::Punct(b'{'),
                Tok::Name,
                Tok::Punct(b':'),
                Tok::Truncated,
                Tok::Eof
            ]
        );
        assert_eq!(kinds("*error-type*"), [Tok::Star, Tok::Eof]);
        assert_eq!(
            kinds("Foo<Bar<T>>"),
            [
                Tok::Name,
                Tok::Punct(b'<'),
                Tok::Name,
                Tok::Punct(b'<'),
                Tok::Name,
                Tok::Punct(b'>'),
                Tok::Punct(b'>'),
                Tok::Eof
            ]
        );
    }

    #[test]
    fn unescapes_strings() {
        let value = |src: &str| match &lex(src).unwrap()[0].kind {
            Tok::Str(s) => s.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(value(r#""a\"b""#), "a\"b");
        assert_eq!(value(r"'it\'s'"), "it's");
        assert_eq!(value(r#""tab\tnl\n\65\x42\u{48}""#), "tab\tnl\nABH");
        assert_eq!(value("'say \"hi\"'"), "say \"hi\"");
        assert!(lex("\"open").is_err());
    }
}
