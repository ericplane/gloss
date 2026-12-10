//! `gloss eject` moves long docs from source comments to the docs folder, leaving `---` summaries;
//! `gloss inline` moves them back. Every edit is read back with the real parsers, and the new
//! models are compared with the old: an unexpected difference writes nothing and exits 2.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::bail;
use clap::Args;
use gloss_doc::{CommentKind, DocBlock, RawComment, Tag, TagKind};
use gloss_edit::{Changes, LineIndex, TextEdit};
use gloss_model::{Declared, DocForm, DocSource, Item, PackageModel};
use gloss_sidecar::{DocFile, Entry, NewEntry, UNSORTED};

use crate::project::{Built, Project};
use crate::verify::ChangeKind;
use crate::{Target, WriteArgs, changes, verify};

/// What `eject` and `inline` move. One of the symbols, `--file` or `--all` is required.
#[derive(Args, Clone, Debug)]
pub struct Selection {
    /// Symbols to move, written as doc links write them (`Server`, `Server.Flush`,
    /// `type Server.Options`). A container brings all of its members
    #[arg(value_name = "SYMBOL")]
    pub symbols: Vec<String>,
    /// Move everything documented in this file: a source file for `eject`, a docs-folder file
    /// for `inline` (repeatable)
    #[arg(long, value_name = "PATH")]
    pub file: Vec<String>,
    /// Move everything
    #[arg(long, conflicts_with_all = ["symbols", "file"])]
    pub all: bool,
    /// Project directory [default: the nearest directory with a gloss.toml or package manifest]
    #[arg(long = "project", short = 'C', value_name = "DIR")]
    pub project: Option<PathBuf>,
    /// Only this package, by full or short name (repeatable)
    #[arg(long = "package", short = 'p', value_name = "NAME")]
    pub packages: Vec<String>,
    /// Read settings from this file instead of <project>/gloss.toml
    #[arg(long, value_name = "FILE")]
    pub config: Option<PathBuf>,
}

impl Selection {
    fn target(&self) -> Target {
        Target { path: self.project.clone(), packages: self.packages.clone(), config: self.config.clone() }
    }

    fn require(&self, verb: &str) -> anyhow::Result<()> {
        if self.symbols.is_empty() && self.file.is_empty() && !self.all {
            bail!("say what to {verb}: one or more symbols, --file <path> or --all");
        }
        Ok(())
    }
}

#[derive(Args)]
pub struct EjectArgs {
    #[command(flatten)]
    pub select: Selection,
    #[command(flatten)]
    pub write: WriteArgs,
}

#[derive(Args)]
pub struct InlineArgs {
    #[command(flatten)]
    pub select: Selection,
    #[command(flatten)]
    pub write: WriteArgs,
}

pub fn run_eject(args: EjectArgs) -> anyhow::Result<u8> {
    args.select.require("eject")?;
    let project = Project::open(&args.select.target())?;
    // Without `build_models`'s warning about a shared docs folder: `check_docs_folders` refuses.
    let before = project.build_models_with(&gloss_resolve::Overlay::new());
    let selected = select(&project, &before, &args.select, Direction::Eject)?;
    check_docs_folders(&project, &before, &selected)?;
    let mut sources = Sources::new(&project.root);
    let mut report = Report::new(&before);

    let mut plans: Vec<Vec<Eject>> = Vec::new();
    for (built, ids) in before.iter().zip(&selected) {
        let entries = EntryIndex::new(built);
        let redundant = Redundant::new(&built.model);
        let mut list = Vec::new();
        for id in ids {
            let Some(item) = built.model.get(id) else { continue };
            match plan_eject(built, item, &entries, &redundant, &mut sources) {
                Ok(Some(plan)) => list.push(plan),
                Ok(None) => {}
                Err(reason) => report.skip(&built.model.name, id, &reason),
            }
        }
        plans.push(list);
    }
    drop_shared_comments(&before, &mut plans, &mut report);

    let mut changes = Changes::new(&project.root);
    let mut replaces = Vec::new();
    for (built, list) in before.iter().zip(plans) {
        for plan in plan_docs(&project, built, list, &mut sources, &mut changes, &mut report) {
            if plan.promoted {
                report.promoted.insert((built.model.name.clone(), plan.id.clone()));
            }
            if plan.shortened {
                report.shortened.insert((built.model.name.clone(), plan.id.clone()));
            }
            replaces.push(plan.source);
        }
    }
    source_edits(&replaces, &mut sources, &mut changes);

    let files = changes.resolve()?;
    let after = verify::build_after(&project, &files);
    let (mut promoted, mut shortened, mut regrouped) = (Vec::new(), Vec::new(), Vec::new());
    let mut problems = Vec::new();
    for (old, new) in before.iter().zip(&after) {
        let package = &old.model.name;
        let summaries = |id: &str| {
            let summary = |model: &PackageModel| model.get(id).and_then(|item| item.summary.clone());
            (summary(&old.model), summary(&new.model))
        };
        // A class's type that has no docs of its own shows the class's summary, and follows it.
        let mut follows: HashMap<(Option<String>, Option<String>), bool> = HashMap::new();
        for (owner, id) in report.promoted.iter().chain(&report.shortened) {
            if owner == package {
                follows.insert(summaries(id), report.promoted.contains(&(owner.clone(), id.clone())));
            }
        }
        for change in verify::item_changes(&old.model, &new.model) {
            let key = (package.clone(), change.id.clone());
            // Allowed: promoted or shortened summaries (and their links), and regrouped members.
            let promotion = if report.promoted.contains(&key) {
                Some(true)
            } else if report.shortened.contains(&key) {
                Some(false)
            } else {
                follows.get(&summaries(&change.id)).copied()
            };
            let members = |model: &PackageModel| model.get(&change.id).map(|item| item.members.clone()).unwrap_or_default();
            let regroup = report.regrouped.contains(&key) && same_groups(&new.model, &members(&old.model), &members(&new.model));
            let fields = match &change.kind {
                ChangeKind::Changed(fields) => fields.as_slice(),
                _ => &[],
            };
            let summary = promotion.is_some() && fields.iter().any(|f| f == "summary");
            let allowed = !fields.is_empty()
                && fields.iter().all(|f| match f.as_str() {
                    "summary" | "links" => summary,
                    "members" => regroup,
                    _ => false,
                });
            if !allowed {
                problems.push(format!("{}{change}", report.prefix(package)));
                continue;
            }
            if summary {
                let text = new.model.get(&change.id).and_then(|item| item.summary.clone()).unwrap_or_default();
                let line = format!("{}{}: {text}", report.prefix(package), change.id);
                if promotion == Some(true) { promoted.push(line) } else { shortened.push(line) }
            }
            if fields.iter().any(|f| f == "members") {
                regrouped.push(format!("{}`{}`", report.prefix(package), change.id));
            }
        }
    }
    if !problems.is_empty() {
        return Ok(abort("eject", &problems));
    }

    let code = changes::finish_resolved(&project.root, &files, &args.write, &report.what("eject"))?;
    if !regrouped.is_empty() {
        let verb = if args.write.write { "wrote" } else { "would write" };
        eprintln!(
            "{verb} the members of {} group by group, the order their pages show; the model now lists them so: {}",
            changes::plural(regrouped.len(), "container"),
            regrouped.join(", ")
        );
    }
    let verb = if args.write.write { "used" } else { "would use" };
    if !promoted.is_empty() {
        eprintln!(
            "{verb} the hover line under the doc comment as the summary of {}:",
            changes::plural(promoted.len(), "item")
        );
        for line in &promoted {
            eprintln!("  {line}");
        }
    }
    if !shortened.is_empty() {
        eprintln!(
            "{verb} the first sentence as the summary of {}, whose first paragraph is too long for a `---` line:",
            changes::plural(shortened.len(), "item")
        );
        for line in &shortened {
            eprintln!("  {line}");
        }
    }
    report.print_skipped();
    Ok(code)
}

/// One item's docs on their way to the docs folder.
struct Eject {
    id: String,
    /// The container whose file the entry goes in: the item itself for a container.
    container: String,
    level: u8,
    /// The group heading the entry belongs under: its only `@tag`.
    group: Option<String>,
    signature: Option<String>,
    description: String,
    /// The body's tag lines.
    tags: Vec<String>,
    /// The tags go before the description, as they were in the doc comment.
    tags_first: bool,
    /// The first `@tag` line: its index in `tags`, and the tag. A group heading stands for it.
    first_tag: Option<(usize, String)>,
    /// The lines that replace the doc comment in source.
    source: Replace,
    /// The summary group's prose is the hover line that sat under the comment.
    promoted: bool,
    /// The summary group's prose is the first sentence of a summary too long for `---` lines.
    shortened: bool,
}

impl Eject {
    /// The entry's text under the group heading `under`, which stands for its first `@tag` line.
    fn render(&self, level: u8, under: Option<&str>, newline: &str) -> String {
        let skip = self.first_tag.as_ref().filter(|(_, tag)| Some(tag.as_str()) == under).map(|(at, _)| *at);
        let lines: Vec<&str> =
            self.tags.iter().enumerate().filter(|(i, _)| Some(*i) != skip).map(|(_, line)| line.as_str()).collect();
        let tags = lines.join("\n");
        let body = match (self.description.is_empty(), tags.is_empty()) {
            (true, _) => tags,
            (false, true) => self.description.clone(),
            (false, false) if self.tags_first => format!("{tags}\n\n{}", self.description),
            (false, false) => format!("{}\n\n{tags}", self.description),
        };
        gloss_sidecar::render_entry(
            &NewEntry { symbol: &self.id, level, signature: self.signature.as_deref(), body: &body },
            newline,
        )
    }
}

/// Whole lines `first..=last` (1-based) of `file` become `lines` (no line breaks).
#[derive(Debug, Clone)]
struct Replace {
    file: String,
    first: u32,
    last: u32,
    lines: Vec<String>,
}

