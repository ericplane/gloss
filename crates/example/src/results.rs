//! Turning what luau-lsp reported about the generated files into diagnostics at Markdown
//! lines: locations, waivers for the guides' conventions, and expected errors.

use std::collections::{BTreeSet, HashSet};

use gloss_check::{Diagnostic, Level, Rule};

use crate::lex;
use crate::markdown::Block;

/// Where a line of a generated file came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    /// Line `n` (0-based) of the block's code.
    Block(usize),
    /// A hidden line from the overlay.
    Hidden,
    /// A `local _ = {` or `}` line shaping added, shown at the nearest block line.
    Wrapper(Option<usize>),
    /// Context gloss injected above the block.
    Injected,
}

/// One line of a generated file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    pub text: String,
    pub origin: Origin,
}

/// One problem in one block, before expectations are applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Finding {
    /// Index of the block.
    pub block: usize,
    /// Markdown line.
    pub line: u32,
    /// Markdown column, when the problem is in the block's own text.
    pub column: Option<u32>,
    /// A type or syntax error, as opposed to a lint.
    pub error: bool,
    /// `TypeError`, `SyntaxError` or a lint name.
    pub kind: String,
    pub message: String,
    pub help: Option<String>,
    /// Whether the location is a line of the block as written.
    pub in_block: bool,
}

/// The Markdown `(line, column, in_block, context)` of 1-based generated `line` and byte `col`.
/// Lines gloss added map to the fence line, with the added text as context.
pub(crate) fn locate(
    block: &Block,
    rows: &[Row],
    line: u32,
    col: u32,
) -> (u32, Option<u32>, bool, Option<String>) {
    let index = (line as usize)
        .saturating_sub(1)
        .min(rows.len().saturating_sub(1));
    match rows.get(index) {
        Some(Row {
            text,
            origin: Origin::Block(n),
        }) => (
            block.md_line(*n),
            Some(char_column(text, col).saturating_add(block.indent)),
            true,
            None,
        ),
        Some(Row {
            origin: Origin::Wrapper(Some(n)),
            ..
        }) => (block.md_line(*n), None, true, None),
        Some(Row {
            text,
            origin: Origin::Hidden,
        }) => (
            block.fence_line,
            None,
            false,
            Some(format!(
                "the error is in a hidden line from the overlay: `{}`",
                text.trim()
            )),
        ),
        Some(Row {
            text,
            origin: Origin::Injected,
        }) => (
            block.fence_line,
            None,
            false,
            Some(format!(
                "the error is in context gloss added above the block: `{}`",
                text.trim()
            )),
        ),
        _ => (block.fence_line, None, false, None),
    }
}

/// The 1-based character column of 1-based byte column `col` in `text`.
fn char_column(text: &str, col: u32) -> u32 {
    let byte = (col as usize).saturating_sub(1);
    text.char_indices().take_while(|(at, _)| *at < byte).count() as u32 + 1
}

/// Which guide convention, if any, excuses an error on lines `start..=end` of `rows`: elided
/// fields, or a placeholder require (`require(path.to.X)`, with `path` among `assumed`).
pub(crate) fn waiver(
    message: &str,
    rows: &[Row],
    start: u32,
    end: u32,
    assumed: &BTreeSet<String>,
) -> Option<&'static str> {
    let line = |n: u32| {
        rows.get((n as usize).saturating_sub(1))
            .map(|r| r.text.as_str())
    };
    if message.contains("missing field")
        && (start..=end.max(start)).any(|n| line(n).is_some_and(has_elision))
    {
        return Some("elided-fields");
    }
    if message.starts_with("Unknown require")
        && line(start).is_some_and(|text| require_roots(text).iter().any(|r| assumed.contains(*r)))
    {
        return Some("placeholder-require");
    }
    if let Some(alias) = unknown_module_type(message)
        && (assumed.contains(alias) || required_through_placeholder(rows, alias, assumed))
    {
        return Some("placeholder-module-type");
    }
    None
}

/// Whether `text` has an elision comment: `--[[ ...`, `--[==[ ...` or `-- ...`.
fn has_elision(text: &str) -> bool {
    text.match_indices("--").any(|(at, _)| {
        let mut rest = &text[at + 2..];
        if let Some(open) = rest.strip_prefix('[') {
            let level = open.trim_start_matches('=');
            match level.strip_prefix('[') {
                Some(inner) => rest = inner,
                None => return false,
            }
        }
        rest.trim_start().starts_with("...")
    })
}

/// The first identifier inside each `require(` on the line.
fn require_roots(text: &str) -> Vec<&str> {
    text.match_indices("require")
        .filter_map(|(at, _)| {
            let before = text[..at].chars().next_back();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                return None;
            }
            let rest = text[at + "require".len()..]
                .trim_start()
                .strip_prefix('(')?
                .trim_start();
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            let ident = &rest[..end];
            ident
                .chars()
                .next()
                .filter(|c| !c.is_ascii_digit())
                .map(|_| ident)
        })
        .collect()
}

