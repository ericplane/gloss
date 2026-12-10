//! `gloss fix`: applies the fixes `gloss check` attaches to findings, in report order. A fix that
//! overlaps one already taken waits for the next run; a fix of several edits applies whole or not
//! at all. `field-line` fixes must leave the models unchanged, or nothing is written.

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use clap::Args;
use gloss_check::{Applicability, Diagnostic, Fix, Rule};
use gloss_edit::{Changes, TextEdit};
use gloss_model::PackageModel;

use crate::changes::{self, plural};
use crate::project::Project;
use crate::verify;
use crate::{Target, WriteArgs};

#[derive(Args)]
pub struct FixArgs {
    #[command(flatten)]
    pub target: Target,
    #[command(flatten)]
    pub write: WriteArgs,
    /// Also apply suggested fixes, which guess at intent or put docs where luau-lsp does not
    /// show them: a `--` comment made into docs, a misspelled name corrected to the nearest
    /// one, a description moved onto a `read` field
    #[arg(long)]
    pub suggested: bool,
    /// Only fixes from this rule, such as `redundant-tag` (repeatable)
    #[arg(long = "rule", value_name = "ID")]
    pub rules: Vec<String>,
    /// Only fixes for this symbol, or for the members of this container (repeatable)
    #[arg(long = "symbol", value_name = "NAME")]
    pub symbols: Vec<String>,
    /// Only fixes in this file, or in files under this folder (repeatable)
    #[arg(long = "file", value_name = "PATH")]
    pub files: Vec<PathBuf>,
}

pub fn run(args: FixArgs) -> anyhow::Result<u8> {
    let rules = args
        .rules
        .iter()
        .map(|id| id.parse::<Rule>().map_err(|error| anyhow::anyhow!("--rule: {error}")))
        .collect::<anyhow::Result<Vec<Rule>>>()?;
    let project = Project::open(&args.target)?;
    let files: Vec<String> = args.files.iter().map(|path| relative_to(&project.root, path)).collect();
    let built = project.build_models();
    let config = &project.config.check;
    let source = |file: &str| std::fs::read_to_string(project.root.join(file)).ok();

    let mut diagnostics: Vec<(Diagnostic, &PackageModel)> = built
        .iter()
        .flat_map(|b| {
            gloss_check::rules::run_with_sources(&b.model, &source)
                .into_iter()
                .filter_map(|diagnostic| config.apply(diagnostic))
                .map(|diagnostic| (diagnostic, &b.model))
        })
        .collect();
    diagnostics.sort_by(|(a, _), (b, _)| report_key(a).cmp(&report_key(b)));

    let mut taken: BTreeMap<String, Vec<Range<usize>>> = BTreeMap::new();
    let mut texts: BTreeMap<String, String> = BTreeMap::new();
    let mut seen: HashSet<&Fix> = HashSet::new();
    let mut changes = Changes::new(&project.root);
    // The `field-line` fixes alone, to prove they change no docs.
    let mut moves = Changes::new(&project.root);
    let (mut applied, mut overlapping, mut stale, mut not_suggested) = (0usize, Vec::new(), Vec::new(), 0usize);
    for (diagnostic, model) in &diagnostics {
        let Some(fix) = &diagnostic.fix else { continue };
        if !rules.is_empty() && !rules.contains(&diagnostic.rule) {
            continue;
        }
        if !args.symbols.is_empty() && !args.symbols.iter().any(|wanted| symbol_matches(Some(model), diagnostic, wanted)) {
            continue;
        }
        if !files.is_empty()
            && !files.iter().any(|path| {
                fix.files().iter().any(|file| in_path(file, path))
                    || in_path(&diagnostic.file, path)
            })
        {
            continue;
        }
        // Findings can share one fix (the split of a one-line type); it counts and applies once.
        if !seen.insert(fix) {
            continue;
        }
        if fix.applicability == Applicability::Suggested && !args.suggested {
            not_suggested += 1;
            continue;
        }
        for file in fix.files() {
            if !texts.contains_key(file) {
                let text = std::fs::read_to_string(project.root.join(file)).with_context(|| format!("reading {file}"))?;
                texts.insert(file.to_owned(), text);
            }
        }
        let Some(edits) = fix_edits(fix, &texts) else {
            stale.push(diagnostic.location());
            continue;
        };
        let overlaps = edits.iter().any(|(file, bytes, _)| {
            taken.get(*file).is_some_and(|ranges| ranges.iter().any(|range| conflicts(range, bytes)))
        });
        if overlaps {
            overlapping.push(diagnostic.location());
            continue;
        }
        for (file, bytes, replacement) in edits {
            taken.entry(file.to_owned()).or_default().push(bytes.clone());
            if diagnostic.rule == Rule::FieldLine {
                moves.edit(file, TextEdit::replace(bytes.clone(), replacement.clone()));
            }
            changes.edit(file, TextEdit::replace(bytes, replacement));
        }
        applied += 1;
    }

    if !moves.is_empty() {
        let after = verify::build_after(&project, &moves.resolve()?);
        let changed = verify::compare(&built, &after);
        if !changed.is_empty() {
            eprintln!(
                "error: these fixes would change the docs, so nothing was written; this is a bug in the \
                 `field-line` rule. Changed items:"
            );
            for line in &changed {
                eprintln!("  {line}");
            }
            return Ok(2);
        }
    }

    let code = changes::finish(&changes, &args.write, &format!("apply {}", plural(applied, "fix")))?;
    if !overlapping.is_empty() {
        eprintln!(
            "skipped {} that overlap a fix applied first; run `gloss fix` again to apply them:",
            plural(overlapping.len(), "fix")
        );
        list(&overlapping);
    }
    if !stale.is_empty() {
        eprintln!("skipped {} that no longer fit their file:", plural(stale.len(), "fix"));
        list(&stale);
    }
    if not_suggested > 0 {
        eprintln!(
            "{} not applied; add --suggested to apply them too",
            plural(not_suggested, "suggested fix")
        );
    }
    Ok(code)
}

