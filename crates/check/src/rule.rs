//! The rule registry: ids, default levels and summaries.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::Level;
use crate::suggest::ParseNameError;

/// A check that `gloss check` runs, named by its kebab-case [id](Rule::id).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Rule {
    /// `missing-docs`: a public symbol has no description.
    MissingDocs,
    /// `param-mismatch`: the documented parameters disagree with the signature.
    ParamMismatch,
    /// `return-mismatch`: the documented return values disagree with the signature.
    ReturnMismatch,
    /// `redundant-tag`: a doc tag restates what the code already says.
    RedundantTag,
    /// `stale-signature`: the signature changed after its docs were last reviewed.
    StaleSignature,
    /// `orphan-doc`: docs describe a symbol that does not exist.
    OrphanDoc,
    /// `duplicate-doc`: a symbol is documented more than once in the same place.
    DuplicateDoc,
    /// `conflict`: a symbol is fully described both in source and in the docs folder.
    Conflict,
    /// `broken-link`: a link in a comment, docs file or guide resolves to nothing.
    BrokenLink,
    /// `unknown-member`: guide code uses something the package does not export.
    UnknownMember,
    /// `example`: a fenced Luau code example fails its check.
    Example,
    /// `untyped-export`: a public function has unannotated parameters.
    UntypedExport,
    /// `parse-error`: a file could not be parsed.
    ParseError,
    /// `doc-syntax`: a doc comment is malformed, such as a tag missing its argument.
    DocSyntax,
    /// `field-line`: a `.field` line describes a field the code declares in a table type.
    FieldLine,
    /// `probe-mismatch`: a shown type disagrees with the type the type checker computes.
    ProbeMismatch,
    /// `probe-imprecise`: the computed type fits the shown one but is more precise.
    ProbeImprecise,
    /// `probe-param-name`: a shown parameter name differs from the computed type's.
    ProbeParamName,
    /// `probe-missing`: a documented member is not on the type the type checker computes.
    ProbeMissing,
    /// `dts-missing`: a public Luau member, type or field has no TypeScript declaration.
    DtsMissing,
    /// `dts-unknown`: a TypeScript declaration has a member or field that Luau lacks.
    DtsUnknown,
    /// `dts-param-name`: a TypeScript parameter is named differently from the Luau one.
    DtsParamName,
    /// `dts-docs`: a TypeScript doc comment differs from the Luau docs.
    DtsDocs,
}

/// A rule's entry in the registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuleInfo {
    /// The rule.
    pub rule: Rule,
    /// The kebab-case id used in `gloss.toml`, output and baselines.
    pub id: &'static str,
    /// The level used when `gloss.toml` does not set one.
    pub default_level: Level,
    /// What the rule finds, in one line: lowercase, no trailing period.
    pub summary: &'static str,
}

const fn info(
    rule: Rule,
    id: &'static str,
    default_level: Level,
    summary: &'static str,
) -> RuleInfo {
    RuleInfo {
        rule,
        id,
        default_level,
        summary,
    }
}