/// The plan for one item, `None` when it has nothing to eject, or why it is skipped.
fn plan_eject(
    built: &Built,
    item: &Item,
    entries: &EntryIndex,
    redundant: &Redundant,
    sources: &mut Sources,
) -> Result<Option<Eject>, String> {
    let model = &built.model;
    let Some(doc) = &item.doc else { return Ok(None) };
    if !matches!(doc.form, DocForm::Block | DocForm::TripleDash) || is_summary_line(&doc.block) {
        return Ok(None);
    }
    if let Some((file, entry)) = entries.get(built, &item.id)
        && !entry.is_stub()
    {
        return Err(format!("it is also documented in {}:{}; keep one of the two", file.path, entry.line));
    }
    let container = if item.is_container() {
        item.id.clone()
    } else {
        match item.parent.as_deref().and_then(|parent| model.get(parent)).filter(|parent| parent.is_container()) {
            Some(parent) => parent.id.clone(),
            None => return Err("it is not in a container".into()),
        }
    };
    let Some(text) = sources.get(&doc.file) else {
        return Err(format!("{} could not be read", doc.file));
    };
    let index = LineIndex::new(text);
    if !holds_only_comment(text, &index, doc) {
        return Err("its doc comment shares a line with code".into());
    }

    // Replaced lines: the doc comment, a touching summary comment, and a hover line below.
    let (mut first, mut last) = (doc.line, doc.end_line);
    let summary_comment = item.summary_comment.as_ref().filter(|s| s.form != DocForm::Entry);
    let mut apart = false;
    if let Some(summary) = summary_comment {
        let touching = summary.file == doc.file && (summary.end_line + 1 == first || last + 1 == summary.line);
        if touching {
            if !holds_only_comment(text, &index, summary) {
                return Err("its summary comment shares a line with code".into());
            }
            first = first.min(summary.line);
            last = last.max(summary.end_line);
        } else {
            stays_apart(item, doc, summary)?;
            apart = true;
        }
    }
    let code = item.code.as_ref().filter(|_| item.declared == Declared::Code);
    let code_here = code.filter(|code| code.file == doc.file);
    let note = item.note.as_ref().filter(|note| {
        summary_comment.is_none()
            && note.file == doc.file
            && note.line == note.end_line
            && note.line == last + 1
            && code_here.is_some_and(|code| code.line == note.line + 1)
            && note.block.tags.is_empty()
            && !note.block.summary().trim().is_empty()
            && holds_only_comment(text, &index, note)
    });
    if let Some(note) = note {
        last = note.line;
    }
    if code_here.is_some_and(|code| code.line >= first && code.line <= last) {
        return Err("its doc comment shares lines with its declaration".into());
    }

    // Placement tags stay as written, needed or not, so `inline` puts back what the author wrote.
    let indent = gloss_edit::indent_of(index.line_text(text, first).unwrap_or("")).to_owned();
    let deleted = item.declared == Declared::Docs && !item.is_container();
    if deleted && item.summary.as_deref().map_or("", str::trim) != doc.block.summary().trim() {
        return Err("its summary comment would be lost".into());
    }
    let keeps_group = !deleted && !apart;
    let promoted = keeps_group && note.is_some();
    let mut shortened = false;
    let prose: Vec<String> = if !keeps_group {
        Vec::new()
    } else if let Some(note) = note {
        vec![note.block.summary().trim().to_owned()]
    } else if let Some(summary) = summary_comment {
        if !is_summary_group(&summary.block) {
            return Err(format!(
                "its summary comment at {}:{} says more than a summary, and only its first paragraph is in the docs; \
                 cut it to the summary first",
                summary.file, summary.line
            ));
        }
        summary.block.description.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect()
    } else {
        match item.summary.as_deref().map(str::trim).filter(|summary| !summary.is_empty()) {
            Some(summary) if summary == doc.block.summary() => {
                // A class's `---` line would lose its `@class` on the way back.
                let hover = doc.attached && !item.is_container();
                let (lines, cut) = summary_lines(summary, &doc.block.first_sentence(), &indent, hover);
                shortened = cut;
                lines
            }
            Some(summary) => vec![summary.to_owned()],
            None => Vec::new(),
        }
    };
    let mut placement: Vec<(TagKind, String)> = Vec::new();
    if keeps_group {
        let comments = summary_comment.into_iter().chain(std::iter::once(doc));
        for comment in comments {
            for tag in comment.block.tags.iter().filter(|tag| is_placement(&tag.kind, item)) {
                if !placement.iter().any(|(kind, _)| *kind == tag.kind) {
                    placement.push((tag.kind.clone(), tag_text(tag, comment, text, &index)));
                }
            }
        }
    }
    let kinds: Vec<TagKind> = placement.iter().map(|(kind, _)| kind.clone()).collect();
    let mut group = prose.clone();
    group.extend(placement.into_iter().map(|(_, line)| line));
    if !summary_group_reads(&group, &prose, &kinds) {
        return Err("its summary would not read back as one paragraph of prose".into());
    }
    let lines = group.iter().map(|line| format!("{indent}--- {line}")).collect();
    // Apart, the doc comment's lines alone go, and nothing replaces them.
    let source = Replace { file: doc.file.clone(), first, last, lines };

    let mut body = entry_body(item, doc, text, &index, redundant);
    // Without its restated tags, the doc may be just a summary line, which stays in source.
    let prose = doc.block.description.lines().filter(|line| !line.trim().is_empty()).count();
    if prose <= 1 && body.kinds.iter().all(is_placement_kind) {
        return Ok(None);
    }
    // An entry with only its `@tag` would be a stub under its heading; stubs take no group.
    if doc.block.description.trim().is_empty() && body.lines.len() == 1 {
        body.group = None;
    }
    let tags_first =
        doc.block.description_line().is_some_and(|line| doc.block.tags.iter().all(|tag| tag.line < line));
    let plan = Eject {
        id: item.id.clone(),
        container,
        level: if item.is_container() { 1 } else { 3 },
        group: body.group,
        signature: item.signature_block(),
        description: doc.block.description.clone(),
        tags: body.lines,
        tags_first,
        first_tag: body.first_tag,
        source,
        promoted,
        shortened,
    };
    let group_tag = plan.first_tag.as_ref().map(|(at, _)| *at);
    for under in [None, plan.group.as_deref()] {
        let expected: Vec<&TagKind> = body
            .kinds
            .iter()
            .enumerate()
            .filter(|(i, _)| under.is_none() || Some(*i) != group_tag)
            .map(|(_, kind)| kind)
            .collect();
        let rendered = plan.render(plan.level, under, "\n");
        if let Err(why) = entry_reads(&rendered, &plan.id, &plan.description, &expected, plan.signature.as_deref()) {
            return Err(format!("its docs would read differently in the docs folder ({why})"));
        }
    }
    Ok(Some(plan))
}

/// A doc that is only a summary line: at most one line of prose, and only placement tags.
fn is_summary_line(block: &DocBlock) -> bool {
    let prose = block.description.lines().filter(|line| !line.trim().is_empty()).count();
    prose <= 1 && block.tags.iter().all(|tag| is_placement_kind(&tag.kind))
}

fn is_placement_kind(kind: &TagKind) -> bool {
    matches!(
        kind,
        TagKind::Within(_)
            | TagKind::Class(_)
            | TagKind::Function(_)
            | TagKind::Method(_)
            | TagKind::Prop { .. }
            | TagKind::Type { .. }
            | TagKind::Interface(_)
    )
}

/// `@within`, or a declaring tag that names this item.
fn is_placement(kind: &TagKind, item: &Item) -> bool {
    match kind {
        TagKind::Within(_) => true,
        TagKind::Class(name)
        | TagKind::Function(name)
        | TagKind::Method(name)
        | TagKind::Interface(name)
        | TagKind::Prop { name, .. }
        | TagKind::Type { name, .. } => names_item(name, item),
        _ => false,
    }
}

fn names_item(written: &str, item: &Item) -> bool {
    let written = written.trim();
    let written = written.split('<').next().unwrap_or(written).trim();
    let last = written.rsplit(['.', ':']).next().unwrap_or(written);
    last == item.name || written == item.id
}

/// Whether the lines of `source` hold its comment and nothing else.
fn holds_only_comment(text: &str, index: &LineIndex, source: &DocSource) -> bool {
    let line = |n: u32| index.line_text(text, n).unwrap_or("");
    match source.form {
        DocForm::Block => {
            line(source.line).trim_start().starts_with("--[") && line(source.end_line).trim_end().ends_with(']')
        }
        DocForm::TripleDash => (source.line..=source.end_line).all(|n| line(n).trim_start().starts_with("---")),
        DocForm::DoubleDash => (source.line..=source.end_line).all(|n| line(n).trim_start().starts_with("--")),
        DocForm::Entry => false,
    }
}

/// A comment the model merges with an entry as its summary: one all-summary paragraph on at
/// most [`SUMMARY_LINES`] lines, and only placement tags.
fn is_summary_group(block: &DocBlock) -> bool {
    let prose = block.description.trim();
    prose.lines().count() <= SUMMARY_LINES
        && prose.split_whitespace().collect::<Vec<_>>().join(" ") == block.summary()
        && block.tags.iter().all(|tag| is_placement_kind(&tag.kind))
}

/// Fails unless `summary`, a summary comment away from the doc comment, can stay as the doc
/// comment moves: a `---` summary right above the declaration, and no `@within` in the doc.
fn stays_apart(item: &Item, doc: &DocSource, summary: &DocSource) -> Result<(), String> {
    let code = item.code.as_ref().filter(|_| item.declared == Declared::Code);
    let at_code = code.is_some_and(|code| code.file == summary.file && summary.end_line + 1 == code.line);
    let within = doc.block.tags.iter().any(|tag| matches!(tag.kind, TagKind::Within(_)));
    if !at_code || within || summary.form != DocForm::TripleDash {
        return Err(format!(
            "its doc comment at {}:{} is apart from its summary line at {}:{}; put them together first",
            doc.file, doc.line, summary.file, summary.line
        ));
    }
    if !is_summary_group(&summary.block) {
        return Err(format!(
            "its summary comment at {}:{} says more than a summary, and only its first paragraph is in the docs; \
             cut it to the summary first",
            summary.file, summary.line
        ));
    }
    Ok(())
}

/// The widest `---` summary line `eject` writes, in columns, with a tab as four.
const SUMMARY_WIDTH: usize = 100;
/// The most lines a summary can wrap over and still merge with its entry in `gloss_model`.
const SUMMARY_LINES: usize = 3;

/// The summary group's prose at `indent`: `summary` wrapped, if it fits on [`SUMMARY_LINES`]
/// lines; else `sentence` if `hover` (the flag says it was cut); else nothing.
fn summary_lines(summary: &str, sentence: &str, indent: &str, hover: bool) -> (Vec<String>, bool) {
    let margin = indent.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>() + "--- ".len();
    let mut width = SUMMARY_WIDTH.saturating_sub(margin).max(40);
    let lines = wrap(summary, width);
    if lines.len() <= SUMMARY_LINES {
        return (lines, false);
    }
    if !hover {
        return (Vec::new(), false);
    }
    let sentence = sentence.trim();
    let cut = !sentence.is_empty() && sentence != summary;
    let text = if cut { sentence } else { summary };
    loop {
        let lines = wrap(text, width);
        if lines.len() <= SUMMARY_LINES || width >= text.len() {
            return (lines, cut);
        }
        width += 10;
    }
}

