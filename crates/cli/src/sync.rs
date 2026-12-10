//! `gloss sync`: keeps the docs folder in step with the code. It adds or rewrites each entry's
//! signature block (a rewrite gets a review marker), adds stubs for undocumented symbols in split
//! mode, and lists orphan entries; it never deletes or rewrites prose.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Context as _;
use clap::Args;
use gloss_check::{Rule, rules};
use gloss_edit::{Changes, TextEdit};
use gloss_model::{DocForm, IssueKind, Item, PackageModel, normalize_signature};
use gloss_sidecar::{DocFile, NewEntry, UNSORTED};

use crate::changes::{self, plural};
use crate::project::{Built, DocsMode, Project};
use crate::{Target, WriteArgs};

#[derive(Args)]
pub struct SyncArgs {
    #[command(flatten)]
    pub target: Target,
    #[command(flatten)]
    pub write: WriteArgs,
}

pub fn run(args: SyncArgs) -> anyhow::Result<u8> {
    let project = Project::open(&args.target)?;
    // Without `build_models`'s warning: two packages would edit one file, so refuse.
    let built = project.build_models_with(&gloss_resolve::Overlay::new());
    if let Some(shared) = project.shared_docs_folders(&built).first() {
        anyhow::bail!("{shared}");
    }
    let split = project.config.docs.mode == DocsMode::Split;
    let mut plan = Plan::default();
    let mut changes = Changes::new(&project.root);
    let mut synced = 0;
    for b in &built {
        if b.files.is_empty() && !split {
            continue;
        }
        synced += 1;
        plan.package(&project, b, split, &mut changes)?;
    }
    if synced == 0 {
        eprintln!(
            "nothing to sync: no package has files in {}, and [docs] mode is \"{}\"",
            project.layout.api,
            project.config.docs.mode.name()
        );
        return Ok(0);
    }
    let code = changes::finish(&changes, &args.write, &plan.summary())?;
    plan.print_orphans();
    Ok(code)
}

/// What `sync` does to the packages it has looked at so far.
#[derive(Default)]
struct Plan {
    /// Signature blocks added or rewritten.
    blocks: usize,
    /// Review markers added with rewritten blocks.
    markers: usize,
    stubs: usize,
    /// `path:line: message` and the help of each orphan entry.
    orphans: Vec<(String, Option<String>)>,
}

impl Plan {
    fn package(&mut self, project: &Project, built: &Built, split: bool, changes: &mut Changes) -> anyhow::Result<()> {
        let model = &built.model;
        // The text of each docs file, as read and as edited so far.
        let mut texts: BTreeMap<&str, (String, String)> = BTreeMap::new();
        for file in &built.files {
            let path = project.root.join(&file.path);
            let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", file.path))?;
            let edited = self.signatures(model, file, &text)?;
            texts.insert(file.path.as_str(), (text, edited));
        }

        let mut created: BTreeMap<String, String> = BTreeMap::new();
        if split {
            let read = |path: &str| std::fs::read_to_string(project.root.join(path)).ok();
            for (container, stubs) in stubs(project, built) {
                self.stubs += stubs.len();
                match home(model, &built.files, &container) {
                    Some(path) => {
                        let (_, text) = texts.get_mut(path).context("a docs file was not read")?;
                        *text = add_stubs(path, text, model, &container, &stubs)?;
                    }
                    None => {
                        let path = project.layout.container_file(built.package.short_name(), &container);
                        let text = created.entry(path).or_default();
                        let newline = if text.is_empty() {
                            new_file_newline(built, &container, read)
                        } else {
                            gloss_edit::LineIndex::new(text).newline()
                        };
                        text.push_str(&new_file(model, &container, &stubs, newline));
                    }
                }
            }
        }

        for (path, (before, after)) in texts {
            if before != after {
                changes.edit(path, TextEdit::replace(0..before.len(), after));
            }
        }
        for (path, text) in created {
            changes.create(&path, text);
        }

        let paths: BTreeSet<&str> = built.files.iter().map(|file| file.path.as_str()).collect();
        for issue in &model.issues {
            if issue.kind == IssueKind::Orphan && paths.contains(issue.file.as_str()) {
                self.orphans.push((format!("{}:{}: {}", issue.file, issue.line, issue.message), issue.help.clone()));
            }
        }
        Ok(())
    }