/// `Fusion` for `Unknown type 'Fusion.Value'`.
fn unknown_module_type(message: &str) -> Option<&str> {
    let rest = message.strip_prefix("Unknown type '")?;
    let (alias, rest) = rest.split_once('.')?;
    let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let member = rest.split('\'').next()?;
    (ok(alias) && ok(member)).then_some(alias)
}

/// Whether the file has `local <alias> = require(<placeholder>...`.
fn required_through_placeholder(rows: &[Row], alias: &str, assumed: &BTreeSet<String>) -> bool {
    let text: Vec<&str> = rows.iter().map(|r| r.text.as_str()).collect();
    let toks = lex::code_tokens(&text.join("\n"));
    toks.windows(6).any(|w| {
        w[0].is_symbol("local")
            && w[1].ident() == Some(alias)
            && w[2].is_symbol("=")
            && w[3].ident() == Some("require")
            && w[4].is_symbol("(")
            && w[5].ident().is_some_and(|root| assumed.contains(root))
    })
}

/// Abbreviates the long quoted types luau-lsp prints, keeping the sentence around them.
pub(crate) fn compact(message: &str) -> String {
    let collapsed = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(collapsed.len());
    let mut rest = collapsed.as_str();
    while let Some(open) = rest.find('\'') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('\'') else {
            out.push('\'');
            rest = after;
            continue;
        };
        let quoted: Vec<char> = after[..close].chars().collect();
        out.push('\'');
        if quoted.len() >= 80 {
            out.extend(&quoted[..40]);
            out.push_str(" … ");
            out.extend(&quoted[quoted.len() - 30..]);
        } else {
            out.extend(&quoted);
        }
        out.push('\'');
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// The outcome of applying expectations to the findings.
#[derive(Debug, Default)]
pub(crate) struct Settled {
    pub diagnostics: Vec<Diagnostic>,
    /// Errors reported, unmet expectations included.
    pub errors: usize,
    /// Errors the guides expected (`fails`, `--! error`).
    pub expected: usize,
    /// Expectations no error met.
    pub unmet: usize,
    pub lints: usize,
    /// Blocks with at least one reported error.
    pub failing: BTreeSet<usize>,
}

/// Applies expectations to `findings` and reports those the `checked` blocks did not meet.
pub(crate) fn settle(
    blocks: &[Block],
    checked: &[usize],
    findings: Vec<Finding>,
    report_lints: bool,
) -> Settled {
    let mut settled = Settled::default();
    let mut seen = HashSet::new();
    let mut hit_lines = HashSet::new();
    let mut hit_blocks = HashSet::new();
    for finding in findings {
        let key = (
            finding.block,
            finding.line,
            finding.column,
            finding.kind.clone(),
            finding.message.clone(),
        );
        if !seen.insert(key) {
            continue;
        }
        let Some(block) = blocks.get(finding.block) else {
            continue;
        };
        if !finding.error {
            settled.lints += 1;
            if report_lints && finding.in_block {
                let mut diagnostic = Diagnostic::new(
                    Rule::Example,
                    block.md.clone(),
                    finding.line,
                    format!("{}: {}", finding.kind, finding.message),
                )
                .with_level(Level::Warn);
                if let Some(column) = finding.column {
                    diagnostic = diagnostic.with_column(column);
                }
                settled.diagnostics.push(diagnostic);
            }
            continue;
        }
        if block.info.fails || block.expect_lines.contains(&finding.line) {
            settled.expected += 1;
            hit_lines.insert((finding.block, finding.line));
            hit_blocks.insert(finding.block);
            continue;
        }
        let message = match finding.kind.as_str() {
            "SyntaxError" => format!("syntax error: {}", finding.message),
            _ => finding.message,
        };
        let mut diagnostic =
            Diagnostic::new(Rule::Example, block.md.clone(), finding.line, message);
        if let Some(column) = finding.column {
            diagnostic = diagnostic.with_column(column);
        }
        if let Some(help) = finding.help {
            diagnostic = diagnostic.with_help(help);
        }
        settled.errors += 1;
        settled.failing.insert(finding.block);
        settled.diagnostics.push(diagnostic);
    }
    for &index in checked {
        let Some(block) = blocks.get(index) else {
            continue;
        };
        let mut unmet = Vec::new();
        if block.info.fails && !hit_blocks.contains(&index) {
            unmet.push(
                Diagnostic::new(
                    Rule::Example,
                    block.md.clone(),
                    block.fence_line,
                    "this block is marked `fails` but type-checks without errors",
                )
                .with_help("remove `fails`, or make the example show the error the text describes"),
            );
        }
        for &line in &block.expect_lines {
            if !hit_lines.contains(&(index, line)) {
                unmet.push(
                    Diagnostic::new(
                        Rule::Example,
                        block.md.clone(),
                        line,
                        "this line is marked `--! error` but has no type error",
                    )
                    .with_help(
                        "remove the marker, or make the line show the error the text describes",
                    ),
                );
            }
        }
        if !unmet.is_empty() {
            settled.unmet += unmet.len();
            settled.errors += unmet.len();
            settled.failing.insert(index);
            settled.diagnostics.extend(unmet);
        }
    }
    settled
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::extract;

    fn rows(lines: &[(&str, Origin)]) -> Vec<Row> {
        lines
            .iter()
            .map(|(text, origin)| Row {
                text: (*text).to_owned(),
                origin: *origin,
            })
            .collect()
    }

    #[test]
    fn locations_map_through_injected_lines_and_indentation() {
        let md = "!!! note\n    ```lua\n    local é = 1\n    print(é + nil)\n    ```\n";
        let block = &extract("a.md", md)[0];
        let rows = rows(&[
            ("local x: any", Origin::Injected),
            ("local é = 1", Origin::Block(0)),
            ("print(é + nil)", Origin::Block(1)),
        ]);
        // `é` is two bytes, so `nil` starts at byte 12 but character 11.
        assert_eq!(locate(block, &rows, 3, 12), (4, Some(15), true, None));
        let (line, column, in_block, context) = locate(block, &rows, 1, 7);
        assert_eq!((line, column, in_block), (2, None, false));
        assert!(context.unwrap().contains("`local x: any`"));
        assert_eq!(locate(block, &rows, 9, 1).0, 4);
    }

    #[test]
    fn waivers_follow_the_guide_conventions() {
        let assumed: BTreeSet<String> = ["path".to_owned(), "Fusion".to_owned()].into();
        let file = rows(&[
            (
                "local Scribe = require(game.ReplicatedStorage.Scribe)",
                Origin::Injected,
            ),
            ("Scribe({", Origin::Block(0)),
            ("    Template = 1,", Origin::Block(1)),
            ("    --[[ ...required fields... ]]", Origin::Block(2)),
            ("})", Origin::Block(3)),
            (
                "local useScribe = require(path.to.ScribeFusion)(Fusion)",
                Origin::Block(4),
            ),
            ("local Lib = require(path.to.Lib)", Origin::Block(5)),
        ]);
        let missing = "Table type '{ Template: number }' not compatible with type 'Options' because the former is missing field 'Name'";
        assert_eq!(
            waiver(missing, &file, 2, 5, &assumed),
            Some("elided-fields")
        );
        assert_eq!(waiver(missing, &file, 2, 3, &assumed), None);
        assert_eq!(
            waiver("Unknown require: unsupported path", &file, 6, 6, &assumed),
            Some("placeholder-require")
        );
        assert_eq!(
            waiver("Unknown type 'Fusion.Value'", &file, 6, 6, &assumed),
            Some("placeholder-module-type")
        );
        assert_eq!(
            waiver("Unknown type 'Lib.Thing'", &file, 6, 6, &assumed),
            Some("placeholder-module-type")
        );
        assert_eq!(
            waiver("Unknown type 'Other.Thing'", &file, 6, 6, &assumed),
            None
        );
        assert!(
            has_elision("x = 1 -- ... more")
                && has_elision("--[==[ ... ]==]")
                && !has_elision("-- note")
        );
    }

    #[test]
    fn compact_abbreviates_long_quoted_types() {
        let long = "x".repeat(100);
        let message = format!("Value of type '{long}' could be\n   nil, not 'short'");
        let compacted = compact(&message);
        assert_eq!(
            compacted,
            format!(
                "Value of type '{} … {}' could be nil, not 'short'",
                "x".repeat(40),
                "x".repeat(30)
            )
        );
        assert_eq!(compact("can't 'a"), "can't 'a");
    }

    #[test]
    fn expectations_absorb_errors_and_must_be_met() {
        let md = "```lua fails\nx()\n```\n\n```lua\nlocal a: number = \"s\" --! error\nlocal b = 1 --! error\n```\n\n```lua fails\nlocal ok = 1\n```\n";
        let blocks = extract("a.md", md);
        let error = |block, line| Finding {
            block,
            line,
            column: Some(1),
            error: true,
            kind: "TypeError".into(),
            message: "bad".into(),
            help: None,
            in_block: true,
        };
        let findings = vec![error(0, 2), error(0, 2), error(1, 6)];
        let settled = settle(&blocks, &[0, 1, 2], findings, false);
        assert_eq!(settled.expected, 2);
        assert_eq!(settled.unmet, 2);
        let at: Vec<String> = settled.diagnostics.iter().map(|d| d.location()).collect();
        assert_eq!(at, ["a.md:7", "a.md:10"]);
        assert_eq!(settled.failing.iter().copied().collect::<Vec<_>>(), [1, 2]);
    }
}