/// `text` broken at spaces into lines of at most `width` characters where it can be, never
/// inside a code span, link or parentheses, nor before a word that would end the paragraph.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    let (mut ticks, mut depth) = (0usize, 0i32);
    for word in text.split(' ').filter(|word| !word.is_empty()) {
        let breakable = !line.is_empty() && ticks % 2 == 0 && depth <= 0 && continues_paragraph(word);
        if breakable && line.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
        for c in word.chars() {
            match c {
                '`' => ticks += 1,
                '[' | '(' if ticks % 2 == 0 => depth += 1,
                ']' | ')' if ticks % 2 == 0 => depth -= 1,
                _ => {}
            }
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// Whether a line can start with `word` and still continue the paragraph above it.
fn continues_paragraph(word: &str) -> bool {
    let first = word.chars().next().unwrap_or(' ');
    !first.is_ascii_digit() && !matches!(first, '@' | '#' | '>' | '|' | '-' | '*' | '+' | '`' | '~' | ':' | '=' | '!' | '[' | '<')
}

/// Whether the `---` lines (without dashes) read back as summary `prose` and placement `tags`.
fn summary_group_reads(lines: &[String], prose: &[String], tags: &[TagKind]) -> bool {
    if lines.is_empty() {
        return prose.is_empty() && tags.is_empty();
    }
    let raw: Vec<String> = lines.iter().map(|line| format!(" {line}")).collect();
    let raw = raw.join("\n");
    let block = gloss_doc::parse(&RawComment { kind: CommentKind::TripleDash, text: &raw, first_line: 1 });
    block.description == prose.join("\n")
        && is_summary_group(&block)
        && block.tags.iter().map(|t| &t.kind).eq(tags.iter())
        && block.problems.iter().all(|p| p.kind == gloss_doc::ProblemKind::NotMoonwave)
}

/// An entry's tags.
struct Body {
    /// The tag lines, in order.
    lines: Vec<String>,
    /// What each line reads as.
    kinds: Vec<TagKind>,
    first_tag: Option<(usize, String)>,
    group: Option<String>,
}

/// The doc's tags in Moonwave syntax, minus placement tags (unless declared in docs only) and
/// what `redundant-tag` says restates the code; an only `@tag` gives the entry's group.
fn entry_body(item: &Item, doc: &DocSource, text: &str, index: &LineIndex, redundant: &Redundant) -> Body {
    let block = &doc.block;
    let docs_only = item.declared == Declared::Docs;
    let code = item.code.as_ref().filter(|_| !docs_only);
    // A known shape, as `gloss_model`'s signature merge decides it.
    let known = code.filter(|c| c.declaration.is_some() || !c.params.is_empty() || c.returns.is_some());
    // A placement tag's type can go when the code has one, unless that one mentions `any`.
    let shows_doc_type = |_: &str| code.and_then(|c| c.ty.as_deref()).is_none_or(gloss_model::mentions_any);
    let restates = |tag: &Tag| redundant.get(&doc.file, tag.line);

    // A `@param` can go only when all match by name; else removing one shifts the others.
    let doc_keys: Vec<&str> = block
        .tags
        .iter()
        .filter_map(|t| match &t.kind {
            TagKind::Param { name, .. } => Some(param_key(name)),
            _ => None,
        })
        .filter(|key| *key != "self")
        .collect();
    let signature_keys: Vec<&str> = item
        .signature
        .iter()
        .flat_map(|s| s.params.iter())
        .map(|p| param_key(&p.name))
        .filter(|k| !k.is_empty())
        .collect();
    let by_name = item.kind.is_callable()
        && known.is_some()
        && doc_keys.iter().collect::<HashSet<_>>().len() == doc_keys.len()
        && doc_keys.iter().all(|key| signature_keys.contains(key));

    // `@return` tags are positional: only a restating run at the end can go.
    let returns: Vec<usize> = block
        .tags
        .iter()
        .enumerate()
        .filter(|(_, t)| matches!(t.kind, TagKind::Return { .. }))
        .map(|(i, _)| i)
        .collect();
    let mut keep_returns = returns.len();
    if item.kind.is_callable() && known.is_some_and(|c| c.returns.is_some()) {
        while keep_returns > 0 && {
            let tag = &block.tags[returns[keep_returns - 1]];
            matches!(tag.kind, TagKind::Return { desc: None, .. }) && restates(tag) == Some(Restated::Line)
        } {
            keep_returns -= 1;
        }
    }
    let dropped_returns: HashSet<usize> = returns[keep_returns..].iter().copied().collect();

    let tag_count = block.tags.iter().filter(|t| matches!(t.kind, TagKind::Tag(_))).count();
    let mut body = Body { lines: Vec::new(), kinds: Vec::new(), first_tag: None, group: None };
    for (i, tag) in block.tags.iter().enumerate() {
        let kind = &tag.kind;
        let kept: Option<TagKind> = if docs_only || !is_placement(kind, item) {
            match kind {
                TagKind::Param { name, desc, .. } if by_name && param_key(name) != "self" => match restates(tag) {
                    Some(Restated::Line) if desc.is_none() => None,
                    Some(Restated::Type) if desc.is_some() => {
                        Some(TagKind::Param { name: name.clone(), ty: None, desc: desc.clone() })
                    }
                    _ => Some(kind.clone()),
                },
                TagKind::Return { .. } if dropped_returns.contains(&i) => None,
                _ => Some(kind.clone()),
            }
        } else {
            // A placement tag: `@prop` and `@type` stay when the model shows their type.
            match kind {
                TagKind::Prop { ty: Some(ty), .. } | TagKind::Type { ty: Some(ty), .. } if shows_doc_type(ty) => {
                    Some(kind.clone())
                }
                _ => None,
            }
        };
        let Some(kept) = kept else { continue };
        let line = if kept == *kind { tag_text(tag, doc, text, index) } else { render_tag(&kept) };
        if let TagKind::Tag(name) = &kept
            && body.first_tag.is_none()
        {
            body.first_tag = Some((body.lines.len(), name.trim().to_owned()));
            if tag_count == 1 && !item.is_container() && group_safe(name) {
                body.group = Some(name.trim().to_owned());
            }
        }
        body.lines.push(line);
        body.kinds.push(kept);
    }
    body
}

/// A tag that can become a `## group` heading and read back as the same tag.
fn group_safe(tag: &str) -> bool {
    let trimmed = tag.trim();
    !trimmed.is_empty()
        && trimmed != UNSORTED
        && !trimmed.contains(['`', '\n', '\r', '<', '>', '[', ']', '*', '_', '\\'])
        && !trimmed.starts_with('#')
        && !trimmed.ends_with('#')
}

/// `timeout?` is `timeout`; `...args` is `...`.
fn param_key(name: &str) -> &str {
    let name = name.trim();
    let name = name.strip_suffix('?').unwrap_or(name);
    if name.starts_with("...") { "..." } else { name }
}

/// A kept tag's line as written if it reads back as the same tag, else Moonwave's form.
fn tag_text(tag: &Tag, doc: &DocSource, text: &str, index: &LineIndex) -> String {
    let canonical = render_tag(&tag.kind);
    let Ok(number) = u32::try_from(tag.line) else { return canonical };
    if doc.form == DocForm::Block && (number == doc.line || number == doc.end_line) {
        return canonical;
    }
    let Some(line) = index.line_text(text, number) else { return canonical };
    let mut line = line.trim();
    if doc.form == DocForm::TripleDash {
        line = line.strip_prefix("---").unwrap_or(line).trim();
    }
    let block = gloss_doc::parse_entry(line, 1);
    let same =
        block.description.is_empty() && block.problems.is_empty() && block.tags.len() == 1 && block.tags[0].kind == tag.kind;
    if same { line.to_owned() } else { canonical }
}

/// A tag in Moonwave syntax.
fn render_tag(kind: &TagKind) -> String {
    fn join(parts: &[Option<&str>]) -> String {
        parts.iter().flatten().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" ")
    }
    fn described(head: String, desc: &Option<String>) -> String {
        match desc {
            Some(desc) => format!("{head} -- {desc}"),
            None => head,
        }
    }
    match kind {
        TagKind::Class(name) => format!("@class {name}"),
        TagKind::Within(name) => format!("@within {name}"),
        TagKind::Function(name) => format!("@function {name}"),
        TagKind::Method(name) => format!("@method {name}"),
        TagKind::Prop { name, ty } => join(&[Some("@prop"), Some(name), ty.as_deref()]),
        TagKind::Type { name, ty } => join(&[Some("@type"), Some(name), ty.as_deref()]),
        TagKind::Interface(name) => format!("@interface {name}"),
        TagKind::Field { name, ty, desc } => described(join(&[Some("@field"), Some(name), ty.as_deref()]), desc),
        TagKind::Param { name, ty, desc } => described(join(&[Some("@param"), Some(name), ty.as_deref()]), desc),
        TagKind::Return { ty, desc } => described(join(&[Some("@return"), ty.as_deref()]), desc),
        TagKind::Error { ty, desc } => described(format!("@error {ty}"), desc),
        TagKind::Since(version) => format!("@since {version}"),
        TagKind::Deprecated { version, desc } => described(join(&[Some("@deprecated"), version.as_deref()]), desc),
        TagKind::Tag(name) => format!("@tag {name}"),
        TagKind::External { name, url } => format!("@external {name} {url}"),
        TagKind::Index(name) => format!("@__index {name}"),
        TagKind::Unknown { name, rest } => join(&[Some(&format!("@{name}")), Some(rest)]),
        other => format!("@{}", other.name()),
    }
}

/// Fails unless `rendered` reads back as one entry with exactly these parts.
fn entry_reads(
    rendered: &str,
    symbol: &str,
    description: &str,
    tags: &[&TagKind],
    signature: Option<&str>,
) -> Result<(), String> {
    let file = gloss_sidecar::parse("entry.md", rendered);
    let [entry] = file.entries.as_slice() else {
        return Err("a heading in the text would split it".into());
    };
    if entry.symbol != symbol {
        return Err("its heading would name another symbol".into());
    }
    if entry.block.description != description {
        return Err("the description would change".into());
    }
    if !entry.block.tags.iter().map(|t| &t.kind).eq(tags.iter().copied()) {
        return Err("the tags would change".into());
    }
    if entry.signature.as_ref().map(|s| s.text.replace('\r', "")) != signature.map(str::to_owned) {
        return Err("the signature block would change".into());
    }
    if let Some(problem) = file.problems.first() {
        return Err(problem.message.clone());
    }
    Ok(())
}

/// Skips items whose doc comment also documents another item, which would lose its docs.
fn drop_shared_comments(before: &[Built], plans: &mut [Vec<Eject>], report: &mut Report) {
    let mut users: HashMap<(String, u32), Vec<(String, String)>> = HashMap::new();
    for built in before {
        for item in built.model.items.values() {
            for source in [&item.doc, &item.summary_comment].into_iter().flatten() {
                if source.form == DocForm::Entry {
                    continue;
                }
                users.entry((source.file.clone(), source.line)).or_default().push((built.model.name.clone(), item.id.clone()));
            }
        }
    }
    for (built, list) in before.iter().zip(plans.iter_mut()) {
        let package = &built.model.name;
        list.retain(|plan| {
            let Some(doc) = built.model.get(&plan.id).and_then(|item| item.doc.as_ref()) else { return true };
            let mut others: Vec<String> = users
                .get(&(doc.file.clone(), doc.line))
                .into_iter()
                .flatten()
                .filter(|(p, id)| !(p == package && *id == plan.id))
                .map(|(p, id)| if p == package { format!("`{id}`") } else { format!("`{id}` in {p}") })
                .collect();
            if others.is_empty() {
                return true;
            }
            others.dedup();
            report.skip(package, &plan.id, &format!("its doc comment also documents {}", others.join(", ")));
            false
        });
    }
}

/// Plans the docs-folder side of `list`: entries in member order, and group headings. Returns
/// the items that made it; the others are skipped in `report`.
fn plan_docs(
    project: &Project,
    built: &Built,
    list: Vec<Eject>,
    sources: &mut Sources,
    changes: &mut Changes,
    report: &mut Report,
) -> Vec<Eject> {
    let model = &built.model;
    let package = model.name.clone();
    let entries = EntryIndex::new(built);
    let short = built.package.short_name().to_owned();

    let mut by_container: BTreeMap<String, Vec<Eject>> = BTreeMap::new();
    for plan in list {
        by_container.entry(plan.container.clone()).or_default().push(plan);
    }

    let mut kept = Vec::new();
    let mut file_edits: BTreeMap<usize, Vec<TextEdit>> = BTreeMap::new();
    let mut new_files: BTreeMap<String, String> = BTreeMap::new();
    for (container_id, plans) in by_container {
        let Some(container) = model.get(&container_id) else { continue };
        let members = &container.members;
        let mut ejected: BTreeMap<String, Eject> = plans.into_iter().map(|p| (p.id.clone(), p)).collect();
        let mut done: Vec<Eject> = Vec::new();
        let mut edits: Vec<(usize, TextEdit)> = Vec::new();
        let mut entry_count = 0;

        // Stubs already holding an ejected item's place are filled in where they are.
        let mut fills: Vec<(usize, TextEdit)> = Vec::new();
        let in_place: Vec<String> = ejected.keys().filter(|id| entries.contains(id)).cloned().collect();
        for id in in_place {
            let plan = ejected.remove(&id).expect("listed");
            let Some((file_index, entry)) = entries.locate(built, &id) else { continue };
            let file = &built.files[file_index];
            let under = entry.group.as_deref().filter(|g| *g != UNSORTED);
            if let Some(group) = under
                && plan.first_tag.as_ref().is_none_or(|(_, tag)| tag != group)
            {
                report.skip(&package, &id, &format!("its stub at {}:{} is under `## {group}`", file.path, entry.line));
                continue;
            }
            fills.push((file_index, TextEdit::replace(entry.range.clone(), plan.render(entry.level, under, file.newline))));
            entry_count += 1;
            done.push(plan);
        }

        // The rest in member order: that moves no entry-less member, so none needs a stub.
        let mut fresh: Vec<Eject> = members.iter().filter_map(|member| ejected.remove(member)).collect();
        let title_plan = ejected.remove(&container_id);
        for id in ejected.into_keys() {
            report.skip(&package, &id, &format!("it is not listed among the members of `{container_id}`"));
        }
        // Members in a section of their own go group by group when their page stays the same.
        if fresh.len() > 1 && !members.iter().any(|m| entries.contains(m)) {
            let mut groups: Vec<Option<String>> = Vec::new();
            for plan in &fresh {
                if !groups.contains(&plan.group) {
                    groups.push(plan.group.clone());
                }
            }
            let rank = |plan: &Eject| groups.iter().position(|group| *group == plan.group);
            let mut grouped: Vec<usize> = (0..fresh.len()).collect();
            grouped.sort_by_key(|&i| rank(&fresh[i]));
            let ids: Vec<&str> = grouped.iter().map(|&i| fresh[i].id.as_str()).collect();
            let order = order_with_entries(members, &ids);
            if order != *members && same_groups(model, members, &order) {
                let mut slots: Vec<Option<Eject>> = fresh.into_iter().map(Some).collect();
                fresh = grouped.iter().filter_map(|&i| slots[i].take()).collect();
                report.regrouped.insert((package.clone(), container_id.clone()));
            }
        }

        // Where: after the container's last entry, else at the top of a file of its own.
        let holding: Vec<(usize, usize)> =
            std::iter::once(&container_id).chain(members).filter_map(|id| entries.position(id)).collect();
        let target = holding.iter().map(|&(file, _)| file).max();
        // A new file takes the line breaks of the container's own source file.
        let path = project.layout.container_file(&short, &container_id);
        let newline = match target {
            Some(file) => built.files[file].newline,
            None => match (built.files.iter().find(|f| f.path == path), new_files.get(&path)) {
                (Some(file), _) => file.newline,
                (None, Some(text)) => LineIndex::new(text).newline(),
                (None, None) => {
                    crate::sync::new_file_newline(built, &container_id, |path| sources.get(path).map(str::to_owned))
                }
            },
        };
        let stub = |id: &str, level: u8| -> String {
            let signature = model.get(id).and_then(Item::signature_block);
            gloss_sidecar::render_entry(&NewEntry { symbol: id, level, signature: signature.as_deref(), body: "" }, newline)
        };
        // Each run goes before the next member's entry, or (`None`) after the container's last.
        type Run = (Option<String>, Vec<(Option<String>, String)>);
        let mut runs: Vec<Run> = Vec::new();
        for plan in &fresh {
            let at = members.iter().position(|m| *m == plan.id).unwrap_or(members.len());
            let next = members.iter().skip(at + 1).find(|m| entries.contains(m)).cloned();
            let block = (plan.group.clone(), plan.render(3, plan.group.as_deref(), newline));
            match runs.last_mut() {
                Some((before, blocks)) if *before == next => blocks.push(block),
                _ => runs.push((next, vec![block])),
            }
            entry_count += 1;
        }
        let title = match &title_plan {
            Some(plan) => {
                entry_count += 1;
                Some(plan.render(1, None, newline))
            }
            None if target.is_none() => Some(stub(&container_id, 1)),
            None => None,
        };

        match target {
            Some(file_index) => {
                if let Some(title) = &title {
                    // A new title goes above the first heading of the first member file.
                    let first = holding.iter().map(|&(file, _)| file).min().unwrap_or(file_index);
                    let first_file = &built.files[first];
                    let text = sources.text(&first_file.path);
                    let at = first_file
                        .entries
                        .iter()
                        .map(|e| e.range.start)
                        .chain(first_file.headings.iter().map(|h| h.range.start))
                        .min()
                        .unwrap_or(text.len());
                    edits.push((first, gloss_sidecar::insert_block(&text, at, title, newline)));
                }
                for (next, blocks) in runs {
                    let located = next.as_deref().and_then(|id| entries.locate(built, id));
                    let (index, at, block) = match located {
                        Some((index, entry)) => {
                            let text = sources.text(&built.files[index].path);
                            let (at, block) = before_entry(&built.files[index], &text, entry, blocks, newline);
                            (index, at, block)
                        }
                        None => {
                            let file = &built.files[file_index];
                            let text = sources.text(&file.path);
                            let (end, group) = file
                                .entries
                                .iter()
                                .filter(|e| {
                                    model.resolve_link(&e.symbol).is_some_and(|id| *id == container_id || members.contains(id))
                                })
                                .map(|e| (e.range.end, e.group.clone()))
                                .max_by_key(|(end, _)| *end)
                                .unwrap_or((text.len(), None));
                            (file_index, end, member_blocks(group, blocks, newline))
                        }
                    };
                    let text = sources.text(&built.files[index].path);
                    edits.push((index, gloss_sidecar::insert_block(&text, at, &block, newline)));
                }
            }
            None => {
                let mut block = title.unwrap_or_default();
                let blocks: Vec<(Option<String>, String)> = runs.into_iter().flat_map(|(_, blocks)| blocks).collect();
                if !blocks.is_empty() {
                    block.push_str(newline);
                    block.push_str(&member_blocks(None, blocks, newline));
                }
                if let Some(index) = built.files.iter().position(|f| f.path == path) {
                    // The file holds other containers: the new title starts a page at its end.
                    let text = sources.text(&path);
                    edits.push((index, gloss_sidecar::insert_block(&text, text.len(), &block, newline)));
                } else if project.root.join(&path).exists() {
                    report.skip_all(&package, &container_id, &format!("{path} exists but is not read as a docs file"));
                    continue;
                } else {
                    match new_files.get_mut(&path) {
                        Some(text) => {
                            let edit = gloss_sidecar::insert_block(text, text.len(), &block, newline);
                            let joined = gloss_edit::apply(text, &[edit]).unwrap_or_else(|_| format!("{text}{newline}{block}"));
                            *text = joined;
                        }
                        None => {
                            new_files.insert(path, block);
                        }
                    }
                }
            }
        }
        for (file_index, edit) in edits.into_iter().chain(fills) {
            file_edits.entry(file_index).or_default().push(edit);
        }
        report.entries += entry_count;
        kept.extend(done);
        kept.extend(title_plan);
        kept.extend(fresh);
    }
    for (file_index, edits) in file_edits {
        let path = &built.files[file_index].path;
        for edit in edits {
            changes.edit(path, edit);
        }
    }
    for (path, text) in new_files {
        changes.create(&path, text);
    }
    kept
}

/// Where `blocks` (group, rendered entry) go to come right before `entry`, and their text with
/// the group headings that keep each block, and `entry`, under its own group.
fn before_entry(
    file: &DocFile,
    text: &str,
    entry: &Entry,
    blocks: Vec<(Option<String>, String)>,
    newline: &str,
) -> (usize, String) {
    let group_of = |group: Option<&str>| group.filter(|g| *g != UNSORTED).map(str::to_owned);
    let own = group_of(entry.group.as_deref());
    if blocks.iter().all(|(group, _)| *group == own) {
        return (entry.range.start, member_blocks(own, blocks, newline));
    }
    // The group in effect just before `at`: that of the heading or entry above it.
    let context_at = |at: usize| {
        let entry = file.entries.iter().filter(|e| e.range.start < at).map(|e| (e.range.start, group_of(e.group.as_deref())));
        let headings = file.headings.iter().filter(|h| h.level == 2 && h.range.start < at);
        let heading = headings.map(|h| (h.range.start, group_of(Some(&h.text))));
        entry.chain(heading).max_by_key(|(start, _)| *start).and_then(|(_, group)| group)
    };
    // The first entry under its group heading: the blocks go before the heading.
    let heading = file.headings.iter().filter(|h| h.range.start < entry.range.start).max_by_key(|h| h.range.start);
    let first_under = heading.filter(|h| {
        h.level == 2 && !file.entries.iter().any(|e| e.range.start > h.range.start && e.range.start < entry.range.start)
    });
    if let Some(heading) = first_under
        && text[heading.range.end..entry.range.start].trim().is_empty()
    {
        return (heading.range.start, member_blocks(context_at(heading.range.start), blocks, newline));
    }
    // Else right before the entry, and its group heading again after them.
    let last = blocks.last().and_then(|(group, _)| group.clone());
    let mut block = member_blocks(own.clone(), blocks, newline);
    if last != own {
        block.push_str(newline);
        block.push_str(&gloss_sidecar::render_group(own.as_deref().unwrap_or(UNSORTED), newline));
    }
    (entry.range.start, block)
}

/// `members` (in code order, none with an entry) as `gloss_model` orders them once `entered`
/// get entries: those in entry order, each other member right after the member before it.
fn order_with_entries(members: &[String], entered: &[&str]) -> Vec<String> {
    let mut after: HashMap<Option<&str>, Vec<&str>> = HashMap::new();
    let mut anchor = None;
    for member in members {
        if entered.contains(&member.as_str()) {
            anchor = Some(member.as_str());
        } else {
            after.entry(anchor).or_default().push(member);
        }
    }
    let mut out: Vec<&str> = after.remove(&None).unwrap_or_default();
    for &id in entered {
        out.push(id);
        out.extend(after.remove(&Some(id)).unwrap_or_default());
    }
    out.into_iter().map(str::to_owned).collect()
}

/// Whether two member orders make the same page, which groups members by their first `@tag`.
fn same_groups(model: &PackageModel, a: &[String], b: &[String]) -> bool {
    fn groups<'a>(model: &'a PackageModel, order: &'a [String]) -> Vec<(Option<&'a str>, Vec<&'a str>)> {
        let mut out: Vec<(Option<&str>, Vec<&str>)> = Vec::new();
        for id in order {
            let group = model.get(id).and_then(|item| item.attrs.tags.first()).map(String::as_str);
            match out.iter_mut().find(|(name, _)| *name == group) {
                Some((_, list)) => list.push(id),
                None => out.push((group, vec![id])),
            }
        }
        out
    }
    a.len() == b.len() && groups(model, a) == groups(model, b)
}

