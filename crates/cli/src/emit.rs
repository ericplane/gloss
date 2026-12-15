//! `gloss emit`: writes the docs site from the model and the guides ([output] in gloss.toml).
//! A file is written only when its content changed; a `clean = true` folder loses the files
//! gloss did not write.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};
use clap::Args;
use gloss_check::Diagnostic;
use gloss_check::rules::{SiteLink, SitePage, SiteTarget, site_links};
use gloss_emit::{HoverLinks, LinkTarget, MarkdownConfig, Output, PesdeConfig, SiteConfig, SiteFiles, Sources, StarlightConfig};
use gloss_model::PackageModel;
use gloss_resolve::{Package, SourceKind};

use crate::Target;
use crate::project::{Built, Project};

#[derive(Args)]
pub struct EmitArgs {
    #[command(flatten)]
    target: Target,
    /// Write nothing; list the files that differ from what gloss would write, and exit with 1
    /// when any do (for CI)
    #[arg(long)]
    check: bool,
}

pub fn run(args: EmitArgs) -> anyhow::Result<u8> {
    let project = Project::open(&args.target)?;
    let output = project.config.output.clone();
    if output.site.is_none() && output.starlight.is_none() && output.markdown.is_none() && output.pesde.is_none() {
        bail!(
            "nothing to emit: gloss.toml has no [output.site], [output.starlight], [output.markdown] or [output.pesde]\n  \
             help: add `[output.site]` with `dir = \"site\"` for a complete docs site"
        );
    }
    let built = project.build_models();
    let models: Vec<&PackageModel> = built.iter().map(|built| &built.model).collect();
    let stage = crate::progress::stage("Reading guides");
    let sources = read_sources(&project, output.starlight.as_ref(), true)?;
    let site = output.site.as_ref().map(|config| site_input(&project, config, &sources, true)).transpose()?;
    stage.next("Building pages");
    let targets = Targets {
        site: site.as_ref(),
        starlight: output.starlight.as_ref(),
        markdown: output.markdown.as_ref(),
        pesde: output.pesde.as_ref(),
    };
    let plan = plan(&project, &models, &sources, &targets)?;
    stage.next("Comparing files");
    let changes = plan.changes(&project.root)?;
    if args.check {
        drop(stage);
        for change in &changes {
            println!("{}", change.describe());
        }
        if changes.is_empty() {
            eprintln!("{} files up to date", plan.files.len() + plan.copies.len());
            return Ok(0);
        }
        eprintln!("{} of the site's files differ from what `gloss emit` writes", changes.len());
        return Ok(1);
    }
    stage.next("Writing files");
    plan.apply(&project.root, &changes)?;
    drop(stage);
    let written = changes.iter().filter(|change| !matches!(change, Change::Delete(_))).count();
    let deleted = changes.len() - written;
    let total = plan.files.len() + plan.copies.len();
    eprintln!("wrote {written} of {total} files, {} unchanged; deleted {deleted}", total - written);
    Ok(0)
}

/// Builds and writes only the `[output.site]` target, as `gloss emit` would; returns the site folder.
pub(crate) fn emit_site(project: &Project) -> anyhow::Result<PathBuf> {
    let Some(config) = &project.config.output.site else {
        bail!("gloss.toml has no [output.site]\n  help: add `[output.site]` with `dir = \"site\"`")
    };
    let built = project.build_models();
    let models: Vec<&PackageModel> = built.iter().map(|built| &built.model).collect();
    let sources = read_sources(project, None, false)?;
    let site = site_input(project, config, &sources, true)?;
    let targets = Targets { site: Some(&site), ..Targets::default() };
    let plan = plan(project, &models, &sources, &targets)?;
    let changes = plan.changes(&project.root)?;
    plan.apply(&project.root, &changes)?;
    Ok(project.root.join(&config.dir))
}

/// The outputs to plan.
#[derive(Default)]
struct Targets<'a> {
    site: Option<&'a SiteInput<'a>>,
    starlight: Option<&'a StarlightConfig>,
    markdown: Option<&'a MarkdownConfig>,
    pesde: Option<&'a PesdeConfig>,
}

