//! `gloss slim`: applies the `redundant-tag` fixes, deleting only lines that hold nothing but
//! comment text, and tidies the comments they leave. Any change to the models is a bug in the
//! rule: nothing is written and the exit code is 2.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Context as _;
use clap::Args;
use gloss_check::{Diagnostic, FixRange, Rule};
use gloss_edit::{Changes, LineIndex, TextEdit};
use gloss_model::{DocForm, DocSource};

use crate::changes::{self, plural};
use crate::project::{Built, Project};
use crate::verify;
use crate::{Target, WriteArgs};

#[derive(Args)]
pub struct SlimArgs {
    #[command(flatten)]
    pub target: Target,
    #[command(flatten)]
    pub write: WriteArgs,
    /// Also delete a one-line `--` comment directly below a `--[=[ ]=]` block that has prose:
    /// the hover line that repeats the block for editor tooltips
    #[arg(long)]
    pub hover_lines: bool,
}

pub fn run(args: SlimArgs) -> anyhow::Result<u8> {
    let project = Project::open(&args.target)?;
    let before = project.build_models();
    let fixes = redundant_fixes(&project, &before);
    let plan = Plan::new(&project, &before, &fixes, args.hover_lines)?;
    let files = plan.changes.resolve()?;

    let after = verify::build_after(&project, &files);
    let changed = verify::compare(&before, &after);
    if !changed.is_empty() {
        eprintln!(
            "error: these deletions would change the docs, so nothing was written; this is a bug in \
             the `redundant-tag` rule. Changed items:"
        );
        for line in &changed {
            eprintln!("  {line}");
        }
        return Ok(2);
    }

    let code = changes::finish_resolved(&project.root, &files, &args.write, &plan.summary())?;
    if !plan.skipped.is_empty() {
        eprintln!(
            "skipped {} on lines shared with code (slim never deletes a line that holds code):",
            plural(plan.skipped.len(), "tag")
        );
        for location in plan.skipped.iter().take(20) {
            eprintln!("  {location}");
        }
        if plan.skipped.len() > 20 {
            eprintln!("  and {} more", plan.skipped.len() - 20);
        }
    }
    Ok(code)
}

/// The edits `slim` makes, and what they count as.
#[derive(Default)]
struct Plan {
    changes: Changes,
    /// Tag lines deleted.
    tags: usize,
    /// Types deleted from tag lines that keep a description.
    types: usize,
    /// Blank lines deleted from the edges of a comment.
    blank: usize,
    /// `--[=[ ]=]` blocks deleted whole.
    blocks: usize,
    /// `--` hover lines deleted.
    hover: usize,
    /// Every line deleted.
    lines: usize,
    /// `file:line` of each fix left out because its line holds code.
    skipped: Vec<String>,
}

/// One file's work: the lines to delete, and edits inside lines.
#[derive(Default)]
struct FileWork<'m> {
    /// Fixes of the `redundant-tag` rule in this file, in report order.
    fixes: Vec<&'m Diagnostic>,
    /// Hover lines to delete (`--hover-lines`).
    hover: BTreeSet<u32>,
}

/// The `redundant-tag` findings whose fix is a single edit in a file the project checks.
fn redundant_fixes(project: &Project, built: &[Built]) -> Vec<Diagnostic> {
    let config = &project.config.check;
    built
        .iter()
        .flat_map(|b| gloss_check::rules::run(&b.model))
        .filter(|d| d.rule == Rule::RedundantTag)
        .filter(|d| d.fix.as_ref().is_some_and(|fix| fix.more.is_empty() && !config.is_ignored(&fix.file)))
        .collect()
}