/// Rendered member entries with a group heading wherever the group changes from `context`
/// (the group of the text before them); ungrouped entries go under `## Unsorted`.
fn member_blocks(context: Option<String>, entries: Vec<(Option<String>, String)>, newline: &str) -> String {
    let mut context = context.filter(|group| group != UNSORTED);
    let mut parts = Vec::new();
    for (group, text) in entries {
        if group != context {
            parts.push(gloss_sidecar::render_group(group.as_deref().unwrap_or(UNSORTED), newline));
            context = group;
        }
        parts.push(text);
    }
    parts.join(newline)
}

/// Turns the planned source replacements into edits. A blank line keeps a new `---` group from
/// merging into an adjacent `---` comment; a comment removed between blanks takes one along.
fn source_edits(replaces: &[Replace], sources: &mut Sources, changes: &mut Changes) {
    let mut by_file: BTreeMap<&str, Vec<&Replace>> = BTreeMap::new();
    for replace in replaces {
        by_file.entry(replace.file.as_str()).or_default().push(replace);
    }
    let dashes = |line: &str| line.trim_start().starts_with("---");
    for (file, mut list) in by_file {
        list.sort_by_key(|r| r.first);
        let text = sources.text(file);
        let index = LineIndex::new(&text);
        let newline = index.newline();
        let original = |n: u32| index.line_text(&text, n).map(str::to_owned);
        let mut outputs: Vec<Vec<String>> = list.iter().map(|r| r.lines.clone()).collect();
        let mut extra = vec![0; list.len()];
        let blank = |line: &str| line.trim().is_empty();
        for i in 0..list.len() {
            // The line above, as it will read: the end of an adjacent replacement, or the text.
            let mut above = None;
            let mut j = i;
            let mut line = list[i].first.saturating_sub(1);
            while line > 0 {
                if j > 0 && list[j - 1].last == line {
                    j -= 1;
                    if let Some(last) = outputs[j].last() {
                        above = Some(last.clone());
                        break;
                    }
                    line = list[j].first.saturating_sub(1);
                    continue;
                }
                above = original(line);
                break;
            }
            let next_adjacent = list.get(i + 1).is_some_and(|next| next.first == list[i].last + 1);
            let below = if next_adjacent { None } else { original(list[i].last + 1) };
            let above_dashes = above.as_deref().is_some_and(dashes);
            let below_dashes = below.as_deref().is_some_and(dashes);
            if outputs[i].is_empty() {
                if above_dashes && below_dashes {
                    outputs[i].push(String::new());
                } else if above.as_deref().is_none_or(blank) && below.as_deref().is_some_and(blank) {
                    extra[i] = 1;
                }
            } else {
                if above_dashes {
                    outputs[i].insert(0, String::new());
                }
                if below_dashes {
                    outputs[i].push(String::new());
                }
            }
        }
        for ((replace, output), extra) in list.iter().zip(outputs).zip(extra) {
            let Some(range) = index.lines(replace.first, replace.last + extra) else { continue };
            let mut new = String::new();
            for line in output {
                new.push_str(&line);
                new.push_str(newline);
            }
            if range.end == text.len() && !text.ends_with('\n') && !new.is_empty() {
                new.truncate(new.len() - newline.len());
            }
            changes.edit(file, TextEdit::replace(range, new));
        }
    }
}