    /// `text` with every entry's signature block in step with the code.
    fn signatures(&mut self, model: &PackageModel, file: &DocFile, text: &str) -> anyhow::Result<String> {
        let mut edits = Vec::new();
        for entry in &file.entries {
            let Some(signature) = model.resolve_link(&entry.symbol).and_then(|id| model.get(id)).and_then(Item::signature_block)
            else {
                continue;
            };
            match &entry.signature {
                Some(block) if normalize_signature(&block.text) == normalize_signature(&signature) => continue,
                Some(_) => self.markers += usize::from(entry.review.is_none()),
                None => {}
            }
            self.blocks += 1;
            edits.extend(gloss_sidecar::set_signature(text, entry, &signature, true));
        }
        gloss_edit::apply(text, &edits).with_context(|| format!("updating the signature blocks of {}", file.path))
    }

    /// "write 3 signature blocks, 1 review marker and 5 stubs", for the summary line.
    fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.blocks > 0 {
            parts.push(plural(self.blocks, "signature block"));
        }
        if self.markers > 0 {
            parts.push(plural(self.markers, "review marker"));
        }
        if self.stubs > 0 {
            parts.push(plural(self.stubs, "stub"));
        }
        match parts.split_last() {
            Some((last, [])) => format!("write {last}"),
            Some((last, rest)) => format!("write {} and {last}", rest.join(", ")),
            None => "write nothing".to_string(),
        }
    }

    fn print_orphans(&self) {
        if self.orphans.is_empty() {
            return;
        }
        let count = match self.orphans.len() {
            1 => "1 entry".to_string(),
            count => format!("{} entries", changes::thousands(count)),
        };
        eprintln!("{count} for symbols that name nothing (sync never deletes them):");
        for (orphan, help) in &self.orphans {
            match help {
                Some(help) => eprintln!("  {orphan} ({help})"),
                None => eprintln!("  {orphan}"),
            }
        }
    }
}

/// The items that need a stub, by container ID, in the order the container lists them; a
/// container that needs one itself comes first in its own list.
fn stubs<'m>(project: &Project, built: &'m Built) -> BTreeMap<String, Vec<&'m Item>> {
    let model = &built.model;
    let reported: BTreeSet<String> = rules::run(model)
        .into_iter()
        .filter(|diagnostic| diagnostic.rule == Rule::MissingDocs)
        .filter_map(|diagnostic| project.config.check.apply(diagnostic))
        .filter_map(|diagnostic| diagnostic.symbol)
        .collect();
    let with_entry: BTreeSet<&str> = built
        .files
        .iter()
        .flat_map(|file| &file.entries)
        .filter_map(|entry| model.resolve_link(&entry.symbol))
        .map(String::as_str)
        .collect();
    let wanted: BTreeSet<String> = rules::coverage(model)
        .undocumented
        .into_iter()
        .filter(|id| !with_entry.contains(id.as_str()) && reported.contains(&symbol_of(model, id)))
        .collect();

    let mut out: BTreeMap<String, Vec<&Item>> = BTreeMap::new();
    for id in &wanted {
        let Some(item) = model.get(id) else { continue };
        if item.is_container() {
            out.entry(item.id.clone()).or_default().insert(0, item);
        }
    }
    for container in model.containers.iter().filter_map(|id| model.get(id)) {
        for member in model.members(container) {
            if wanted.contains(&member.id) && !member.is_container() {
                out.entry(container.id.clone()).or_default().push(member);
            }
        }
    }
    out
}

/// `id` as `missing-docs` names it: a type drops `type ` and, at the top level, the root.
fn symbol_of(model: &PackageModel, id: &str) -> String {
    let Some(ty) = id.strip_prefix("type ") else {
        return id.to_owned();
    };
    let root = format!("{}.", model.root);
    match ty.strip_prefix(root.as_str()) {
        Some(name) if !model.root.is_empty() && !name.is_empty() => name.to_owned(),
        _ => ty.to_owned(),
    }
}