/// `[output.site]` with what it reads beyond the other targets.
struct SiteInput<'a> {
    config: &'a SiteConfig,
    /// The guides plus the site's own page sources and the README.
    sources: Sources,
    files: SiteFiles,
}

/// Reads what the site needs on top of `base`: its page sources, the README for the home
/// page, its `css` and `head` files, and page dates when `last-updated` is on.
fn site_input<'a>(project: &Project, config: &'a SiteConfig, base: &Sources, dates: bool) -> anyhow::Result<SiteInput<'a>> {
    let mut sources = base.clone();
    for page in config.pages.values() {
        let source = page.source().replace('\\', "/");
        if sources.texts.contains_key(&source) {
            continue;
        }
        let path = if Path::new(&source).is_absolute() { PathBuf::from(&source) } else { project.root.join(&source) };
        let text =
            std::fs::read_to_string(&path).with_context(|| format!("[output.site] pages: reading {}", path.display()))?;
        sources.texts.insert(source, text);
    }
    let names: BTreeSet<String> = std::fs::read_dir(&project.root)
        .map(|entries| entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    if let Some(readme) = gloss_emit::READMES.iter().find(|name| names.contains(**name))
        && !sources.texts.contains_key(*readme)
    {
        let path = project.root.join(readme);
        let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        sources.texts.insert((*readme).to_owned(), text);
    }
    if dates && config.last_updated {
        let wanted: BTreeSet<String> = sources.texts.keys().cloned().chain(api_sources(project)).collect();
        if wanted.iter().any(|path| !sources.dates.contains_key(path)) {
            let _stage = crate::progress::stage("Reading page dates from git");
            sources.dates = git_dates(&project.root, wanted);
        }
    }
    let read = |path: &str, key: &str| {
        let full = project.root.join(path.replace('\\', "/"));
        std::fs::read_to_string(&full).with_context(|| format!("[output.site] {key}: reading {}", full.display()))
    };
    let files = SiteFiles {
        css: config.css.iter().map(|path| read(path, "css")).collect::<anyhow::Result<_>>()?,
        head: config.head.as_deref().map(|path| read(path, "head")).transpose()?,
    };
    Ok(SiteInput { config, sources, files })
}

/// What `gloss emit` would write.
#[derive(Default)]
struct Plan {
    /// Files by path relative to the project root.
    files: BTreeMap<String, String>,
    /// Copied files: destination to source, both absolute.
    copies: BTreeMap<PathBuf, PathBuf>,
    /// Folders gloss owns (`clean = true`), relative to the project root.
    owned: Vec<String>,
    /// What each `copy` puts in its destination, kept there for the next run.
    records: Vec<CopyRecord>,
}

/// The file in each `copy` destination that lists what `gloss emit` copied there, so the next
/// run can delete stale copies; only listed files are ever deleted.
const COPY_RECORD: &str = ".gloss-copied";

/// The files one `copy` puts in its destination, with a fingerprint of each: [`COPY_RECORD`].
struct CopyRecord {
    /// The destination folder, absolute.
    dir: PathBuf,
    /// The source folder, as gloss.toml names it.
    source: String,
    /// Fingerprint of each file, by its `/`-separated path below `dir`.
    files: BTreeMap<String, u64>,
}

impl CopyRecord {
    fn path(&self) -> PathBuf {
        self.dir.join(COPY_RECORD)
    }

    fn text(&self) -> String {
        let mut text = format!(
            "# The files `gloss emit` copied here from {}. When a file's source is gone, the next\n\
             # run deletes the copy, if it still holds what was copied. Files not listed here are\n\
             # never touched.\n",
            self.source
        );
        for (path, fingerprint) in &self.files {
            text.push_str(&format!("{fingerprint:016x}  {path}\n"));
        }
        text
    }