pub fn run_inline(args: InlineArgs) -> anyhow::Result<u8> {
    args.select.require("inline")?;
    let project = Project::open(&args.select.target())?;
    let before = project.build_models_with(&gloss_resolve::Overlay::new());
    let selected = select(&project, &before, &args.select, Direction::Inline)?;
    check_docs_folders(&project, &before, &selected)?;
    let wanted_files: Vec<String> = args.select.file.iter().map(|f| relative_path(&project.root, f)).collect();

    let planned = match plan_inline_run(&project, &before, &selected, &wanted_files, args.select.all)? {
        Ok(planned) => planned,
        Err(problems) => return Ok(abort("inline", &problems)),
    };
    let (files, report, ungrouped) = (planned.files, planned.report, planned.ungrouped);
    let code = changes::finish_resolved(&project.root, &files, &args.write, &report.what("inline"))?;
    if !ungrouped.is_empty() {
        eprintln!(
            "the model lists the members of {} in code order again, which their pages group as before: {}",
            changes::plural(ungrouped.len(), "container"),
            ungrouped.join(", ")
        );
    }
    if !report.held.is_empty() {
        let containers: Vec<String> = report.held_containers.iter().map(|c| format!("`{c}`")).collect();
        eprintln!(
            "kept {} where removing the entries would reorder the members of {}",
            changes::plural(report.held.len(), "stub"),
            containers.join(", ")
        );
    }
    report.print_unattached();
    report.print_skipped();
    Ok(code)
}

/// What `inline` would write, planned and verified but not written.
struct InlineRun {
    files: Vec<gloss_edit::FileChange>,
    report: Report,
    /// Containers whose members the model lists in code order again.
    ungrouped: Vec<String>,
}

/// Plans `inline` for `selected` and verifies the models of the result. `Err` lists the
/// changes to the docs that verification found, which are a bug.
fn plan_inline_run(
    project: &Project,
    before: &[Built],
    selected: &[BTreeSet<String>],
    wanted_files: &[String],
    all: bool,
) -> anyhow::Result<Result<InlineRun, Vec<String>>> {
    // Where removing entries reorders a container's members, the second attempt keeps stubs.
    let mut hold: Vec<BTreeSet<String>> = vec![BTreeSet::new(); before.len()];
    for attempt in 0..2 {
        let mut sources = Sources::new(&project.root);
        let mut report = Report::new(before);
        let mut changes = Changes::new(&project.root);
        for ((built, ids), hold) in before.iter().zip(selected).zip(&hold) {
            let scope = Scope { ids, files: wanted_files, all, hold };
            inline_package(built, &scope, &mut sources, &mut changes, &mut report);
        }
        let files = changes.resolve()?;
        let after = verify::build_after(project, &files);
        let mut problems = Vec::new();
        let mut reordered = false;
        let mut ungrouped = Vec::new();
        for ((old, new), hold) in before.iter().zip(&after).zip(hold.iter_mut()) {
            for change in verify::item_changes(&old.model, &new.model) {
                let members =
                    matches!(&change.kind, ChangeKind::Changed(fields) if fields.iter().all(|f| f == "members"));
                let order = |model: &PackageModel| model.get(&change.id).map(|item| item.members.clone()).unwrap_or_default();
                // Members back in code order from group by group: the page stays the same.
                if members && same_groups(&new.model, &order(&old.model), &order(&new.model)) {
                    ungrouped.push(format!("{}`{}`", report.prefix(&old.model.name), change.id));
                    continue;
                }
                if attempt == 0 && members && old.model.get(&change.id).is_some_and(Item::is_container) {
                    hold.insert(change.id.clone());
                    reordered = true;
                } else {
                    problems.push(format!("{}{change}", report.prefix(&old.model.name)));
                }
            }
        }
        if !problems.is_empty() {
            return Ok(Err(problems));
        }
        if reordered {
            continue;
        }
        return Ok(Ok(InlineRun { files, report, ungrouped }));
    }
    unreachable!("the second attempt holds every reordered container")
}

/// The source files as `gloss inline --all` would write them, in memory (`pack --docs full`).
pub(crate) struct Inlined {
    /// New text by path relative to the project root: every source file `inline` changes.
    pub sources: BTreeMap<String, String>,
    /// Entries written into source comments.
    pub entries: usize,
    /// Why each left-out entry was left out, including those of items declared only in docs.
    pub skipped: Vec<String>,
}

