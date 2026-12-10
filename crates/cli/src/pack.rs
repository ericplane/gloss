//! `gloss pack`: a copy of each package's source folder (its entry module's folder) with the docs
//! rewritten by [`gloss_pack`]. Every file is packed in memory first, so a file that doesn't parse
//! stops the run before anything is written; the project itself is never written.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use clap::{Args, ValueEnum};
use gloss_emit::HoverLinks;
use gloss_model::{Declared, DocForm, Item, PackageModel};
use gloss_pack::{Docs, Options, Summary};
use gloss_resolve::Package;

use crate::Target;
use crate::changes::{plural, thousands};
use crate::project::{Built, Project};

#[derive(Args)]
pub struct PackArgs {
    #[command(flatten)]
    pub target: Target,
    /// The folder to write the copy to; each package's source folder goes to its path from the
    /// project root inside it [default: `out` under [pack] in gloss.toml]
    #[arg(long, value_name = "DIR")]
    pub out: Option<PathBuf>,
    /// What the copy keeps of the docs [default: `docs` under [pack], else summary]
    #[arg(long, value_enum)]
    pub docs: Option<DocsArg>,
    /// Turn removed lines into blank lines, so that line numbers in errors from the copy match
    /// the source (summary and strip only)
    #[arg(long)]
    pub keep_lines: bool,
    /// Make each `--` hover line right below a doc block its declaration's summary line, in its
    /// own words, as `slim --hover-lines` reads them (summary only) [default: `hover-lines`
    /// under [pack]]
    #[arg(long)]
    pub hover_lines: bool,
    /// Empty the --out folder first when it is not empty
    #[arg(long)]
    pub clean: bool,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum DocsArg {
    /// One `---` line with its summary above each documented declaration, for editor tooltips
    Summary,
    /// No doc comments
    Strip,
    /// Every doc comment; in split mode the docs folder's entries are written in
    Full,
}

impl DocsArg {
    fn docs(self) -> Docs {
        match self {
            DocsArg::Summary => Docs::Summary,
            DocsArg::Strip => Docs::Strip,
            DocsArg::Full => Docs::Full,
        }
    }
}

/// A folder to copy.
struct Folder {
    /// Relative to the project root, with `/` separators: `src`, `addons/ui`.
    rel: String,
    path: PathBuf,
    /// The packages with their entry module in it, selected ones first.
    packages: Vec<Package>,
}

/// What packing one folder did.
#[derive(Default)]
struct Tally {
    files: usize,
    doc_comments: usize,
    removed: usize,
    summaries: usize,
    hover_lines: usize,
    /// Where a summary was left out, as `file:line` of its declaration.
    no_room: Vec<String>,
    /// Bytes of the `.luau` and `.lua` files before and after.
    before: usize,
    after: usize,
}

pub fn run(args: PackArgs) -> anyhow::Result<u8> {
    let project = Project::open(&args.target)?;
    let docs = match args.docs {
        Some(docs) => docs.docs(),
        None => project.config.pack.docs.as_deref().and_then(Docs::from_name).unwrap_or_default(),
    };
    if args.keep_lines && docs == Docs::Full {
        bail!("--keep-lines works with --docs summary or strip: full docs add lines");
    }
    if args.hover_lines && docs != Docs::Summary {
        bail!("--hover-lines works with --docs summary: the other modes write no summary lines");
    }
    let hover_lines = docs == Docs::Summary && (args.hover_lines || project.config.pack.hover_lines);
    let out = match (&args.out, &project.config.pack.out) {
        (Some(out), _) => std::path::absolute(out)?,
        (None, Some(out)) => project.root.join(out),
        (None, None) => bail!("say where to write the copy: --out DIR, or `out` under [pack] in gloss.toml"),
    };
    let everything = gloss_resolve::load(&project.root).packages;
    let folders = folders(&project, &everything)?;
    check_out(&project, &everything, &out)?;

    // Unselected packages with their entry module in a copied folder add their summaries too.
    let selected = project.build_models();
    let stage = crate::progress::stage("Reading packages");
    let mut built: Vec<&Built> = selected.iter().collect();
    let others: Vec<Built> = folders
        .iter()
        .flat_map(|folder| folder.packages.iter())
        .filter(|package| !project.packages.iter().any(|p| p.entry == package.entry))
        .map(|package| build_other(&project, package))
        .collect();
    built.extend(others.iter());

    // Symbol links and the site need every package's model.
    let rest: Vec<Built> = if docs == Docs::Summary {
        everything
            .iter()
            .filter(|package| !built.iter().any(|b| b.package.entry == package.entry))
            .map(|package| build_other(&project, package))
            .collect()
    } else {
        Vec::new()
    };
    let models: Vec<&PackageModel> = built.iter().map(|b| &b.model).chain(rest.iter().map(|b| &b.model)).collect();
    stage.next("Resolving links");
    let links = if docs == Docs::Summary { hover_links(&project, &models) } else { HoverLinks::plain(&models) };
    // The type each field is in, by file and line, for the links in field summaries.
    let mut fields_at: BTreeMap<(&str, u32), (&str, &str)> = BTreeMap::new();
    for model in &models {
        for item in model.items.values() {
            let Some(code) = &item.code else { continue };
            for field in &item.fields {
                if let Some(line) = field.line {
                    fields_at.entry((code.file.as_str(), line)).or_insert((model.name.as_str(), item.id.as_str()));
                }
            }
        }
    }

    // `full`: the docs folder's entries written into the comments, in memory.
    let inlined = if docs == Docs::Full && selected.iter().any(|b| !b.files.is_empty()) {
        stage.next("Writing the docs folder into the comments");
        Some(crate::eject::inline_everything(&project, &selected)?)
    } else {
        None
    };

    // Summaries by file; where two fall on one declaration, the one attached right above it wins.
    let mut anchored: BTreeMap<String, Vec<(bool, Summary)>> = BTreeMap::new();
    let mut unplaced: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for b in &built {
        for item in b.model.items.values() {
            let Some(text) = item.summary.as_deref().filter(|s| !s.trim().is_empty()) else { continue };
            let counts = unplaced.entry(b.package.short_name().to_owned()).or_default();
            match anchor(item) {
                Some((file, line, attached)) if folders.iter().any(|f| inside(file, &f.rel)) => {
                    let summary = Summary { line, text: links.summary(&b.model.name, Some(&item.id), text) };
                    anchored.entry(file.to_owned()).or_default().push((attached, summary));
                }
                Some(_) => counts.1 += 1,
                None => counts.0 += 1,
            }
        }
    }
    let summaries: BTreeMap<String, Vec<Summary>> = anchored
        .into_iter()
        .map(|(file, mut list)| {
            list.sort_by_key(|(attached, _)| !attached);
            (file, list.into_iter().map(|(_, summary)| summary).collect())
        })
        .collect();

    let options = Options { docs, keep_lines: args.keep_lines, hover_lines };
    let mut written: Vec<(String, Vec<u8>)> = Vec::new();
    let mut tallies: Vec<Tally> = Vec::new();
    let mut problems: Vec<String> = Vec::new();
    for folder in &folders {
        let mut tally = Tally::default();
        stage.next(format!("Packing {}", folder.rel));
        let paths = files_in(&folder.path)?;
        let total = paths.len();
        for (index, path) in paths.into_iter().enumerate() {
            stage.count(index + 1, total);
            let rel = relative(&project.root, &path);
            let bytes = std::fs::read(&path).with_context(|| format!("reading {rel}"))?;
            tally.files += 1;
            let luau = matches!(path.extension().and_then(|e| e.to_str()), Some("luau" | "lua"));
            let text = match String::from_utf8(bytes) {
                Ok(text) if luau => text,
                Ok(text) => {
                    written.push((rel, text.into_bytes()));
                    continue;
                }
                Err(error) => {
                    if luau {
                        eprintln!("warning: {rel} is not UTF-8 text; it is copied as it is");
                    }
                    written.push((rel, error.into_bytes()));
                    continue;
                }
            };
            let source = inlined.as_ref().and_then(|i| i.sources.get(&rel)).unwrap_or(&text);
            let wanted = summaries.get(&rel).map(Vec::as_slice).unwrap_or_default();
            let field = |line: u32, text: &str| match fields_at.get(&(rel.as_str(), line)) {
                Some((package, id)) => links.summary(package, Some(id), text),
                None => links.summary("", None, text),
            };
            match gloss_pack::pack_with(source, wanted, &options, &field) {
                Ok(packed) => {
                    let stats = &packed.stats;
                    tally.doc_comments += stats.doc_comments;
                    tally.removed += stats.removed;
                    tally.summaries += stats.summaries;
                    tally.hover_lines += stats.hover_lines;
                    tally.no_room.extend(stats.no_room.iter().map(|line| format!("{rel}:{line}")));
                    tally.before += text.len();
                    tally.after += packed.text.len();
                    written.push((rel, packed.text.into_bytes()));
                }
                Err(error) => problems.push(format!("{rel}: {error}")),
            }
        }
        tallies.push(tally);
    }
    if !problems.is_empty() {
        drop(stage);
        eprintln!("error: {} could not be packed, so nothing was written:", plural(problems.len(), "file"));
        for problem in &problems {
            eprintln!("  {problem}");
        }
        return Ok(2);
    }

    stage.next("Writing files");
    prepare_out(&out, args.clean)?;
    for (index, (rel, bytes)) in written.iter().enumerate() {
        stage.count(index + 1, written.len());
        let path = out.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        std::fs::write(&path, bytes).with_context(|| format!("writing {}", path.display()))?;
    }
    drop(stage);

    for (folder, tally) in folders.iter().zip(&tallies) {
        let names: Vec<&str> = folder.packages.iter().map(Package::short_name).collect();
        let mut line = format!("{} ({}): {}", names.join(", "), folder.rel, plural(tally.files, "file"));
        let bytes = match tally.after.checked_sub(tally.before) {
            Some(added) if added > 0 => format!("{} bytes added", thousands(added)),
            _ => format!("{} bytes", thousands(tally.before - tally.after)),
        };
        match docs {
            Docs::Full => {
                line.push_str(&format!("; kept {}", plural(tally.doc_comments, "doc comment")));
                if tally.after != tally.before {
                    line.push_str(&format!(" ({bytes})"));
                }
            }
            Docs::Summary | Docs::Strip => {
                line.push_str(&format!("; removed {} ({bytes})", plural(tally.removed, "doc comment")));
            }
        }
        if docs == Docs::Summary {
            line.push_str(&format!("; {}", plural(tally.summaries, "summary line")));
            if tally.hover_lines > 0 {
                line.push_str(&format!(" ({} from `--` hover lines)", thousands(tally.hover_lines)));
            }
            if !tally.no_room.is_empty() {
                line.push_str(&format!("; {} found no free line", plural(tally.no_room.len(), "summary")));
            }
        }
        eprintln!("{line}");
        if docs == Docs::Summary && !tally.no_room.is_empty() {
            eprintln!("  at {}", tally.no_room.join(", "));
        }
    }
    if docs == Docs::Summary {
        for (package, (docs_only, outside)) in &unplaced {
            if *docs_only > 0 {
                eprintln!(
                    "{package}: {} declared only in docs, with no declaration for a summary line",
                    plural(*docs_only, "item")
                );
            }
            if *outside > 0 {
                eprintln!("{package}: {} declared outside the copied folders", plural(*outside, "documented item"));
            }
        }
    }
    if let Some(inlined) = &inlined {
        eprintln!("wrote {} from the docs folder into the comments", plural(inlined.entries, "entry"));
        if !inlined.skipped.is_empty() {
            eprintln!("left out {}:", plural(inlined.skipped.len(), "entry"));
            for line in inlined.skipped.iter().take(20) {
                eprintln!("  {line}");
            }
            if inlined.skipped.len() > 20 {
                eprintln!("  and {} more", inlined.skipped.len() - 20);
            }
        }
    }
    if docs == Docs::Summary
        && let Some(address) = links.address()
    {
        eprintln!("links in summary lines go to {address}");
    }
    eprintln!("wrote {} to {}", plural(written.len(), "file"), out.display());
    Ok(0)
}

/// Summary-line links go to the [output.starlight] site when it can be built, else are plain text.
fn hover_links<'m>(project: &Project, models: &[&'m PackageModel]) -> HoverLinks<'m> {
    let Some(config) = project.config.output.starlight.as_ref().filter(|config| config.site.is_some()) else {
        return HoverLinks::plain(models);
    };
    let links = crate::emit::read_sources(project, Some(config), false)
        .map_err(|error| format!("{error:#}"))
        .and_then(|sources| HoverLinks::new(config, models, &sources));
    links.unwrap_or_else(|error| {
        eprintln!("warning: links in summary lines are plain text: the site in [output.starlight] can't be built: {error}");
        HoverLinks::plain(models)
    })
}