    /// The `(path, fingerprint)` entries of the record in `dir`; malformed lines and paths that
    /// would leave `dir` are skipped.
    fn load(dir: &Path) -> Vec<(String, u64)> {
        let Ok(text) = std::fs::read_to_string(dir.join(COPY_RECORD)) else { return Vec::new() };
        text.lines()
            .filter_map(|line| {
                let (fingerprint, path) = line.split_once("  ")?;
                let fingerprint = u64::from_str_radix(fingerprint, 16).ok().filter(|_| fingerprint.len() == 16)?;
                let path = path.trim_end_matches('\r');
                let safe = !path.is_empty()
                    && !path.starts_with('/')
                    && !path.contains(['\\', ':'])
                    && path.split('/').all(|part| !part.is_empty() && part != "." && part != "..");
                safe.then(|| (path.to_owned(), fingerprint))
            })
            .collect()
    }

    /// Writes the record when it changed. A copy of nothing gets no record, unless it had one.
    fn save(&self) -> anyhow::Result<()> {
        let path = self.path();
        let text = self.text();
        let old = std::fs::read_to_string(&path).ok();
        if old.as_deref() == Some(text.as_str()) || (old.is_none() && self.files.is_empty()) {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir).with_context(|| format!("creating {}", self.dir.display()))?;
        std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))
    }
}

/// FNV-1a over 64 bits: enough to tell whether a copy still holds what gloss put there.
fn fingerprint(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// One difference between the plan and the disk.
enum Change {
    Write(String, String),
    Copy(PathBuf, PathBuf),
    Delete(PathBuf),
}

impl Change {
    fn describe(&self) -> String {
        match self {
            Change::Write(path, _) => format!("would write {path}"),
            Change::Copy(destination, _) => format!("would copy {}", destination.display()),
            Change::Delete(path) => format!("would delete {}", path.display()),
        }
    }

    fn apply(&self, root: &Path) -> anyhow::Result<()> {
        match self {
            Change::Write(path, content) => {
                let path = root.join(path);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
                }
                std::fs::write(&path, content).with_context(|| format!("writing {}", path.display()))
            }
            Change::Copy(destination, source) => {
                if let Some(parent) = destination.parent() {
                    std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
                }
                std::fs::copy(source, destination)
                    .map(|_| ())
                    .with_context(|| format!("copying {} to {}", source.display(), destination.display()))
            }
            Change::Delete(path) => std::fs::remove_file(path).with_context(|| format!("deleting {}", path.display())),
        }
    }
}

impl Plan {
    /// The changes that bring the disk in line with the plan: differing files, stale files in
    /// owned folders, and unchanged copies whose source is gone.
    fn changes(&self, root: &Path) -> anyhow::Result<Vec<Change>> {
        let mut changes = Vec::new();
        for (path, content) in &self.files {
            if std::fs::read(root.join(path)).ok().as_deref() != Some(content.as_bytes()) {
                changes.push(Change::Write(path.clone(), content.clone()));
            }
        }
        for (destination, source) in &self.copies {
            let new = std::fs::read(source).with_context(|| format!("reading {}", source.display()))?;
            if std::fs::read(destination).ok() != Some(new) {
                changes.push(Change::Copy(destination.clone(), source.clone()));
            }
        }
        let planned: BTreeSet<PathBuf> = self
            .files
            .keys()
            .map(|path| normalize(&root.join(path)))
            .chain(self.copies.keys().map(|path| normalize(path)))
            .chain(self.records.iter().map(|record| normalize(&record.path())))
            .collect();
        let mut stale = BTreeSet::new();
        for dir in &self.owned {
            for file in files_below(&root.join(dir)) {
                if !planned.contains(&normalize(&file)) && stale.insert(normalize(&file)) {
                    changes.push(Change::Delete(file));
                }
            }
        }
        for record in &self.records {
            for (path, fingerprint_then) in CopyRecord::load(&record.dir) {
                let file = path.split('/').fold(record.dir.clone(), |dir, part| dir.join(part));
                if planned.contains(&normalize(&file)) || stale.contains(&normalize(&file)) {
                    continue;
                }
                let unchanged = std::fs::read(&file).is_ok_and(|bytes| fingerprint(&bytes) == fingerprint_then);
                if unchanged && stale.insert(normalize(&file)) {
                    changes.push(Change::Delete(file));
                }
            }
        }
        Ok(changes)
    }