/// The docs file a container's entries are in: the one with its `#` entry, else the first
/// with entries of its members. `None` when it has none yet.
fn home<'f>(model: &PackageModel, files: &'f [DocFile], container: &str) -> Option<&'f str> {
    let resolves = |symbol: &str| model.resolve_link(symbol).map(String::as_str);
    let title = files.iter().find(|file| {
        file.entries.iter().any(|entry| entry.level == 1 && resolves(&entry.symbol) == Some(container))
    });
    let members = || {
        files.iter().find(|file| {
            file.entries.iter().any(|entry| {
                resolves(&entry.symbol)
                    .and_then(|id| model.get(id))
                    .is_some_and(|item| item.id == container || item.parent.as_deref() == Some(container))
            })
        })
    };
    title.or_else(members).map(|file| file.path.as_str())
}

fn stub_entry<'a>(item: &'a Item, level: u8, signature: Option<&'a str>) -> NewEntry<'a> {
    NewEntry { symbol: &item.id, level, signature, body: "" }
}

/// `text` (the docs file at `path`) with `stubs` added: the container's `#` entry at the top if
/// it is in `stubs` and missing, the others at the end under `## Unsorted`.
fn add_stubs(path: &str, text: &str, model: &PackageModel, container: &str, stubs: &[&Item]) -> anyhow::Result<String> {
    let file = gloss_sidecar::parse(path, text);
    let newline = file.newline;
    let mut text = text.to_owned();
    let (title, members): (Vec<&Item>, Vec<&Item>) = stubs.iter().partition(|item| item.id == container);
    if let Some(item) = title.first() {
        let has_title = file
            .entries
            .iter()
            .any(|entry| entry.level == 1 && model.resolve_link(&entry.symbol).map(String::as_str) == Some(container));
        if !has_title {
            let signature = item.signature_block();
            let rendered = gloss_sidecar::render_file(&stub_entry(item, 1, signature.as_deref()), newline);
            let edit = gloss_sidecar::insert_block(&text, gloss_edit::bom_len(&text), &rendered, newline);
            text = gloss_edit::apply(&text, &[edit]).with_context(|| format!("adding a stub to {path}"))?;
        }
    }
    if members.is_empty() {
        return Ok(text);
    }
    let file = gloss_sidecar::parse(path, &text);
    let rendered = rendered_stubs(&members, newline);
    let edit = gloss_sidecar::insert_entry(&file, &text, Some(UNSORTED), &rendered);
    gloss_edit::apply(&text, &[edit]).with_context(|| format!("adding stubs to {path}"))
}

/// The line break for a new docs file for `container`: its own source file's (libraries can mix
/// them), else the package's first docs file's, else `\n`. `read` reads a project-relative path.
pub(crate) fn new_file_newline(
    built: &Built,
    container: &str,
    mut read: impl FnMut(&str) -> Option<String>,
) -> &'static str {
    let mut line_break = |path: &str| {
        let text = read(path)?;
        text.contains('\n').then(|| gloss_edit::LineIndex::new(&text).newline())
    };
    let item = built.model.get(container);
    let own = item.and_then(|item| {
        let code = item.code.as_ref().map(|code| code.file.as_str());
        let doc = item.doc.as_ref().filter(|doc| doc.form != DocForm::Entry).map(|doc| doc.file.as_str());
        code.or(doc)
    });
    own.and_then(&mut line_break)
        .or_else(|| built.files.iter().find_map(|file| line_break(&file.path)))
        .unwrap_or("\n")
}

/// A new file for `container`: its `#` entry, then the other `stubs` under `## Unsorted`.
fn new_file(model: &PackageModel, container: &str, stubs: &[&Item], newline: &str) -> String {
    let signature = model.get(container).and_then(Item::signature_block);
    let title = NewEntry { symbol: container, level: 1, signature: signature.as_deref(), body: "" };
    let mut text = gloss_sidecar::render_file(&title, newline);
    let members: Vec<&Item> = stubs.iter().copied().filter(|item| item.id != container).collect();
    if !members.is_empty() {
        text.push_str(newline);
        text.push_str(&gloss_sidecar::render_group(UNSORTED, newline));
        text.push_str(newline);
        text.push_str(&rendered_stubs(&members, newline));
    }
    text
}

/// Level-3 stubs, one blank line apart.
fn rendered_stubs(items: &[&Item], newline: &str) -> String {
    let rendered: Vec<String> = items
        .iter()
        .map(|item| {
            let signature = item.signature_block();
            gloss_sidecar::render_entry(&stub_entry(item, 3, signature.as_deref()), newline)
        })
        .collect();
    rendered.join(newline)
}