impl Plan {
    /// The edits for `diagnostics`, from [`redundant_fixes`].
    fn new(project: &Project, built: &[Built], diagnostics: &[Diagnostic], hover_lines: bool) -> anyhow::Result<Plan> {
        let config = &project.config.check;
        let mut plan = Plan { changes: Changes::new(&project.root), ..Plan::default() };

        // Every doc comment of every item, by file: what a fix's line must sit inside.
        let mut docs: BTreeMap<&str, Vec<&DocSource>> = BTreeMap::new();
        for b in built {
            for item in b.model.items.values() {
                for doc in [&item.doc, &item.summary_comment].into_iter().flatten() {
                    docs.entry(doc.file.as_str()).or_default().push(doc);
                }
            }
        }
        for list in docs.values_mut() {
            list.sort_by_key(|doc| (doc.line, doc.end_line));
            list.dedup_by_key(|doc| (doc.line, doc.end_line));
        }

        let mut work: BTreeMap<String, FileWork> = BTreeMap::new();
        let mut seen = std::collections::HashSet::new();
        for diagnostic in diagnostics {
            let fix = diagnostic.fix.as_ref().expect("filtered on fixes");
            if seen.insert(fix) {
                work.entry(fix.file.clone()).or_default().fixes.push(diagnostic);
            }
        }
        if hover_lines {
            for b in built {
                for item in b.model.items.values() {
                    let (Some(doc), Some(note)) = (&item.doc, &item.note) else { continue };
                    let below_block = doc.form == DocForm::Block
                        && !doc.block.description.trim().is_empty()
                        && note.form == DocForm::DoubleDash
                        && note.file == doc.file
                        && note.line == note.end_line
                        && note.line == doc.end_line + 1;
                    if below_block && !config.is_ignored(&note.file) {
                        work.entry(note.file.clone()).or_default().hover.insert(note.line);
                    }
                }
            }
        }

        for (file, work) in &work {
            let text = std::fs::read_to_string(project.root.join(file))
                .with_context(|| format!("reading {file}"))?;
            let docs = docs.get(file.as_str()).map(Vec::as_slice).unwrap_or_default();
            plan.add_file(file, &text, docs, work);
        }
        Ok(plan)
    }

    fn add_file(&mut self, file: &str, text: &str, docs: &[&DocSource], work: &FileWork) {
        let index = LineIndex::new(text);
        let line_text = |line: u32| index.line_text(text, line).unwrap_or_default();
        let doc_at = |line: u32| docs.iter().copied().find(|doc| doc.line <= line && line <= doc.end_line);

        let mut deleted = BTreeSet::new();
        // Which fix deleted each line, to undo a block's fixes; and edits inside lines.
        let mut by_fix: Vec<(String, Vec<u32>)> = Vec::new();
        let mut edits = Vec::new();
        for diagnostic in &work.fixes {
            let fix = diagnostic.fix.as_ref().expect("filtered on fixes");
            let location = format!("{file}:{}", diagnostic.line);
            match &fix.range {
                FixRange::Lines { start, end } if fix.replacement.is_empty() => {
                    let lines: Vec<u32> = (*start..=*end).collect();
                    let fits = lines.iter().all(|&line| {
                        doc_at(line).is_some_and(|doc| comment_only(doc, line, line_text(line)))
                    });
                    if fits {
                        deleted.extend(lines.iter().copied());
                        by_fix.push((location, lines));
                    } else {
                        self.skipped.push(location);
                    }
                }
                range => {
                    let bytes = range.to_bytes(text).map(|bytes| guard_bom(text, bytes));
                    let fits = bytes.as_ref().is_some_and(|bytes| {
                        let (first, last) = (index.line_of(bytes.start), index.line_of(bytes.end));
                        (first..=last).all(|line| {
                            doc_at(line).is_some_and(|doc| comment_only(doc, line, line_text(line)))
                        })
                    });
                    match bytes {
                        Some(bytes) if fits => {
                            edits.push(TextEdit::replace(bytes, fix.replacement.clone()));
                            self.types += 1;
                        }
                        _ => self.skipped.push(location),
                    }
                }
            }
        }

        // Tidy each touched comment: drop emptied comments and new blank lines at its edges.
        for doc in docs {
            let touched = (doc.line..=doc.end_line).any(|line| deleted.contains(&line));
            if !touched || doc.form == DocForm::Entry {
                continue;
            }
            let content = match doc.form {
                DocForm::Block => doc.line + 1..=doc.end_line.saturating_sub(1),
                _ => doc.line..=doc.end_line,
            };
            let blank = |line: u32| is_blank(doc.form, line_text(line));
            let remaining: Vec<u32> = content.clone().filter(|line| !deleted.contains(line)).collect();
            if remaining.iter().all(|&line| blank(line)) {
                if doc.form != DocForm::Block {
                    self.blank += remaining.len();
                    deleted.extend(remaining);
                    continue;
                }
                let opener = after_opener(line_text(doc.line));
                let closer = before_closer(line_text(doc.end_line));
                match (opener, closer) {
                    (Some(first), Some(last)) if first.trim().is_empty() && last.trim().is_empty() => {
                        self.blank += remaining.len();
                        deleted.extend(remaining);
                        deleted.extend([doc.line, doc.end_line]);
                        self.blocks += 1;
                    }
                    // Prose on a delimiter line: the block is not empty.
                    (Some(_), Some(_)) => {}
                    // A delimiter shares its line with code: leave the whole comment alone.
                    _ => {
                        for (location, lines) in by_fix.iter_mut() {
                            if lines.iter().any(|line| content.contains(line)) {
                                for line in lines.iter() {
                                    deleted.remove(line);
                                }
                                lines.clear();
                                self.skipped.push(location.clone());
                            }
                        }
                    }
                }
                continue;
            }
            if content.clone().next().is_some_and(|line| !blank(line)) {
                for &line in remaining.iter().take_while(|&&line| blank(line)) {
                    deleted.insert(line);
                    self.blank += 1;
                }
            }
            if content.clone().next_back().is_some_and(|line| !blank(line)) {
                for &line in remaining.iter().rev().take_while(|&&line| blank(line)) {
                    deleted.insert(line);
                    self.blank += 1;
                }
            }
        }
        self.tags += by_fix.iter().filter(|(_, lines)| !lines.is_empty()).count();

        // Hover lines: a `--` line below a block, holding nothing else.
        for &line in &work.hover {
            let text = line_text(line).trim_start();
            if text.starts_with("--") && !text.starts_with("---") && !text.starts_with("--[") && deleted.insert(line) {
                self.hover += 1;
            }
        }

        self.lines += deleted.len();
        // An edit inside a line that goes anyway is moot.
        edits.retain(|edit: &TextEdit| !deleted.contains(&index.line_of(edit.range.start)));
        for (first, last) in runs(&deleted) {
            if let Some(range) = index.lines(first, last) {
                edits.push(TextEdit::delete(range));
            }
        }
        for edit in edits {
            self.changes.edit(file, edit);
        }
    }