    /// Makes `changes`, then deletes the folders they emptied and saves the copy records.
    fn apply(&self, root: &Path, changes: &[Change]) -> anyhow::Result<()> {
        for change in changes {
            change.apply(root)?;
        }
        for dir in &self.owned {
            remove_empty_dirs(&root.join(dir));
        }
        for record in &self.records {
            record.save()?;
            for change in changes {
                if let Change::Delete(path) = change {
                    remove_empty_parents(path, &record.dir);
                }
            }
        }
        Ok(())
    }

    fn add(&mut self, output: Output, owned: Option<&str>) -> anyhow::Result<()> {
        for file in output.files {
            if self.files.contains_key(&file.path) {
                bail!("two outputs would write {}", file.path);
            }
            self.files.insert(file.path, file.content);
        }
        if let Some(dir) = owned {
            self.owned.push(dir.trim_end_matches('/').to_owned());
        }
        Ok(())
    }
}

fn plan(project: &Project, models: &[&PackageModel], sources: &Sources, targets: &Targets) -> anyhow::Result<Plan> {
    let Targets { site, starlight, markdown, pesde } = *targets;
    let mut plan = Plan::default();
    if let Some(site) = site {
        let config = site.config;
        refuse_unparsed(models, &config.packages)?;
        let output = gloss_emit::site(config, models, &site.sources, &site.files).map_err(anyhow::Error::msg)?;
        plan.add(output.output, config.clean.then_some(config.dir.as_str()))?;
        for (destination, source) in &output.copies {
            inside(&project.root, source, "[output.site] file")?;
            let from = project.root.join(source);
            if from.is_file() {
                plan.copies.insert(project.root.join(destination), from);
            }
        }
        for (destination, source) in &config.copy {
            copy_folder(project, "[output.site]", destination, source, &mut plan)?;
        }
    }
    if let Some(config) = starlight {
        refuse_unparsed(models, &config.packages)?;
        let output = gloss_emit::starlight(config, models, sources).map_err(anyhow::Error::msg)?;
        plan.add(output, config.clean.then_some(config.dir.as_str()))?;
        for (destination, source) in &config.copy {
            copy_folder(project, "[output.starlight]", destination, source, &mut plan)?;
        }
    }
    if let Some(config) = markdown {
        refuse_unparsed(models, &config.packages)?;
        let output = gloss_emit::markdown(config, starlight, models, sources).map_err(anyhow::Error::msg)?;
        plan.add(output, config.clean.then_some(config.dir.as_str()))?;
    }
    if let Some(config) = pesde {
        refuse_unparsed(models, &config.packages)?;
        let output = gloss_emit::pesde(config, starlight, models, sources).map_err(anyhow::Error::msg)?;
        plan.add(output, config.clean.then_some(config.dir.as_str()))?;
    }
    for path in plan.files.keys() {
        inside(&project.root, path, "output file")?;
    }
    refuse_overlaps(project, &plan, targets)?;
    Ok(plan)
}

