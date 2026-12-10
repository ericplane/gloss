//! Severity levels.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::suggest::{ParseNameError, suggest};

/// How a rule's findings are treated, ordered from least to most severe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// The rule is off: its findings are not reported and never fail the check.
    Allow,
    /// Findings are reported as warnings. They fail the check only with `deny_warnings`.
    Warn,
    /// Findings are reported as errors and fail the check.
    Deny,
}

pub(crate) static NAMES: [&str; 3] = ["allow", "warn", "deny"];

impl Level {
    /// Every level, from least to most severe.
    pub const ALL: [Level; 3] = [Level::Allow, Level::Warn, Level::Deny];

    /// The name used in `gloss.toml` and JSON: `"allow"`, `"warn"` or `"deny"`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Level::Allow => "allow",
            Level::Warn => "warn",
            Level::Deny => "deny",
        }
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

impl FromStr for Level {
    type Err = ParseNameError;

    /// Parses a level; the error suggests the level meant, even for words such as `"error"`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "allow" => Ok(Level::Allow),
            "warn" => Ok(Level::Warn),
            "deny" => Ok(Level::Deny),
            _ => Err(ParseNameError {
                kind: "level",
                name: s.to_owned(),
                expected: &NAMES,
                suggestion: guess_level(s).map(|level| level.as_str().to_owned()),
            }),
        }
    }
}

/// Guesses which level a misspelt level, or another tool's word for one, was meant to be.
pub(crate) fn guess_level(s: &str) -> Option<Level> {
    match s.trim().to_lowercase().as_str() {
        "allow" | "allowed" | "off" | "none" | "ignore" | "ignored" | "disable" | "disabled"
        | "false" | "skip" | "silent" => Some(Level::Allow),
        "warn" | "warning" | "warnings" | "warned" => Some(Level::Warn),
        "deny" | "denied" | "error" | "errors" | "err" | "fail" | "forbid" | "strict" => {
            Some(Level::Deny)
        }
        _ => suggest(s, NAMES).and_then(|name| name.parse().ok()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serde_uses_lowercase_names() {
        assert_eq!(serde_json::to_string(&Level::Allow).unwrap(), r#""allow""#);
        assert_eq!(serde_json::to_string(&Level::Warn).unwrap(), r#""warn""#);
        assert_eq!(serde_json::to_string(&Level::Deny).unwrap(), r#""deny""#);
        assert_eq!(
            serde_json::from_str::<Level>(r#""warn""#).unwrap(),
            Level::Warn
        );
        assert!(serde_json::from_str::<Level>(r#""Warn""#).is_err());
    }

    #[test]
    fn levels_are_ordered_by_severity() {
        assert!(Level::Allow < Level::Warn && Level::Warn < Level::Deny);
        assert_eq!(Level::ALL.iter().max(), Some(&Level::Deny));
    }

    #[test]
    fn display_honours_width_for_tables() {
        assert_eq!(
            format!("{:<6}|{:>6}", Level::Warn, Level::Deny),
            "warn  |  deny"
        );
        assert_eq!(
            format!("{:<16}|", crate::Rule::OrphanDoc),
            "orphan-doc      |"
        );
    }

    #[test]
    fn parses_and_displays_round_trip() {
        for level in Level::ALL {
            assert_eq!(level.to_string().parse::<Level>(), Ok(level));
        }
    }

    #[test]
    fn parse_errors_suggest_the_intended_level() {
        let cases = [
            ("error", "deny"),
            ("Error", "deny"),
            ("warning", "warn"),
            ("Warn", "warn"),
            ("off", "allow"),
            ("ignore", "allow"),
            ("wran", "warn"),
            ("dney", "deny"),
        ];
        for (input, expected) in cases {
            let err = input.parse::<Level>().unwrap_err();
            assert_eq!(err.suggestion.as_deref(), Some(expected), "for {input:?}");
        }
    }

    #[test]
    fn parse_error_without_a_guess_lists_the_levels() {
        let err = "loud".parse::<Level>().unwrap_err();
        assert_eq!(err.suggestion, None);
        assert_eq!(
            err.to_string(),
            "unknown level `loud`; expected `allow`, `warn` or `deny`"
        );
    }
}
