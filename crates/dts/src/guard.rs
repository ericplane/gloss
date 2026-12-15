//! The check before writing: a rewritten file must have the same tokens as the original.

use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_parser::config::TokensParserConfig;
use oxc_span::SourceType;

/// Why a rewritten file was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardError {
    /// The new text does not parse.
    Parse(String),
    /// The tokens differ, at this byte of the new text.
    Tokens(usize),
}

impl std::fmt::Display for GuardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GuardError::Parse(message) => write!(f, "the new text does not parse: {message}"),
            GuardError::Tokens(at) => write!(f, "the new text has other tokens than the old, at byte {at}"),
        }
    }
}

/// Checks that `new` has the tokens of `old`, comments aside, so only comments and whitespace changed.
pub fn same_tokens(old: &str, new: &str) -> Result<(), GuardError> {
    let old_tokens = tokens(old).map_err(GuardError::Parse)?;
    let new_tokens = tokens(new).map_err(GuardError::Parse)?;
    for (index, new_token) in new_tokens.iter().enumerate() {
        match old_tokens.get(index) {
            Some(old_token) if old_token.0 == new_token.0 && old[old_token.1.clone()] == new[new_token.1.clone()] => {}
            _ => return Err(GuardError::Tokens(new_token.1.start)),
        }
    }
    if old_tokens.len() != new_tokens.len() {
        return Err(GuardError::Tokens(new.len()));
    }
    Ok(())
}

type Token = (oxc_parser::Kind, std::ops::Range<usize>);

fn tokens(text: &str) -> Result<Vec<Token>, String> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, text, SourceType::d_ts()).with_config(TokensParserConfig).parse();
    if let Some(error) = parsed.diagnostics.first() {
        return Err(error.message.to_string());
    }
    if parsed.fatal_error {
        return Err("the file could not be parsed".to_owned());
    }
    Ok(parsed.tokens.iter().map(|token| (token.kind(), token.start() as usize..token.end() as usize)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comment_changes_pass() {
        let old = "interface A {\n    /** Old. */\n    x: number;\n}\n";
        let new = "interface A {\n    /**\n     * New.\n     */\n    x: number; // kept\n}\n";
        assert_eq!(same_tokens(old, new), Ok(()));
    }

    #[test]
    fn other_changes_are_refused() {
        let old = "interface A {\n    x: number;\n}\n";
        assert!(matches!(same_tokens(old, "interface A {\n    x: string;\n}\n"), Err(GuardError::Tokens(_))));
        assert!(matches!(same_tokens(old, "interface A {\n    x: number;\n}\ntype B = 1;\n"), Err(GuardError::Tokens(_))));
        assert!(matches!(same_tokens(old, "interface A {\n    /** x: number;\n}\n"), Err(GuardError::Parse(_))));
    }
}