/// Refuses outputs that would overwrite or delete what gloss reads: no file may go into the
/// docs or guides folder, and a `clean` folder must not hold any input.
fn refuse_overlaps(project: &Project, plan: &Plan, targets: &Targets) -> anyhow::Result<()> {
    let root = &project.root;
    let docs = relative(root, &project.config.docs.api);
    let guides = project.config.docs.guides.as_deref().and_then(|guides| relative(root, guides));
    let read_folders = [
        (docs.as_deref(), "the docs folder ([docs] api), whose Markdown files are read as docs entries"),
        (guides.as_deref(), "the guides folder ([docs] guides), which the next run would read as guides"),
    ];
    let written = plan
        .files
        .keys()
        .filter_map(|path| relative(root, path))
        .chain(plan.copies.keys().filter_map(|path| relative(root, &path.to_string_lossy())));
    for path in written {
        for (folder, what) in read_folders {
            if let Some(folder) = folder.filter(|folder| !folder.is_empty())
                && below(&path, folder)
            {
                bail!("`gloss emit` would write {path} into {what}\n  help: point [output] at another folder");
            }
        }
    }

    let mut inputs: Vec<(String, &str)> = Vec::new();
    inputs.extend(docs.map(|docs| (docs, "the docs folder")));
    inputs.extend(guides.map(|guides| (guides, "the guides folder")));
    if let Some(config) = targets.starlight {
        inputs.extend(config.pages.values().filter_map(|page| relative(root, page.source())).map(|path| (path, "page source")));
        inputs.extend(config.copy.values().filter_map(|source| relative(root, source)).map(|path| (path, "copy source")));
    }
    if let Some(site) = targets.site {
        let config = site.config;
        inputs.extend(site.sources.texts.keys().filter_map(|path| relative(root, path)).map(|path| (path, "page source")));
        inputs.extend(config.copy.values().filter_map(|source| relative(root, source)).map(|path| (path, "copy source")));
        let files = config.css.iter().chain(&config.head).chain(&config.logo).chain(&config.favicon);
        inputs.extend(files.filter(|path| !path.contains("://")).filter_map(|path| relative(root, path)).map(|path| (path, "site file")));
    }
    inputs.extend(api_sources(project).iter().filter_map(|path| relative(root, path)).map(|path| (path, "source file")));
    for owned in &plan.owned {
        let Some(owned) = relative(root, owned) else { continue };
        if owned.is_empty() {
            bail!(
                "clean = true on the project folder would delete every file gloss did not write\n  \
                 help: set `dir` to the site's content folder"
            );
        }
        if let Some((path, what)) = inputs.iter().find(|(path, _)| below(path, &owned)) {
            bail!(
                "clean = true would delete the {what} {path}, since it is inside {owned}\n  \
                 help: set `dir` to a folder only gloss writes to, or leave out `clean`"
            );
        }
    }
    Ok(())
}

/// `path` relative to the project root, as [`normalize`] writes it: `""` is the root itself.
/// `None` for an absolute path outside the project.
fn relative(root: &Path, path: &str) -> Option<String> {
    let path = normalize(Path::new(path)).to_string_lossy().into_owned();
    if !Path::new(&path).is_absolute() && !path.starts_with('/') && !path.contains(':') {
        return Some(path);
    }
    let root = normalize(root).to_string_lossy().into_owned();
    if path == root {
        return Some(String::new());
    }
    path.strip_prefix(&format!("{root}/")).map(str::to_owned)
}