/// [`Inlined`] for every entry; fails if packages share a docs folder or the docs would change.
pub(crate) fn inline_everything(project: &Project, before: &[Built]) -> anyhow::Result<Inlined> {
    let selection =
        Selection { symbols: Vec::new(), file: Vec::new(), all: true, project: None, packages: Vec::new(), config: None };
    let selected = select(project, before, &selection, Direction::Inline)?;
    check_docs_folders(project, before, &selected)?;
    let planned = match plan_inline_run(project, before, &selected, &[], true)? {
        Ok(planned) => planned,
        Err(problems) => {
            bail!("writing the docs folder into the comments would change the docs, which is a bug in gloss:\n  {}", problems.join("\n  "))
        }
    };
    let docs_files: HashSet<&str> = before.iter().flat_map(|b| b.files.iter().map(|f| f.path.as_str())).collect();
    let sources = planned
        .files
        .into_iter()
        .filter(|file| !file.removed && !docs_files.contains(file.path.as_str()))
        .map(|file| (file.path, file.after))
        .collect();
    let report = planned.report;
    let mut skipped = report.skipped.clone();
    for (package, id, _) in &report.unattached {
        skipped.push(format!("{}{id}: declared only in the docs folder, with no code for a comment to go on", report.prefix(package)));
    }
    Ok(Inlined { sources, entries: report.entries, skipped })
}

/// What `inline` takes from one package.
struct Scope<'a> {
    ids: &'a BTreeSet<String>,
    /// Docs-folder files taken whole.
    files: &'a [String],
    all: bool,
    /// Containers whose entries become stubs instead of going, to hold their member order.
    hold: &'a BTreeSet<String>,
}

fn inline_package(built: &Built, scope: &Scope, sources: &mut Sources, changes: &mut Changes, report: &mut Report) {
    let model = &built.model;
    let package = model.name.clone();
    let index = EntryIndex::new(built);
    let mut anchors: HashSet<(String, u32)> = HashSet::new();
    for (file_index, file) in built.files.iter().enumerate() {
        let whole_file = scope.all || scope.files.contains(&file.path);
        let mut removed: Vec<&Entry> = Vec::new();
        let mut stubbed: Vec<(&Entry, String)> = Vec::new();
        for (entry_index, entry) in file.entries.iter().enumerate() {
            let id = model.resolve_link(&entry.symbol);
            if !(whole_file || id.is_some_and(|id| scope.ids.contains(id))) {
                continue;
            }
            let Some(id) = id else {
                report.skip(&package, &entry.symbol, &format!("{}:{} names nothing in the code", file.path, entry.line));
                continue;
            };
            if index.position(id) != Some((file_index, entry_index)) {
                report.skip(&package, id, &format!("{}:{} is a second entry for it", file.path, entry.line));
                continue;
            }
            let Some(item) = model.get(id) else { continue };
            let held = item.parent.as_ref().is_some_and(|parent| scope.hold.contains(parent));
            if entry.is_stub() {
                if held {
                    report.held.push(id.clone());
                    report.held_containers.extend(item.parent.clone());
                } else {
                    removed.push(entry);
                    report.stubs += 1;
                }
                continue;
            }
            match plan_inline(item, file, entry, sources, &mut anchors) {
                Ok(edits) => {
                    for (path, edit) in edits {
                        changes.edit(&path, edit);
                    }
                    if held {
                        stubbed.push((entry, stub_text(file, entry)));
                        report.held.push(id.clone());
                        report.held_containers.extend(item.parent.clone());
                    } else {
                        removed.push(entry);
                    }
                    report.entries += 1;
                }
                Err(Skip::Unattached) => report.unattached.push((package.clone(), id.clone(), item.parent.clone())),
                Err(Skip::Because(reason)) => report.skip(&package, id, &reason),
            }
        }
        // A page title that is only a stub stays while the page keeps other entries.
        let kept = file.entries.len() - removed.len();
        let titles = removed.iter().filter(|e| e.level == 1 && e.is_stub()).count();
        if kept > 0 && titles > 0 {
            removed.retain(|e| !(e.level == 1 && e.is_stub()));
            report.stubs -= titles;
        }
        if removed.is_empty() && stubbed.is_empty() {
            continue;
        }
        let text = sources.text(&file.path);
        match without_entries(file, &text, &removed, &stubbed) {
            Some(new) => changes.edit(&file.path, TextEdit::replace(0..text.len(), new)),
            None => changes.remove(&file.path),
        }
    }
}

/// The stub that holds `entry`'s place: its heading and signature block.
fn stub_text(file: &DocFile, entry: &Entry) -> String {
    let signature = entry.signature.as_ref().map(|s| s.text.replace('\r', ""));
    let signature = signature.as_deref().map(|s| s.trim_end_matches('\n'));
    let text = gloss_sidecar::render_entry(
        &NewEntry { symbol: &entry.symbol, level: entry.level, signature, body: "" },
        file.newline,
    );
    // The range of an entry ends with its last line's line break, as the stub does.
    text
}

enum Skip {
    /// The item has no code location: the entry stays where it is.
    Unattached,
    Because(String),
}

/// The source edits that put `entry` back in a block above its item's declaration.
fn plan_inline(
    item: &Item,
    file: &DocFile,
    entry: &Entry,
    sources: &mut Sources,
    anchors: &mut HashSet<(String, u32)>,
) -> Result<Vec<(String, TextEdit)>, Skip> {
    let from_entry = item
        .doc
        .as_ref()
        .is_some_and(|doc| doc.form == DocForm::Entry && doc.file == file.path && doc.line == entry.line);
    if !from_entry {
        let at = item.doc.as_ref().map(|d| format!(" at {}:{}", d.file, d.line)).unwrap_or_default();
        return Err(Skip::Because(format!("its doc comment{at} is used instead of the entry; keep one of the two")));
    }
    let Some(code) = item.code.as_ref().filter(|_| item.declared == Declared::Code) else {
        return Err(Skip::Unattached);
    };
    // In source, nothing would say any more that the text needs rereading.
    if entry.review.is_some() {
        return Err(Skip::Because("its signature changed since the text was reviewed; reread it and delete the `<!-- gloss: ... -->` marker first".into()));
    }
    if let (Some(block), Some(current)) = (&entry.signature, item.signature_block())
        && gloss_model::normalize_signature(&block.text) != gloss_model::normalize_signature(&current)
    {
        return Err(Skip::Because("its signature block is out of date; run `gloss sync`, then reread the text".into()));
    }
    if sources.get(&code.file).is_none() {
        return Err(Skip::Because(format!("{} could not be read", code.file)));
    }
    let note = item.note.as_ref().filter(|n| n.file == code.file && n.line == n.end_line && n.end_line + 1 == code.line);
    let mut edits: Vec<(String, TextEdit)> = Vec::new();

    // The block goes above the summary group (taking its placement tags), else the declaration.
    let mut header: Vec<TagKind> = Vec::new();
    let summary = item.summary_comment.as_ref().filter(|s| s.form != DocForm::Entry);
    let (anchor_file, anchor) = match summary {
        Some(summary) => {
            let summary_text = sources.text(&summary.file);
            let summary_index = LineIndex::new(&summary_text);
            if summary.form != DocForm::TripleDash || !holds_only_comment(&summary_text, &summary_index, summary) {
                return Err(Skip::Because("its summary comment is not a `---` comment on lines of its own".into()));
            }
            let placement: Vec<&Tag> = summary.block.tags.iter().filter(|t| is_placement(&t.kind, item)).collect();
            if placement.len() != summary.block.tags.len() {
                return Err(Skip::Because("its summary comment has tags other than placement tags".into()));
            }
            // A tag the entry also has (`@prop Name T` where the code has no type) is not doubled.
            let in_entry = |kind: &TagKind| entry.block.tags.iter().any(|t| t.kind == *kind);
            header.extend(placement.iter().map(|t| t.kind.clone()).filter(|kind| !in_entry(kind)));
            let at_code = summary.file == code.file
                && (summary.end_line + 1 == code.line || note.is_some_and(|n| summary.end_line + 1 == n.line));
            let prose = summary.block.description.split_whitespace().collect::<Vec<_>>().join(" ");
            let whole_group = summary_index.lines(summary.line, summary.end_line);
            if prose.is_empty() || prose == entry.block.summary().trim() {
                // The group says nothing the block doesn't, so the block takes its place.
                edits.extend(whole_group.map(|range| (summary.file.clone(), TextEdit::delete(range))));
            } else if at_code {
                // The `---` line keeps only the summary; the block above it places the item.
                for tag in &placement {
                    let line = u32::try_from(tag.line).unwrap_or(0);
                    let Some(range) = summary_index.lines(line, line) else { continue };
                    edits.push((summary.file.clone(), TextEdit::delete(range)));
                }
            }
            // A summary away from the code keeps its placement tags; the block has them too.
            (summary.file.clone(), summary.line)
        }
        None => (code.file.clone(), note.map_or(code.line, |n| n.line)),
    };
    if !anchors.insert((anchor_file.clone(), anchor)) {
        return Err(Skip::Because("another entry goes back above the same line".into()));
    }
    if let Some(group) = entry.group.as_deref().filter(|g| *g != UNSORTED) {
        header.push(TagKind::Tag(group.to_owned()));
    }

    let anchor_text = sources.text(&anchor_file);
    let anchor_index = LineIndex::new(&anchor_text);
    let newline = anchor_index.newline();
    let indent = gloss_edit::indent_of(anchor_index.line_text(&anchor_text, anchor).unwrap_or("")).to_owned();
    let inner = format!("{indent}{}", indent_unit(&anchor_text));
    let mut lines: Vec<String> = header.iter().map(render_tag).collect();
    let mut body: Vec<&str> = entry.body.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    while body.first().is_some_and(|l| l.trim().is_empty()) {
        body.remove(0);
    }
    while body.last().is_some_and(|l| l.trim().is_empty()) {
        body.pop();
    }
    // A blank line between the header and prose; tags that come first follow the header's.
    if !lines.is_empty() && body.first().is_some_and(|line| !line.trim_start().starts_with('@')) {
        lines.push(String::new());
    }
    lines.extend(body.iter().map(|l| (*l).to_owned()));
    let level = block_level(&lines);
    let equals = "=".repeat(level);
    let mut inside = String::from(newline);
    for line in &lines {
        if !line.trim().is_empty() {
            inside.push_str(&inner);
            inside.push_str(line);
        }
        inside.push_str(newline);
    }
    inside.push_str(&indent);
    let parsed = gloss_doc::parse(&RawComment { kind: CommentKind::Block { level }, text: &inside, first_line: 1 });
    let mut expected: Vec<TagKind> = header.clone();
    expected.extend(entry.block.tags.iter().map(|t| t.kind.clone()));
    if parsed.description != entry.block.description || !parsed.tags.iter().map(|t| &t.kind).eq(expected.iter()) {
        return Err(Skip::Because("its text would read differently in a doc comment".into()));
    }
    let block = format!("{indent}--[{equals}[{inside}]{equals}]{newline}");
    let Some(at) = anchor_index.line_start(anchor) else {
        return Err(Skip::Because("its declaration could not be found".into()));
    };
    edits.push((anchor_file, TextEdit::insert(at, block)));
    Ok(edits)
}