fn list(locations: &[String]) {
    for location in locations.iter().take(20) {
        eprintln!("  {location}");
    }
    if locations.len() > 20 {
        eprintln!("  and {} more", locations.len() - 20);
    }
}

/// The order `gloss check` reports findings in: file, line, rule, then the rest.
#[allow(clippy::type_complexity)]
fn report_key(d: &Diagnostic) -> (&str, u32, &'static str, Option<u32>, Option<&str>, &str, gloss_check::Level, Option<&str>) {
    (&d.file, d.line, d.rule.id(), d.column, d.symbol.as_deref(), &d.message, d.level, d.help.as_deref())
}

/// Each edit of `fix` as `(file, bytes, replacement)` in `texts`, never covering a leading BOM.
/// `None` when a file is missing from `texts` or any edit no longer fits or overlaps another.
pub fn fix_edits<'f>(fix: &'f Fix, texts: &BTreeMap<String, String>) -> Option<Vec<(&'f str, Range<usize>, String)>> {
    let mut out = Vec::new();
    for file in fix.files() {
        let text = texts.get(file)?;
        for (bytes, replacement) in fix.to_bytes_in(file, text)? {
            out.push((file, past_bom(text, bytes), replacement.to_owned()));
        }
    }
    Some(out)
}

fn past_bom(text: &str, bytes: Range<usize>) -> Range<usize> {
    let bom = gloss_edit::bom_len(text);
    bytes.start.max(bom)..bytes.end.max(bom)
}

/// Whether two edits touch the same bytes, as [`gloss_edit::apply`] decides it.
fn conflicts(a: &Range<usize>, b: &Range<usize>) -> bool {
    match (a.is_empty(), b.is_empty()) {
        (false, false) => a.start < b.end && b.start < a.end,
        (true, false) => b.start < a.start && a.start < b.end,
        (false, true) => a.start < b.start && b.start < a.end,
        (true, true) => false,
    }
}

/// `path` as the project names files: relative to `root`, `/` separators, no `./`.
fn relative_to(root: &Path, path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let relative = absolute.strip_prefix(root).map(Path::to_path_buf).unwrap_or_else(|_| path.to_path_buf());
    let text = relative.to_string_lossy().replace('\\', "/");
    let mut text = text.as_str();
    while let Some(rest) = text.strip_prefix("./") {
        text = rest;
    }
    text.trim_end_matches('/').to_owned()
}

/// `file` is `path` or inside the folder `path`.
fn in_path(file: &str, path: &str) -> bool {
    path.is_empty() || file == path || file.strip_prefix(path).is_some_and(|rest| rest.starts_with('/'))
}

/// Whether the finding is about `wanted` or a member of it. Names resolve like doc links, so
/// `Signal.Connect` finds `Signal:Connect`; without a model they are compared as text.
fn symbol_matches(model: Option<&PackageModel>, diagnostic: &Diagnostic, wanted: &str) -> bool {
    let Some(symbol) = diagnostic.symbol.as_deref() else {
        return false;
    };
    if let Some(model) = model {
        let wanted_id = model.resolve_link(wanted).or_else(|| model.resolve_link(wanted.trim_start_matches("type ")));
        if let (Some(wanted_id), Some(found)) = (wanted_id, model.resolve_link(symbol)) {
            let mut current = Some(found.as_str());
            for _ in 0..model.items.len().max(1) {
                let Some(id) = current else { break };
                if id == wanted_id {
                    return true;
                }
                current = model.get(id).and_then(|item| item.parent.as_deref());
            }
            return false;
        }
    }
    let plain = |name: &str| name.trim().trim_start_matches("type ").replace(':', ".");
    let (symbol, wanted) = (plain(symbol), plain(wanted));
    symbol == wanted || symbol.strip_prefix(wanted.as_str()).is_some_and(|rest| rest.starts_with('.'))
}