/// Whether `path` is `folder` or inside it; both as [`relative`] writes them.
fn below(path: &str, folder: &str) -> bool {
    folder.is_empty() || path == folder || path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

/// Refuses to write a site while a file of its packages does not parse: its docs would drop out.
fn refuse_unparsed(models: &[&PackageModel], packages: &[String]) -> anyhow::Result<()> {
    let selected = gloss_emit::select(models, packages).map_err(anyhow::Error::msg)?;
    let notes: Vec<String> = selected
        .iter()
        .flat_map(|model| &model.parse_errors)
        .map(|note| format!("  {}:{}: {}", note.file, note.line, note.message))
        .collect();
    if !notes.is_empty() {
        bail!(
            "not writing the site while these files do not parse (their docs would drop out of the pages):\n{}",
            notes.join("\n")
        );
    }
    Ok(())
}

/// Plans a copy of every file below `source` to `destination`, with its [`COPY_RECORD`].
fn copy_folder(project: &Project, table: &str, destination: &str, source: &str, plan: &mut Plan) -> anyhow::Result<()> {
    inside(&project.root, destination, "copy destination")?;
    let from = project.root.join(source.replace('\\', "/"));
    if !from.is_dir() {
        bail!("{table} copy: {source} is not a folder");
    }
    let to = project.root.join(destination);
    let mut record = CopyRecord { dir: to.clone(), source: source.replace('\\', "/"), files: BTreeMap::new() };
    for file in files_below(&from) {
        let relative = file.strip_prefix(&from).unwrap_or(&file);
        let name = relative.to_string_lossy().replace('\\', "/");
        if name == COPY_RECORD {
            continue;
        }
        let bytes = std::fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
        record.files.insert(name, fingerprint(&bytes));
        plan.copies.insert(to.join(relative), file.clone());
    }
    plan.records.push(record);
    Ok(())
}

/// Refuses paths that leave the project.
fn inside(root: &Path, path: &str, what: &str) -> anyhow::Result<()> {
    let normalized = path.replace('\\', "/");
    let escapes = normalized.starts_with('/')
        || normalized.contains(':')
        || normalized.split('/').any(|part| part == "..")
        || normalized.trim_matches('/').is_empty();
    if escapes {
        bail!("{what} {path} is not inside the project {}", root.display());
    }
    Ok(())
}

/// The guides and every configured page source, by the path the config names them with.
/// The pages hover links point at: [output.starlight]'s when it has a `site`, else [output.site]'s.
fn linked_site(project: &Project) -> Option<StarlightConfig> {
    let output = &project.config.output;
    if let Some(config) = output.starlight.as_ref().filter(|config| config.site.is_some()) {
        return Some(config.clone());
    }
    output.site.as_ref().filter(|config| config.site.is_some()).map(SiteConfig::pages_config)
}

/// Whether hover links go to a docs site, which needs every package's model.
pub(crate) fn links_to_site(project: &Project) -> bool {
    linked_site(project).is_some()
}

/// Links in hover text, as `gloss pack` and `gloss dts` write it: URLs on the docs site when
/// [output.starlight] or [output.site] has a `site`, else plain text.
pub(crate) fn hover_links<'m>(project: &Project, models: &[&'m PackageModel], what: &str) -> HoverLinks<'m> {
    let Some(config) = linked_site(project) else {
        return HoverLinks::plain(models);
    };
    let links = read_sources(project, Some(&config), false)
        .map_err(|error| format!("{error:#}"))
        .and_then(|sources| HoverLinks::new(&config, models, &sources));
    links.unwrap_or_else(|error| {
        eprintln!("warning: {what} are plain text: the docs site can't be built: {error}");
        HoverLinks::plain(models)
    })
}

pub(crate) fn read_sources(project: &Project, starlight: Option<&StarlightConfig>, dates: bool) -> anyhow::Result<Sources> {
    let mut sources = Sources { guides: project.config.docs.guides.clone(), ..Sources::default() };
    for package in &project.packages {
        if let Some(description) = manifest_description(package) {
            sources.descriptions.insert(package.name.clone(), description);
        }
    }
    if let Some(guides) = &sources.guides {
        let dir = project.root.join(guides);
        if !dir.is_dir() {
            bail!("[docs] guides: {guides} is not a folder");
        }
        for file in files_below(&dir) {
            if file.extension().is_some_and(|extension| extension == "md") {
                let relative = file.strip_prefix(&project.root).unwrap_or(&file).to_string_lossy().replace('\\', "/");
                let text = std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
                sources.texts.insert(relative, text);
            }
        }
    }
    if let Some(config) = starlight {
        for page in config.pages.values() {
            let source = page.source().replace('\\', "/");
            if sources.texts.contains_key(&source) {
                continue;
            }
            let path = if Path::new(&source).is_absolute() { PathBuf::from(&source) } else { project.root.join(&source) };
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("[output.starlight] pages: reading {}", path.display()))?;
            sources.texts.insert(source, text);
        }
        if dates && config.last_updated {
            let _stage = crate::progress::stage("Reading page dates from git");
            sources.dates = git_dates(&project.root, sources.texts.keys().cloned().chain(api_sources(project)).collect());
        }
    }
    Ok(sources)
}