/// The folders to copy: each selected package's source folder, once, and none inside another.
fn folders(project: &Project, everything: &[Package]) -> anyhow::Result<Vec<Folder>> {
    let root = real(&project.root);
    let mut dirs: Vec<PathBuf> = Vec::new();
    for package in &project.packages {
        let dir = package.entry.parent().map(Path::to_path_buf).unwrap_or_default();
        if real(&dir) == root {
            bail!(
                "the entry module of `{}` ({}) is in the project folder, so its source folder would be the whole \
                 project; gloss pack copies a package's own folder, so move the module into one, such as src/",
                package.name,
                relative(&project.root, &package.entry)
            );
        }
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs.sort();
    let mut kept: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        if !kept.iter().any(|outer| real(&dir).starts_with(real(outer))) {
            kept.push(dir);
        }
    }
    let mut folders: Vec<Folder> = kept
        .into_iter()
        .map(|path| Folder { rel: relative(&project.root, &path), path, packages: Vec::new() })
        .collect();
    let selected = everything.iter().filter(|p| project.packages.iter().any(|s| s.entry == p.entry));
    let others = everything.iter().filter(|p| !project.packages.iter().any(|s| s.entry == p.entry));
    for package in selected.chain(others) {
        let entry = real(&package.entry);
        if let Some(folder) = folders.iter_mut().find(|f| entry.starts_with(real(&f.path))) {
            folder.packages.push(package.clone());
        }
    }
    Ok(folders)
}