    /// The summary's verb phrase, like "delete 1,138 lines (1,130 tags, 8 blank lines)".
    fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.tags > 0 {
            parts.push(plural(self.tags, "tag"));
        }
        if self.blank > 0 {
            parts.push(plural(self.blank, "blank line"));
        }
        if self.blocks > 0 {
            parts.push(plural(self.blocks, "emptied block"));
        }
        if self.hover > 0 {
            parts.push(plural(self.hover, "hover line"));
        }
        let mut what = Vec::new();
        if self.lines > 0 || self.types == 0 {
            let mut lines = plural(self.lines, "line");
            if !parts.is_empty() {
                lines.push_str(&format!(" ({})", parts.join(", ")));
            }
            what.push(lines);
        }
        if self.types > 0 {
            what.push(plural(self.types, "restated type"));
        }
        format!("delete {}", what.join(" and "))
    }
}

/// Whether line `line` of `doc`, whose text is `text`, holds nothing but comment text.
fn comment_only(doc: &DocSource, line: u32, text: &str) -> bool {
    let text = text.trim_start();
    match doc.form {
        DocForm::Block => doc.line < line && line < doc.end_line,
        DocForm::TripleDash => text.starts_with("---"),
        DocForm::DoubleDash => text.starts_with("--"),
        DocForm::Entry => true,
    }
}

/// A line with no text: blank in a block, `---` alone in a `---` group.
fn is_blank(form: DocForm, text: &str) -> bool {
    let text = text.trim();
    match form {
        DocForm::TripleDash => text.strip_prefix("---").is_some_and(|rest| rest.trim().is_empty()),
        DocForm::DoubleDash => text.strip_prefix("--").is_some_and(|rest| rest.trim().is_empty()),
        DocForm::Block | DocForm::Entry => text.is_empty(),
    }
}

/// The text after a block's opening `--[=[` (any level), or `None` when code comes before it.
fn after_opener(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix("--[")?;
    rest.trim_start_matches('=').strip_prefix('[')
}

/// The text before a block's closing `]=]` (any level), or `None` when code comes after it.
fn before_closer(line: &str) -> Option<&str> {
    let rest = line.trim_end().strip_suffix(']')?;
    rest.trim_end_matches('=').strip_suffix(']')
}

/// A byte range moved past a leading byte-order mark, which no fix may delete.
fn guard_bom(text: &str, bytes: std::ops::Range<usize>) -> std::ops::Range<usize> {
    let bom = gloss_edit::bom_len(text);
    bytes.start.max(bom)..bytes.end.max(bom)
}