/// One indent level in `text`: a tab, or its smallest space indent when it indents with spaces.
fn indent_unit(text: &str) -> String {
    let mut spaces = usize::MAX;
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with('\t') {
            return "\t".into();
        }
        let count = line.len() - line.trim_start_matches(' ').len();
        if count > 0 {
            spaces = spaces.min(count);
        }
    }
    if spaces == usize::MAX { "\t".into() } else { " ".repeat(spaces) }
}

/// The lowest long-bracket level whose closing bracket does not occur in `lines`.
fn block_level(lines: &[String]) -> usize {
    (1..)
        .find(|&level| {
            let close = format!("]{}]", "=".repeat(level));
            !lines.iter().any(|line| line.contains(&close))
        })
        .unwrap_or(1)
}

/// `text` without `removed` and the group headings that leaves empty, `stubbed` as stubs.
/// `None` when only blank lines and a stub title are left: the file can go.
fn without_entries(file: &DocFile, text: &str, removed: &[&Entry], stubbed: &[(&Entry, String)]) -> Option<String> {
    let mut edits = gloss_sidecar::remove_entries(text, removed);
    edits.extend(stubbed.iter().map(|(entry, stub)| TextEdit::replace(entry.range.clone(), stub.clone())));
    let mut new = gloss_edit::apply(text, &edits).unwrap_or_else(|_| text.to_owned());
    let groups: HashSet<&str> = removed.iter().filter_map(|e| e.group.as_deref()).collect();
    for _ in 0..256 {
        let parsed = gloss_sidecar::parse(&file.path, &new);
        let empty = parsed.headings.iter().find(|heading| {
            if !groups.contains(heading.text.as_str()) {
                return false;
            }
            let next = parsed
                .headings
                .iter()
                .filter(|h| h.range.start > heading.range.start)
                .map(|h| (h.range.start, h.level))
                .chain(parsed.entries.iter().filter(|e| e.range.start > heading.range.start).map(|e| (e.range.start, e.level)))
                .min_by_key(|(start, _)| *start);
            match next {
                Some((start, level)) => level <= heading.level && new[heading.range.end..start].trim().is_empty(),
                None => new[heading.range.end..].trim().is_empty(),
            }
        });
        let Some(heading) = empty else { break };
        // A heading goes like an entry: with the blank lines before it.
        let entry = Entry { range: heading.range.clone(), ..Entry::default() };
        let edit = gloss_sidecar::remove_entry(&new, &entry);
        match gloss_edit::apply(&new, &[edit]) {
            Ok(next) => new = next,
            Err(_) => break,
        }
    }
    let parsed = gloss_sidecar::parse(&file.path, &new);
    let only_title = parsed.headings.is_empty()
        && parsed.entries.len() <= 1
        && parsed.entries.iter().all(|e| e.level == 1 && e.is_stub())
        && {
            let mut rest = new.clone();
            if let Some(title) = parsed.entries.first() {
                rest.replace_range(title.range.clone(), "");
            }
            rest.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}').is_empty()
        };
    if only_title { None } else { Some(new) }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Eject,
    Inline,
}

/// The selected item IDs of each package, in `before`'s order.
fn select(
    project: &Project,
    before: &[Built],
    selection: &Selection,
    direction: Direction,
) -> anyhow::Result<Vec<BTreeSet<String>>> {
    let mut found: HashSet<&str> = HashSet::new();
    let files: Vec<String> = selection.file.iter().map(|f| relative_path(&project.root, f)).collect();
    let mut out = Vec::new();
    for built in before {
        let model = &built.model;
        let mut ids = BTreeSet::new();
        for symbol in &selection.symbols {
            let Some(id) = model.resolve_link(symbol) else { continue };
            found.insert(symbol);
            ids.insert(id.clone());
            if let Some(item) = model.get(id).filter(|item| item.is_container()) {
                ids.extend(item.members.iter().cloned());
            }
        }
        for item in model.items.values() {
            let in_file = direction == Direction::Eject
                && item.doc.as_ref().is_some_and(|doc| doc.form != DocForm::Entry && files.contains(&doc.file));
            if selection.all || in_file {
                ids.insert(item.id.clone());
            }
        }
        out.push(ids);
    }
    for symbol in &selection.symbols {
        if found.contains(symbol.as_str()) {
            continue;
        }
        let ids = before.iter().flat_map(|b| b.model.items.keys());
        let hint = gloss_check::suggest(symbol, ids).map(|s| format!("; did you mean `{s}`?")).unwrap_or_default();
        let place = match before {
            [one] => format!("`{}`", one.model.name),
            _ => "the selected packages".into(),
        };
        bail!("no symbol `{symbol}` in {place}{hint}");
    }
    for path in &files {
        let known = match direction {
            Direction::Eject => before.iter().any(|b| {
                b.model.items.values().any(|item| {
                    item.doc.as_ref().is_some_and(|d| &d.file == path) || item.code.as_ref().is_some_and(|c| &c.file == path)
                })
            }),
            Direction::Inline => before.iter().any(|b| b.files.iter().any(|f| &f.path == path)),
        };
        if !known {
            match direction {
                Direction::Eject => bail!("{path} holds no docs of the selected packages"),
                Direction::Inline => bail!("{path} is not a file of the docs folder"),
            }
        }
    }
    Ok(out)
}

/// Refuses selected packages that share a docs folder, where an entry would document both.
fn check_docs_folders(project: &Project, before: &[Built], selected: &[BTreeSet<String>]) -> anyhow::Result<()> {
    let dir = |built: &Built| project.layout.package_dir(built.package.short_name());
    for (index, (built, ids)) in before.iter().zip(selected).enumerate() {
        if ids.is_empty() {
            continue;
        }
        let shared = before.iter().enumerate().find(|(other, them)| *other != index && dir(them) == dir(built));
        if let Some((_, them)) = shared {
            bail!(
                "packages `{}` ({}) and `{}` ({}) share the docs folder {}, so an entry for one would document both; \
                 set `entry` under [package] in gloss.toml to pick one",
                built.model.name,
                built.model.entry,
                them.model.name,
                them.model.entry,
                dir(built),
            );
        }
    }
    Ok(())
}

/// `path` relative to the project root with `/` separators. A relative path is taken from the
/// current directory when it lands in the project, else from the project root.
fn relative_path(root: &Path, path: &str) -> String {
    let given = Path::new(path);
    let from_cwd = if given.is_absolute() { Some(given.to_path_buf()) } else { std::path::absolute(given).ok() };
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let relative = from_cwd
        .as_deref()
        .and_then(|abs| abs.strip_prefix(&root).ok())
        .filter(|rel| root.join(rel).exists())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| given.to_path_buf());
    let text = relative.to_string_lossy().replace('\\', "/");
    text.trim_start_matches("./").to_owned()
}

/// For each item ID, the first entry that names it: (file index, entry index).
struct EntryIndex {
    first: HashMap<String, (usize, usize)>,
}

impl EntryIndex {
    fn new(built: &Built) -> Self {
        let mut first = HashMap::new();
        for (file_index, file) in built.files.iter().enumerate() {
            for (entry_index, entry) in file.entries.iter().enumerate() {
                if let Some(id) = built.model.resolve_link(&entry.symbol) {
                    first.entry(id.clone()).or_insert((file_index, entry_index));
                }
            }
        }
        EntryIndex { first }
    }

    fn contains(&self, id: &str) -> bool {
        self.first.contains_key(id)
    }

    fn position(&self, id: &str) -> Option<(usize, usize)> {
        self.first.get(id).copied()
    }

    fn locate<'b>(&self, built: &'b Built, id: &str) -> Option<(usize, &'b Entry)> {
        let (file, entry) = self.position(id)?;
        Some((file, built.files.get(file)?.entries.get(entry)?))
    }

    fn get<'b>(&self, built: &'b Built, id: &str) -> Option<(&'b DocFile, &'b Entry)> {
        let (file, entry) = self.locate(built, id)?;
        Some((&built.files[file], entry))
    }
}

/// What a `redundant-tag` finding says restates the code: the tag's whole line, or its type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Restated {
    Line,
    Type,
}

/// The `redundant-tag` findings of a package, by file and line.
struct Redundant {
    at: HashMap<(String, u32), Restated>,
}

impl Redundant {
    fn new(model: &PackageModel) -> Self {
        let mut at = HashMap::new();
        for finding in gloss_check::rules::run(model) {
            if finding.rule != gloss_check::Rule::RedundantTag {
                continue;
            }
            // Messages: "`@param x` restates the code" or "the type of `@param x` ...".
            let restated = if finding.message.starts_with("the type of") { Restated::Type } else { Restated::Line };
            at.insert((finding.file, finding.line), restated);
        }
        Redundant { at }
    }

    fn get(&self, file: &str, line: usize) -> Option<Restated> {
        let line = u32::try_from(line).ok()?;
        self.at.get(&(file.to_owned(), line)).copied()
    }
}

/// Files read once, by path relative to the project root.
struct Sources {
    root: PathBuf,
    texts: HashMap<String, Option<String>>,
}

impl Sources {
    fn new(root: &Path) -> Self {
        Sources { root: root.to_path_buf(), texts: HashMap::new() }
    }

    fn get(&mut self, path: &str) -> Option<&str> {
        let root = &self.root;
        self.texts.entry(path.to_owned()).or_insert_with(|| std::fs::read_to_string(root.join(path)).ok()).as_deref()
    }

    /// A file's text; empty when it cannot be read.
    fn text(&mut self, path: &str) -> String {
        self.get(path).unwrap_or_default().to_owned()
    }
}

/// What a run did, for its summary.
struct Report {
    several: bool,
    entries: usize,
    stubs: usize,
    skipped: Vec<String>,
    /// `(package, id, parent)` of entries `inline` leaves for items declared in docs only.
    unattached: Vec<(String, String, Option<String>)>,
    /// `(package, id)` of items whose summary is now their hover line.
    promoted: BTreeSet<(String, String)>,
    /// `(package, id)` of items whose summary is now the first sentence of their first paragraph.
    shortened: BTreeSet<(String, String)>,
    /// `(package, id)` of containers whose members `eject` wrote group by group.
    regrouped: BTreeSet<(String, String)>,
    /// Entries `inline` replaced with stubs, and their containers.
    held: Vec<String>,
    held_containers: BTreeSet<String>,
}