/// Where an item's summary line goes, `(file, line, attached)`: below its attached doc comment
/// when it has one, else above its declaration. `None` for an item declared only in docs.
fn anchor(item: &Item) -> Option<(&str, u32, bool)> {
    if item.declared != Declared::Code {
        return None;
    }
    for source in [&item.summary_comment, &item.doc].into_iter().flatten() {
        if source.form != DocForm::Entry && source.attached {
            return Some((source.file.as_str(), source.end_line + 1, true));
        }
    }
    item.code.as_ref().map(|code| (code.file.as_str(), code.line, false))
}

/// The model of a package that is not selected but has its entry module in a copied folder.
fn build_other(project: &Project, package: &Package) -> Built {
    let overlay = gloss_resolve::Overlay::new();
    let surface = gloss_resolve::surface_with(package, &overlay);
    let files = project.docs_files_with(package, &overlay);
    let model = gloss_model::build_with_docs(&project.root, package, &surface, &files);
    Built { package: package.clone(), model, files }
}

/// Refuses an `--out` that is or holds the project, or overlaps a source, docs or guides folder.
fn check_out(project: &Project, everything: &[Package], out: &Path) -> anyhow::Result<()> {
    let shown = out.display();
    if out.is_file() {
        bail!("--out {shown} is a file; give a folder");
    }
    let target = real(out);
    let root = real(&project.root);
    let advice = "give a folder of its own, such as dist/pack";
    if target == root {
        bail!("--out {shown} is the project folder; {advice}");
    }
    if root.starts_with(&target) {
        bail!("--out {shown} holds the project; {advice}");
    }
    let mut guarded: Vec<(PathBuf, String)> = Vec::new();
    for package in everything {
        if let Some(dir) = package.entry.parent().filter(|dir| real(dir) != root) {
            guarded.push((dir.to_path_buf(), format!("the source folder of `{}`", package.name)));
        }
    }
    guarded.push((project.root.join(&project.config.docs.api), "the docs folder".into()));
    if let Some(guides) = &project.config.docs.guides {
        guarded.push((project.root.join(guides), "the guides folder".into()));
    }
    for (dir, what) in guarded {
        let folder = real(&dir);
        let rel = relative(&project.root, &dir);
        let relation = if target == folder {
            "is"
        } else if target.starts_with(&folder) {
            "is inside"
        } else if folder.starts_with(&target) {
            "holds"
        } else {
            continue;
        };
        bail!("--out {shown} {relation} {what} ({rel}); {advice}");
    }
    Ok(())
}