#[cfg(test)]
mod tests {
    use gloss_check::FixEdit;

    use super::*;

    #[test]
    fn conflicts_match_apply() {
        assert!(conflicts(&(1..4), &(3..5)));
        assert!(!conflicts(&(1..3), &(3..5)), "adjacent");
        assert!(conflicts(&(1..4), &(2..2)), "an insert inside");
        assert!(!conflicts(&(1..4), &(1..1)), "an insert at the start");
        assert!(!conflicts(&(1..4), &(4..4)), "an insert at the end");
        assert!(!conflicts(&(2..2), &(2..2)), "two inserts");
        assert!(conflicts(&(2..3), &(2..5)), "same start");
    }

    #[test]
    fn paths_and_folders() {
        assert!(in_path("src/init.luau", "src/init.luau"));
        assert!(in_path("src/Server/init.luau", "src"));
        assert!(!in_path("src2/init.luau", "src"));
        let root = std::env::current_dir().unwrap();
        assert_eq!(relative_to(&root, Path::new("./src/init.luau")), "src/init.luau");
        assert_eq!(relative_to(&root, &root.join("src").join("x.luau")), "src/x.luau");
        assert_eq!(relative_to(&root, Path::new("src\\")), "src");
    }

    #[test]
    fn symbols_match_as_text_without_a_model() {
        let diagnostic = Diagnostic::new(Rule::ParamMismatch, "src/init.luau", 3, "x").with_symbol("Signal:Connect");
        assert!(symbol_matches(None, &diagnostic, "Signal:Connect"));
        assert!(symbol_matches(None, &diagnostic, "Signal.Connect"));
        assert!(symbol_matches(None, &diagnostic, "Signal"));
        assert!(!symbol_matches(None, &diagnostic, "Sig"));
        assert!(!symbol_matches(None, &diagnostic, "Server"));
    }

    fn texts(files: &[(&str, &str)]) -> BTreeMap<String, String> {
        files.iter().map(|(file, text)| ((*file).to_owned(), (*text).to_owned())).collect()
    }

    #[test]
    fn the_bom_is_never_replaced() {
        let fix = Fix::replace_lines("a", 1..=1, "");
        let bom = texts(&[("a", "\u{feff}--- x\nlocal y\n")]);
        assert_eq!(fix_edits(&fix, &bom), Some(vec![("a", 3..9, String::new())]));
        assert_eq!(fix_edits(&fix, &texts(&[("a", "--- x\n")])), Some(vec![("a", 0..6, String::new())]));
    }

    #[test]
    fn a_fix_of_several_edits_applies_whole_or_not_at_all() {
        let fix = Fix::replace_text("a", 1, "--[[", "--[=[").and_replace_text(2, "]]", "]=]");
        assert_eq!(
            fix_edits(&fix, &texts(&[("a", "--[[ Kept for\nold callers. ]]\n")])),
            Some(vec![("a", 0..4, "--[=[".to_owned()), ("a", 27..29, "]=]".to_owned())])
        );
        assert_eq!(fix_edits(&fix, &texts(&[("a", "--[[ Kept for\nold callers.\n")])), None, "one edit no longer fits");
        let overlapping = Fix::replace_text("a", 1, "--[[", "x").and_replace_text(1, "[[", "y");
        assert_eq!(fix_edits(&overlapping, &texts(&[("a", "--[[ x ]]\n")])), None);
    }

    #[test]
    fn a_fix_in_two_files_applies_in_both_or_neither() {
        let fix = Fix::replace_text("src/Types.luau", 1, "\tA: number,", "\t--- An a.\n\tA: number,")
            .and(FixEdit::replace_lines(2..=2, "").in_file("src/init.luau"));
        let both = texts(&[
            ("src/Types.luau", "\tA: number,\n"),
            ("src/init.luau", "--[=[\n\t.A number -- An a.\n]=]\n"),
        ]);
        assert_eq!(
            fix_edits(&fix, &both),
            Some(vec![
                ("src/Types.luau", 0..11, "\t--- An a.\n\tA: number,".to_owned()),
                ("src/init.luau", 6..26, String::new()),
            ])
        );
        let stale = texts(&[("src/Types.luau", "\tA: number,\n"), ("src/init.luau", "--[=[\n")]);
        assert_eq!(fix_edits(&fix, &stale), None, "line 2 of src/init.luau is gone");
        let unread = texts(&[("src/Types.luau", "\tA: number,\n")]);
        assert_eq!(fix_edits(&fix, &unread), None);
    }
}