/// The package's description: pesde's top-level `description`, else Wally's `[package]` one.
fn manifest_description(package: &Package) -> Option<String> {
    let mut manifests: Vec<_> =
        package.sources.iter().filter(|source| matches!(source.kind, SourceKind::Pesde | SourceKind::Wally)).collect();
    manifests.sort_by_key(|source| source.kind);
    manifests.into_iter().find_map(|source| {
        let table = std::fs::read_to_string(&source.manifest).ok()?.parse::<toml::Table>().ok()?;
        let table = match source.kind {
            SourceKind::Pesde => &table,
            _ => table.get("package")?.as_table()?,
        };
        let description = table.get("description")?.as_str()?.trim();
        (!description.is_empty()).then(|| description.to_owned())
    })
}

/// Every source file the API pages could be edited in: the files of the selected packages.
fn api_sources(project: &Project) -> Vec<String> {
    let mut out = Vec::new();
    for package in &project.packages {
        let dir = package.entry.parent().map(Path::to_path_buf).unwrap_or_else(|| project.root.clone());
        for file in files_below(&dir) {
            if file.extension().is_some_and(|extension| extension == "luau" || extension == "lua") {
                out.push(file.strip_prefix(&project.root).unwrap_or(&file).to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out
}

/// The date of the last commit that changed each of `paths`; empty outside a git repository.
fn git_dates(root: &Path, paths: BTreeSet<String>) -> BTreeMap<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=off", "log", "--format=%x01%cI", "--name-only", "--relative", "--no-renames"])
        .output();
    let output = match output {
        Ok(output) if output.status.success() => output,
        _ => {
            eprintln!("warning: last-updated: `git log` failed in {}; pages get no dates", root.display());
            return BTreeMap::new();
        }
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut dates = BTreeMap::new();
    let mut current: Option<&str> = None;
    for line in text.lines() {
        if let Some(date) = line.strip_prefix('\u{1}') {
            current = Some(date.trim());
            continue;
        }
        let path = line.trim();
        if path.is_empty() || !paths.contains(path) {
            continue;
        }
        if let Some(date) = current {
            dates.entry(path.to_owned()).or_insert_with(|| date.to_owned());
        }
    }
    dates
}

/// Every file below a folder, in path order. Missing folders have none.
fn files_below(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(path),
                Ok(kind) if kind.is_file() => out.push(path),
                _ => {}
            }
        }
    }
    out.sort();
    out
}

/// Deletes the empty folders below `dir`, deepest first; `dir` itself stays.
fn remove_empty_dirs(dir: &Path) {
    let mut dirs = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else { continue };
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                stack.push(entry.path());
                dirs.push(entry.path());
            }
        }
    }
    dirs.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    for dir in dirs {
        let _ = std::fs::remove_dir(dir);
    }
}

/// Deletes the folders `path` was in, innermost first, while they are empty and below `top`.
fn remove_empty_parents(path: &Path, top: &Path) {
    let top = normalize(top);
    let mut dir = path.parent();
    while let Some(current) = dir {
        let normalized = normalize(current);
        if normalized == top || !normalized.starts_with(&top) || std::fs::remove_dir(current).is_err() {
            break;
        }
        dir = current.parent();
    }
}

/// A path with `/` separators and no `.` parts, lowercase, for comparing.
fn normalize(path: &Path) -> PathBuf {
    let text = path.to_string_lossy().replace('\\', "/");
    let parts: Vec<&str> = text.split('/').filter(|part| *part != "." && !part.is_empty()).collect();
    let mut out = parts.join("/");
    if text.starts_with('/') {
        out.insert(0, '/');
    }
    PathBuf::from(out.to_lowercase())
}