/// Consecutive lines, as `(first, last)` runs.
fn runs(lines: &BTreeSet<u32>) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for &line in lines {
        match out.last_mut() {
            Some((_, last)) if *last + 1 == line => *last = line,
            _ => out.push((line, line)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delimiters() {
        assert_eq!(after_opener("--[=["), Some(""));
        assert_eq!(after_opener("\t--[==[  "), Some("  "));
        assert_eq!(after_opener("--[["), Some(""));
        assert_eq!(after_opener("--[=[ Starts it."), Some(" Starts it."));
        assert_eq!(after_opener("local x = 1 --[=["), None, "code first");
        assert_eq!(before_closer("]=]"), Some(""));
        assert_eq!(before_closer("  ]]"), Some("  "));
        assert_eq!(before_closer("\tDone. ]==]"), Some("\tDone. "));
        assert_eq!(before_closer("]=] function Server.Start()"), None, "code after");
        assert!(is_blank(DocForm::TripleDash, "\t---  "));
        assert!(!is_blank(DocForm::TripleDash, "--- @yields"));
        assert!(is_blank(DocForm::Block, "\t"));
    }

    #[test]
    fn consecutive_lines_become_runs() {
        let lines: BTreeSet<u32> = [1, 2, 3, 5, 7, 8].into_iter().collect();
        assert_eq!(runs(&lines), [(1, 3), (5, 5), (7, 8)]);
        assert!(runs(&BTreeSet::new()).is_empty());
    }

    #[test]
    fn the_bom_is_never_deleted() {
        let text = "\u{feff}--- @within X\n";
        assert_eq!(guard_bom(text, 0..17), 3..17);
        assert_eq!(guard_bom("plain", 0..2), 0..2);
    }

    #[test]
    fn the_model_check_refuses_a_fix_that_moves_a_description() {
        // A made-up fix: deleting `Lib.Start`'s `@param a` would hand `second`'s text to `a`.
        let source = "\
local Lib = {}

--[=[
\tStarts it.
\t@param a number
\t@param second string -- The second one.
]=]
function Lib.Start(a: number, b: string)
end

--[=[
\tStops it.
\t@param a number
]=]
function Lib.Stop(a: number)
end

return Lib
";
        let dir = std::env::temp_dir().join(format!("gloss-slim-model-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("default.project.json"), "{\"name\": \"Lib\", \"tree\": {\"$path\": \"src\"}}\n").unwrap();
        std::fs::write(dir.join("src/init.luau"), source).unwrap();
        let project = Project::open(&crate::Target { path: Some(dir.clone()), packages: Vec::new(), config: None }).unwrap();
        let before = project.build_models();

        let mut fixes = redundant_fixes(&project, &before);
        assert_eq!(fixes.len(), 1, "only `Lib.Stop`'s line: {fixes:?}");
        let start_line = source.lines().position(|line| line.trim() == "@param a number").unwrap() + 1;
        let start_line = u32::try_from(start_line).unwrap();
        fixes[0].line = start_line;
        fixes[0].fix.as_mut().unwrap().range = FixRange::Lines { start: start_line, end: start_line };
        let plan = Plan::new(&project, &before, &fixes, false).unwrap();
        let files = plan.changes.resolve().unwrap();
        let changed = verify::compare(&before, &verify::build_after(&project, &files));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(changed, ["Lib.Start: signature.params changed"]);
    }

    #[test]
    fn summaries_name_only_what_goes() {
        let plan = |tags, types, blank, blocks, hover, lines| Plan {
            changes: Changes::new("."),
            tags,
            types,
            blank,
            blocks,
            hover,
            lines,
            skipped: Vec::new(),
        };
        assert_eq!(plan(1_130, 0, 8, 0, 0, 1_138).summary(), "delete 1,138 lines (1,130 tags, 8 blank lines)");
        assert_eq!(plan(0, 0, 0, 0, 79, 79).summary(), "delete 79 lines (79 hover lines)");
        assert_eq!(
            plan(9, 1, 2, 1, 0, 13).summary(),
            "delete 13 lines (9 tags, 2 blank lines, 1 emptied block) and 1 restated type"
        );
        assert_eq!(plan(0, 2, 0, 0, 0, 0).summary(), "delete 2 restated types");
    }
}