/// Makes `out` ready: created when missing, emptied with `--clean`, else it must be empty.
fn prepare_out(out: &Path, clean: bool) -> anyhow::Result<()> {
    if !out.exists() {
        return std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()));
    }
    let entries: Vec<std::fs::DirEntry> =
        std::fs::read_dir(out).with_context(|| format!("reading {}", out.display()))?.collect::<Result<_, _>>()?;
    if entries.is_empty() {
        return Ok(());
    }
    if !clean {
        bail!("{} is not empty; add --clean to empty it first", out.display());
    }
    if out.join(".git").exists() {
        bail!("{} holds a .git folder, and gloss pack does not empty a repository; give another folder", out.display());
    }
    for entry in entries {
        let path = entry.path();
        let removed = if entry.file_type()?.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
        removed.with_context(|| format!("removing {}", path.display()))?;
    }
    Ok(())
}

/// Every file below `dir`, sorted. A link to a folder is skipped with a warning.
fn files_in(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut entries: Vec<std::fs::DirEntry> =
        std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))?.collect::<Result<_, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    let mut out = Vec::new();
    for entry in entries {
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            out.extend(files_in(&path)?);
        } else if path.is_file() {
            out.push(path);
        } else if kind.is_symlink() {
            eprintln!("warning: skipped {}: a link to a folder", path.display());
        }
    }
    Ok(out)
}

/// `path` relative to `root`, with `/` separators.
fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

/// Whether the project-relative `file` is inside the project-relative folder `folder`.
fn inside(file: &str, folder: &str) -> bool {
    file.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

/// `path` made absolute with its existing part canonicalized, so two spellings compare equal.
fn real(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut existing = absolute.as_path();
    let mut rest = Vec::new();
    loop {
        if let Ok(canonical) = existing.canonicalize() {
            let mut out = canonical;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_owned());
                existing = parent;
            }
            _ => return absolute,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_inside_folders() {
        assert!(inside("src/init.luau", "src"));
        assert!(inside("addons/ui/ScribeVide.luau", "addons/ui"));
        assert!(!inside("srcs/init.luau", "src"));
        assert!(!inside("src", "src"));
    }

    #[test]
    fn real_paths_resolve_what_exists() {
        let dir = std::env::temp_dir().join(format!("gloss-pack-real-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a")).unwrap();
        let through = real(&dir.join("a").join("..").join("a").join("missing"));
        assert_eq!(through, real(&dir.join("a")).join("missing"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