/// `broken-link` findings for the guides, page sources and API docs, resolved against the site
/// `gloss emit` would write. Empty when there is no [output.starlight] or [output.site] and no
/// guides.
pub fn guide_links(project: &Project, built: &[Built]) -> Vec<Diagnostic> {
    let output = &project.config.output;
    let configured = output.starlight.clone().or_else(|| output.site.as_ref().map(SiteConfig::pages_config));
    if configured.is_none() && project.config.docs.guides.is_none() {
        return Vec::new();
    }
    let config = configured.unwrap_or_else(|| StarlightConfig {
        dir: "site".to_owned(),
        api: "api".to_owned(),
        ..StarlightConfig::default()
    });
    let failed = |error: String| {
        vec![Diagnostic::new(
            gloss_check::Rule::BrokenLink,
            crate::project::CONFIG_FILE,
            0,
            format!("the guide links could not be checked: {error}"),
        )]
    };
    let sources = match read_sources(project, Some(&config), false) {
        Ok(sources) => sources,
        Err(error) => return failed(format!("{error:#}")),
    };
    let models: Vec<&PackageModel> = built.iter().map(|built| &built.model).collect();
    let output = match gloss_emit::starlight(&config, &models, &sources) {
        Ok(output) => output,
        Err(error) => return failed(error),
    };
    let pages: Vec<SitePage> = output
        .pages
        .iter()
        .map(|page| SitePage { page: &page.page, source: page.source.as_deref(), anchors: &page.anchors })
        .collect();
    let links: Vec<SiteLink> = output
        .links
        .iter()
        .map(|link| SiteLink {
            file: &link.file,
            line: link.line,
            written: &link.written,
            target: match &link.target {
                LinkTarget::Page { page, anchor } => SiteTarget::Page { page, anchor: anchor.as_deref() },
                LinkTarget::File { path } => SiteTarget::File { path },
                LinkTarget::Missing { path } => SiteTarget::Missing { path },
                LinkTarget::Symbol { text } => SiteTarget::Symbol { text },
            },
        })
        .collect();
    let exists = |path: &str| project.root.join(path).exists();
    site_links(&models, &pages, &links, &exists)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_compare_relative_to_the_project() {
        let root = Path::new("C:/Work/Lib");
        assert_eq!(relative(root, "./Docs/API/").as_deref(), Some("docs/api"));
        assert_eq!(relative(root, ".").as_deref(), Some(""));
        assert_eq!(relative(root, r"C:\Work\Lib\docs-site\x").as_deref(), Some("docs-site/x"));
        assert_eq!(relative(root, "C:/Work/Lib").as_deref(), Some(""));
        assert_eq!(relative(root, "C:/Other/x.md"), None);
        assert!(below("docs/api/server.md", "docs/api"));
        assert!(below("docs/api", "docs/api"));
        assert!(!below("docs/apis/x.md", "docs/api"));
        assert!(below("anything", ""));
    }

    #[test]
    fn copy_records_list_only_files_inside_the_destination() {
        let dir = std::env::temp_dir().join(format!("gloss-emit-record-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let record = CopyRecord {
            dir: dir.clone(),
            source: "theme".to_owned(),
            files: BTreeMap::from([("img/card.png".to_owned(), 0xff), ("logo.svg".to_owned(), fingerprint(b"<svg/>"))]),
        };
        record.save().unwrap();
        let mut loaded = CopyRecord::load(&dir);
        loaded.sort();
        assert_eq!(loaded, [("img/card.png".to_owned(), 0xff), ("logo.svg".to_owned(), fingerprint(b"<svg/>"))]);

        let damaged = "# a comment\n\
                       0123456789abcdef  kept.png\r\n\
                       0123456789abcdef  ../outside.txt\n\
                       0123456789abcdef  /etc/passwd\n\
                       0123456789abcdef  C:/x.txt\n\
                       0123456789abcdef  img\\x.png\n\
                       0123456789abcdef  img//x.png\n\
                       0123456789abcdef  ./x.png\n\
                       12345  short.png\n\
                       0123456789abcdef  \n";
        std::fs::write(dir.join(COPY_RECORD), damaged).unwrap();
        assert_eq!(CopyRecord::load(&dir), [("kept.png".to_owned(), 0x0123_4567_89ab_cdef)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fingerprints_are_fnv1a() {
        assert_eq!(fingerprint(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fingerprint(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fingerprint(b"foobar"), 0x8594_4171_f739_67e8);
    }
}