const TABLE: [RuleInfo; 23] = [
    info(
        Rule::MissingDocs,
        "missing-docs",
        Level::Warn,
        "public symbol has no description",
    ),
    info(
        Rule::ParamMismatch,
        "param-mismatch",
        Level::Warn,
        "documented parameters disagree with the signature",
    ),
    info(
        Rule::ReturnMismatch,
        "return-mismatch",
        Level::Warn,
        "documented return values disagree with the signature",
    ),
    info(
        Rule::RedundantTag,
        "redundant-tag",
        Level::Allow,
        "doc tag restates what the code already says",
    ),
    info(
        Rule::StaleSignature,
        "stale-signature",
        Level::Warn,
        "signature changed since its docs were last reviewed",
    ),
    info(
        Rule::OrphanDoc,
        "orphan-doc",
        Level::Deny,
        "docs describe a symbol that does not exist",
    ),
    info(
        Rule::DuplicateDoc,
        "duplicate-doc",
        Level::Deny,
        "symbol is documented more than once",
    ),
    info(
        Rule::Conflict,
        "conflict",
        Level::Deny,
        "symbol is fully described both in source and in the docs folder",
    ),
    info(
        Rule::BrokenLink,
        "broken-link",
        Level::Deny,
        "link does not resolve to a symbol or page",
    ),
    info(
        Rule::UnknownMember,
        "unknown-member",
        Level::Warn,
        "guide code uses something the package does not export",
    ),
    info(
        Rule::Example,
        "example",
        Level::Warn,
        "code example fails its check",
    ),
    info(
        Rule::UntypedExport,
        "untyped-export",
        Level::Allow,
        "public function has unannotated parameters",
    ),
    info(
        Rule::ParseError,
        "parse-error",
        Level::Deny,
        "file could not be parsed",
    ),
    info(
        Rule::DocSyntax,
        "doc-syntax",
        Level::Warn,
        "doc comment is malformed",
    ),
    info(
        Rule::FieldLine,
        "field-line",
        Level::Allow,
        "field is described on a `.field` line rather than in the code",
    ),
    info(
        Rule::ProbeMismatch,
        "probe-mismatch",
        Level::Warn,
        "shown type disagrees with the type the type checker computes",
    ),
    info(
        Rule::ProbeImprecise,
        "probe-imprecise",
        Level::Allow,
        "shown type is looser than the type the type checker computes",
    ),
    info(
        Rule::ProbeParamName,
        "probe-param-name",
        Level::Warn,
        "shown parameter name differs from the computed type's",
    ),
    info(
        Rule::ProbeMissing,
        "probe-missing",
        Level::Warn,
        "documented member is not on the computed type",
    ),
    info(
        Rule::DtsMissing,
        "dts-missing",
        Level::Warn,
        "public Luau member, type or field has no TypeScript declaration",
    ),
    info(
        Rule::DtsUnknown,
        "dts-unknown",
        Level::Warn,
        "declared TypeScript member or field that Luau lacks",
    ),
    info(
        Rule::DtsParamName,
        "dts-param-name",
        Level::Warn,
        "parameter named differently in TypeScript than in Luau",
    ),
    info(Rule::DtsDocs, "dts-docs", Level::Warn, "doc comment in TypeScript differs from the Luau docs"),
];

/// The rule registry: every rule with its id, default level and summary, in [`Rule`] order.
pub static RULES: [RuleInfo; 23] = TABLE;

/// Every rule id, in registry order.
static IDS: [&str; 23] = {
    let mut ids = [""; 23];
    let mut i = 0;
    while i < TABLE.len() {
        ids[i] = TABLE[i].id;
        i += 1;
    }
    ids
};

impl Rule {
    /// Every rule, in registry order.
    pub const ALL: [Rule; 23] = [
        Rule::MissingDocs,
        Rule::ParamMismatch,
        Rule::ReturnMismatch,
        Rule::RedundantTag,
        Rule::StaleSignature,
        Rule::OrphanDoc,
        Rule::DuplicateDoc,
        Rule::Conflict,
        Rule::BrokenLink,
        Rule::UnknownMember,
        Rule::Example,
        Rule::UntypedExport,
        Rule::ParseError,
        Rule::DocSyntax,
        Rule::FieldLine,
        Rule::ProbeMismatch,
        Rule::ProbeImprecise,
        Rule::ProbeParamName,
        Rule::ProbeMissing,
        Rule::DtsMissing,
        Rule::DtsUnknown,
        Rule::DtsParamName,
        Rule::DtsDocs,
    ];

