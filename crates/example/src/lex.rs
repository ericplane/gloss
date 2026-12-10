//! Tokens and parse checks on top of full_moon, for code that may not parse.

use std::panic::{AssertUnwindSafe, catch_unwind};

use gloss_syntax::full_moon::tokenizer::{Lexer, LexerResult, TokenType};
use gloss_syntax::full_moon::{self, LuaVersion};

/// One token with its position. Lines and columns are 1-based; columns count characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tok {
    pub kind: Kind,
    /// Byte range in the source.
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub end_line: usize,
    pub col: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Kind {
    Ident(String),
    /// Keywords and punctuation, as written: `local`, `...`, `.`.
    Symbol(String),
    /// A comment's text without `--` (and without the brackets of a block comment).
    Comment {
        text: String,
        block: bool,
    },
    /// Strings, numbers and anything else that is code.
    Other,
    Whitespace,
}

impl Tok {
    pub fn is_trivia(&self) -> bool {
        matches!(self.kind, Kind::Whitespace | Kind::Comment { .. })
    }

    pub fn is_symbol(&self, text: &str) -> bool {
        matches!(&self.kind, Kind::Symbol(s) if s == text)
    }

    pub fn ident(&self) -> Option<&str> {
        match &self.kind {
            Kind::Ident(name) => Some(name),
            _ => None,
        }
    }
}

/// Every token of `source`, trivia included, minus characters the lexer rejects. Never panics.
pub(crate) fn tokens(source: &str) -> Vec<Tok> {
    let lexed = catch_unwind(AssertUnwindSafe(|| {
        match Lexer::new(source, LuaVersion::luau()).collect() {
            LexerResult::Ok(tokens) | LexerResult::Recovered(tokens, _) => tokens,
            LexerResult::Fatal(_) => Vec::new(),
        }
    }));
    let Ok(lexed) = lexed else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(lexed.len());
    for token in lexed {
        let kind = match token.token_type() {
            TokenType::Eof => continue,
            TokenType::Identifier { identifier } => Kind::Ident(identifier.to_string()),
            TokenType::Symbol { symbol } => Kind::Symbol(symbol.to_string()),
            TokenType::SingleLineComment { comment } => Kind::Comment {
                text: comment.to_string(),
                block: false,
            },
            TokenType::MultiLineComment { comment, .. } => Kind::Comment {
                text: comment.to_string(),
                block: true,
            },
            TokenType::Whitespace { .. } => Kind::Whitespace,
            _ => Kind::Other,
        };
        let (start, end) = (token.start_position(), token.end_position());
        out.push(Tok {
            kind,
            start: start.bytes(),
            end: end.bytes(),
            line: start.line(),
            end_line: end.line(),
            col: start.character(),
        });
    }
    out
}

/// The code tokens of `source`: no whitespace or comments.
pub(crate) fn code_tokens(source: &str) -> Vec<Tok> {
    tokens(source)
        .into_iter()
        .filter(|t| !t.is_trivia())
        .collect()
}

/// The first syntax error in `source`: 1-based (line, column) and message. Never panics.
pub(crate) fn first_error(source: &str) -> Option<(usize, usize, String)> {
    let parsed = catch_unwind(AssertUnwindSafe(|| {
        let result = full_moon::parse_fallible(source, LuaVersion::luau());
        result.errors().first().map(|error| {
            let (start, _) = error.range();
            (
                start.line(),
                start.character(),
                error.error_message().to_string(),
            )
        })
    }));
    match parsed {
        Ok(found) => found,
        Err(_) => Some((1, 1, "the parser panicked on this code".to_owned())),
    }
}

pub(crate) fn parses(source: &str) -> bool {
    first_error(source).is_none()
}

/// `source` with the bytes of each range replaced by spaces, so lines and columns stay put.
pub(crate) fn blank(source: &str, ranges: &[(usize, usize)]) -> String {
    let mut bytes = source.as_bytes().to_vec();
    for &(start, end) in ranges {
        let end = end.min(bytes.len());
        for byte in bytes.iter_mut().take(end).skip(start) {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    }
    // Callers blank only ASCII `...`, so this stays UTF-8; otherwise keep the original.
    String::from_utf8(bytes).unwrap_or_else(|_| source.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_are_one_based_and_count_characters() {
        let toks = code_tokens("local é = 1\n  x = 2 -- c");
        let x = toks.iter().find(|t| t.ident() == Some("x")).unwrap();
        assert_eq!((x.line, x.col), (2, 3));
        let comment = tokens("y = 1 --! error")
            .into_iter()
            .find(|t| matches!(t.kind, Kind::Comment { .. }))
            .unwrap();
        assert_eq!(
            comment.kind,
            Kind::Comment {
                text: "! error".into(),
                block: false
            }
        );
        assert_eq!(comment.col, 7);
    }
}