impl Report {
    fn new(before: &[Built]) -> Self {
        Report {
            several: before.len() > 1,
            entries: 0,
            stubs: 0,
            skipped: Vec::new(),
            unattached: Vec::new(),
            promoted: BTreeSet::new(),
            shortened: BTreeSet::new(),
            regrouped: BTreeSet::new(),
            held: Vec::new(),
            held_containers: BTreeSet::new(),
        }
    }

    fn prefix(&self, package: &str) -> String {
        if self.several { format!("{package}: ") } else { String::new() }
    }

    fn skip(&mut self, package: &str, id: &str, reason: &str) {
        let line = format!("{}{id}: {reason}", self.prefix(package));
        self.skipped.push(line);
    }

    fn skip_all(&mut self, package: &str, container: &str, reason: &str) {
        let line = format!("{}{container} and its members: {reason}", self.prefix(package));
        self.skipped.push(line);
    }

    /// The summary's verb phrase: "eject 52 items (3 stubs hold the member order)".
    fn what(&self, verb: &str) -> String {
        let items = changes::plural(self.entries, "item");
        match (verb, self.stubs) {
            (_, 0) => format!("{verb} {items}"),
            ("eject", 1) => format!("{verb} {items} (1 stub holds the member order)"),
            ("eject", stubs) => format!("{verb} {items} ({} stubs hold the member order)", changes::thousands(stubs)),
            (_, stubs) => format!("{verb} {items} (and {} removed)", changes::plural(stubs, "stub")),
        }
    }

    fn print_skipped(&self) {
        for line in &self.skipped {
            eprintln!("skipped {line}");
        }
    }

    /// Lists the entries kept for items declared only in docs, a container's members as a count.
    fn print_unattached(&self) {
        if self.unattached.is_empty() {
            return;
        }
        let kept: HashSet<(&str, &str)> = self.unattached.iter().map(|(p, id, _)| (p.as_str(), id.as_str())).collect();
        let mut lines = Vec::new();
        for (package, id, parent) in &self.unattached {
            if parent.as_deref().is_some_and(|parent| kept.contains(&(package.as_str(), parent))) {
                continue;
            }
            let members = self
                .unattached
                .iter()
                .filter(|(p, _, parent)| p == package && parent.as_deref() == Some(id.as_str()))
                .count();
            let line = match members {
                0 => format!("`{id}`"),
                1 => format!("`{id}` and its member"),
                n => format!("`{id}` and its {n} members"),
            };
            lines.push(format!("{}{line}", self.prefix(package)));
        }
        let entries = match self.unattached.len() {
            1 => "1 entry".to_owned(),
            n => format!("{} entries", changes::thousands(n)),
        };
        eprintln!("kept {entries} in the docs folder: their items are declared there, with no code for a comment to go on:");
        for line in lines {
            eprintln!("  {line}");
        }
    }
}

/// Prints the changes verify found and returns the exit code for a bug.
fn abort(verb: &str, problems: &[String]) -> u8 {
    eprintln!("error: `gloss {verb}` would change the docs, which is a bug in gloss; nothing was written");
    for problem in problems {
        eprintln!("  {problem}");
    }
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendered_tags_read_back() {
        let kinds = [
            TagKind::Within("Server".into()),
            TagKind::Function("Ping".into()),
            TagKind::Prop { name: "Ready".into(), ty: Some("Signal<Player>".into()) },
            TagKind::Type { name: "Map<K, V>".into(), ty: Some("{ [K]: V }".into()) },
            TagKind::Field { name: "Name".into(), ty: Some("string".into()), desc: Some("Its name.".into()) },
            TagKind::Param { name: "timeout?".into(), ty: None, desc: Some("Seconds; -- not a separator".into()) },
            TagKind::Param { name: "player".into(), ty: Some("Player".into()), desc: None },
            TagKind::Return { ty: Some("(boolean, string?)".into()), desc: Some("Done.".into()) },
            TagKind::Error { ty: "\"NotFound\"".into(), desc: None },
            TagKind::Deprecated { version: Some("2.0".into()), desc: Some("Use `Other`.".into()) },
            TagKind::Tag("Lifecycle".into()),
            TagKind::Yields,
            TagKind::Server,
            TagKind::Index("__index".into()),
        ];
        for kind in kinds {
            let line = render_tag(&kind);
            let block = gloss_doc::parse_entry(&line, 1);
            assert_eq!(block.tags.len(), 1, "{line}");
            assert_eq!(block.tags[0].kind, kind, "{line}");
        }
    }

    #[test]
    fn summary_groups_read_back() {
        let within = [TagKind::Within("Server".into())];
        let lines = |summary: &[&str]| {
            summary.iter().map(|line| line.to_string()).chain(["@within Server".to_owned()]).collect::<Vec<_>>()
        };
        let prose = |summary: &[&str]| summary.iter().map(|line| line.to_string()).collect::<Vec<_>>();
        let one = ["Waits for the data."];
        assert!(summary_group_reads(&lines(&one), &prose(&one), &within));
        let wrapped = ["Waits for the data", "of every player."];
        assert!(summary_group_reads(&lines(&wrapped), &prose(&wrapped), &within));
        let tag = ["@yields forever"];
        assert!(!summary_group_reads(&lines(&tag), &prose(&tag), &within));
        let list = ["Waits for:", "- the data"];
        assert!(!summary_group_reads(&lines(&list), &prose(&list), &within));
        assert!(summary_group_reads(&[], &[], &[]));
    }

    #[test]
    fn summary_groups() {
        let block = |text: &str| gloss_doc::parse(&RawComment { kind: CommentKind::TripleDash, text, first_line: 1 });
        assert!(is_summary_group(&block(" Waits.\n @within Server")));
        assert!(is_summary_group(&block(" Waits for the data\n of every player.")));
        assert!(is_summary_group(&block(" One.\n Two.\n Three.")));
        assert!(!is_summary_group(&block(" One.\n Two.\n Three.\n Four.")));
        assert!(!is_summary_group(&block(" One.\n\n Two.")));
        assert!(!is_summary_group(&block(" Waits.\n @yields")));
    }

    #[test]
    fn long_summaries_wrap() {
        let short = "Waits for the data.";
        assert_eq!(summary_lines(short, short, "\t", true), (vec![short.to_owned()], false));
        let fits = "a ".repeat(45).trim_end().to_owned();
        assert_eq!(summary_lines(&fits, "a", "", true), (vec![fits.clone()], false));
        assert_eq!(summary_lines(&fits, "a", "\t\t", true).0.len(), 2, "too wide once indented");
        // A paragraph that fits on three lines is wrapped whole.
        let sentence = format!("Opens the store with {}.", "many words ".repeat(12).trim_end());
        let paragraph = format!("{sentence} Then it does more.");
        let (lines, cut) = summary_lines(&paragraph, &sentence, "", true);
        assert!(!cut);
        assert_eq!(lines.join(" "), paragraph);
        assert!(lines.len() == 2 && lines.iter().all(|line| line.len() + 4 <= SUMMARY_WIDTH), "{lines:?}");
        // Longer: its first sentence where hover shows it, else nothing.
        let long = format!("{sentence} {}", "Then it does more. ".repeat(12).trim_end());
        let (lines, cut) = summary_lines(&long, &sentence, "", true);
        assert!(cut);
        assert_eq!(lines.join(" "), sentence);
        assert_eq!(summary_lines(&long, &sentence, "", false), (Vec::new(), false));
        // A sentence that is the whole paragraph is widened to fit, not cut.
        let (lines, cut) = summary_lines(&long, &long, "", true);
        assert!(!cut && lines.len() <= SUMMARY_LINES && lines.join(" ") == long);
    }

    #[test]
    fn wrapping_keeps_spans_and_paragraphs_whole() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("a `b c d` e", 3), ["a `b c d`", "e"]);
        assert_eq!(wrap("see [the long link](x) now", 5), ["see [the long link](x)", "now"]);
        // No line may start with a tag, a list marker or a number.
        assert_eq!(wrap("one @yields -x 3.", 3), ["one @yields -x 3."]);
        assert_eq!(wrap("one", 1), ["one"]);
        assert!(wrap("", 10).is_empty());
    }

    #[test]
    fn block_levels_and_indents() {
        assert_eq!(block_level(&["text".into()]), 1);
        assert_eq!(block_level(&["a ]=] b".into()]), 2);
        assert_eq!(block_level(&["]=]".into(), "]==]".into()]), 3);
        assert_eq!(indent_unit("local x\n\tlocal y\n"), "\t");
        assert_eq!(indent_unit("local x\n    local y\n  local z\n"), "  ");
        assert_eq!(indent_unit("local x\n"), "\t");
    }

    #[test]
    fn groups_for_headings() {
        assert!(group_safe("Lifecycle"));
        assert!(group_safe("Escape hatch"));
        assert!(!group_safe(UNSORTED));
        assert!(!group_safe("`code`"));
        assert!(!group_safe("snake_case"));
        assert!(!group_safe(" "));
    }

    #[test]
    fn member_blocks_open_a_group_where_it_changes() {
        let entries = vec![
            (None, "A\n".to_owned()),
            (Some("Lifecycle".to_owned()), "B\n".to_owned()),
            (Some("Lifecycle".to_owned()), "C\n".to_owned()),
            (None, "D\n".to_owned()),
        ];
        assert_eq!(
            member_blocks(Some("Persistence".into()), entries.clone(), "\n"),
            "## Unsorted\n\nA\n\n## Lifecycle\n\nB\n\nC\n\n## Unsorted\n\nD\n"
        );
        assert_eq!(member_blocks(None, entries[..1].to_vec(), "\n"), "A\n");
        assert_eq!(member_blocks(Some(UNSORTED.into()), entries[..1].to_vec(), "\n"), "A\n");
    }

    #[test]
    fn removing_entries_drops_empty_groups_and_files() {
        let text = "# `M`\n\n### `M.A`\n\nDoes A.\n\n## Lifecycle\n\n### `M.B`\n\nDoes B.\n";
        let file = gloss_sidecar::parse("docs/api/M.md", text);
        let [a, b] = [&file.entries[1], &file.entries[2]];
        assert_eq!(b.group.as_deref(), Some("Lifecycle"));
        assert_eq!(without_entries(&file, text, &[b], &[]).as_deref(), Some("# `M`\n\n### `M.A`\n\nDoes A.\n"));
        assert_eq!(without_entries(&file, text, &[a, b], &[]), None, "only the stub title is left");
        let stub = "### `M.A`\n".to_owned();
        assert_eq!(
            without_entries(&file, text, &[b], &[(a, stub)]).as_deref(),
            Some("# `M`\n\n### `M.A`\n")
        );
    }
}