    /// The rule's registry entry.
    pub fn info(self) -> &'static RuleInfo {
        &RULES[self as usize]
    }

    /// The kebab-case id, such as `param-mismatch`.
    pub fn id(self) -> &'static str {
        self.info().id
    }

    /// The level used when `gloss.toml` does not set one.
    pub fn default_level(self) -> Level {
        self.info().default_level
    }

    /// What the rule finds, in one line.
    pub fn summary(self) -> &'static str {
        self.info().summary
    }

    /// Looks a rule up by its exact id.
    pub fn from_id(id: &str) -> Option<Rule> {
        RULES
            .iter()
            .find(|info| info.id == id)
            .map(|info| info.rule)
    }

    /// Every rule id, in registry order.
    pub(crate) fn ids() -> &'static [&'static str] {
        &IDS
    }
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.id())
    }
}

impl FromStr for Rule {
    type Err = ParseNameError;

    /// Parses a rule id. On failure the error suggests the closest id.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Rule::from_id(s).ok_or_else(|| ParseNameError::new("rule", s, Rule::ids()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_order_matches_the_enum() {
        assert_eq!(RULES.len(), Rule::ALL.len());
        for (index, rule) in Rule::ALL.into_iter().enumerate() {
            assert_eq!(rule as usize, index);
            assert_eq!(RULES[index].rule, rule);
            assert_eq!(IDS[index], RULES[index].id);
        }
    }

    #[test]
    fn ids_match_serde_names_and_parse_back() {
        for rule in Rule::ALL {
            assert_eq!(
                serde_json::to_string(&rule).unwrap(),
                format!("\"{}\"", rule.id())
            );
            assert_eq!(rule.id().parse::<Rule>(), Ok(rule));
            assert_eq!(Rule::from_id(rule.id()), Some(rule));
            assert_eq!(rule.to_string(), rule.id());
        }
    }

    #[test]
    fn summaries_are_one_lowercase_line() {
        for info in &RULES {
            let s = info.summary;
            assert!(!s.is_empty() && !s.contains('\n'), "{}", info.id);
            assert!(s.starts_with(|c: char| c.is_lowercase()), "{}", info.id);
            assert!(!s.ends_with('.'), "{}", info.id);
        }
    }

    #[test]
    fn default_levels_are_lenient_for_style_and_strict_for_broken_docs() {
        use Level::{Allow, Deny, Warn};
        let expected = [
            (Rule::MissingDocs, Warn),
            (Rule::ParamMismatch, Warn),
            (Rule::ReturnMismatch, Warn),
            (Rule::RedundantTag, Allow),
            (Rule::StaleSignature, Warn),
            (Rule::OrphanDoc, Deny),
            (Rule::DuplicateDoc, Deny),
            (Rule::Conflict, Deny),
            (Rule::BrokenLink, Deny),
            (Rule::UnknownMember, Warn),
            (Rule::Example, Warn),
            (Rule::UntypedExport, Allow),
            (Rule::ParseError, Deny),
            (Rule::DocSyntax, Warn),
            (Rule::FieldLine, Allow),
            (Rule::ProbeMismatch, Warn),
            (Rule::ProbeImprecise, Allow),
            (Rule::ProbeParamName, Warn),
            (Rule::ProbeMissing, Warn),
            (Rule::DtsMissing, Warn),
            (Rule::DtsUnknown, Warn),
            (Rule::DtsParamName, Warn),
            (Rule::DtsDocs, Warn),
        ];
        for (rule, level) in expected {
            assert_eq!(rule.default_level(), level, "{rule}");
        }
    }

    #[test]
    fn unknown_ids_suggest_the_closest_rule() {
        let err = "misisng-docs".parse::<Rule>().unwrap_err();
        assert_eq!(
            err.to_string(),
            "unknown rule `misisng-docs`; did you mean `missing-docs`?"
        );
        assert_eq!(
            "Parse_Error"
                .parse::<Rule>()
                .unwrap_err()
                .suggestion
                .as_deref(),
            Some("parse-error")
        );
        assert_eq!("frobnicate".parse::<Rule>().unwrap_err().suggestion, None);
    }
}
