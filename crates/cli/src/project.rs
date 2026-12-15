//! Finding the project, reading `gloss.toml`, and choosing packages.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use gloss_check::CheckConfig;
use gloss_example::ExampleConfig;
use gloss_model::PackageModel;
use gloss_probe::ProbeConfig;
use gloss_resolve::Package;
use gloss_sidecar::{DocFile, Layout};

use crate::Target;

pub const CONFIG_FILE: &str = "gloss.toml";

/// Top-level tables `gloss.toml` may have. Others are reported and ignored.
const KNOWN_TABLES: &[&str] = &["package", "docs", "check", "example", "probe", "output", "api", "pack", "dts"];

/// Files that mark a project root when there is no `gloss.toml`.
const MANIFESTS: &[&str] = &["pesde.toml", "wally.toml", "default.project.json"];

pub struct Project {
    pub root: PathBuf,
    pub config: Config,
    pub packages: Vec<Package>,
    /// Where the docs folder is, and whether each package has a subfolder in it. Counts every
    /// package found, so it never depends on `--package`.
    pub layout: Layout,
}

#[derive(Default)]
pub struct Config {
    pub check: CheckConfig,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub entry: Option<String>,
    pub example: Option<ExampleConfig>,
    /// The `[probe]` table: type probes in the example place.
    pub probe: Option<ProbeConfig>,
    pub docs: DocsConfig,
    /// The `[output]` table: the site files `gloss emit` writes.
    pub output: OutputConfig,
    /// The `[pack]` table: defaults for `gloss pack`.
    pub pack: PackConfig,
    /// The `[api]` table: where `gloss api` keeps the API snapshots, and for which packages.
    pub api: gloss_api::ApiConfig,
    /// The `[dts]` table: roblox-ts declarations checked against the Luau docs.
    pub dts: Option<gloss_dts::DtsConfig>,
}

/// The `[pack]` table: defaults for `gloss pack`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackConfig {
    /// The folder for the copy, relative to the project root.
    pub out: Option<String>,
    /// `summary`, `strip` or `full`.
    pub docs: Option<String>,
    /// `hover-lines = true`: with `summary`, `--` hover lines become the summary lines.
    pub hover_lines: bool,
}

impl PackConfig {
    fn parse(table: &toml::Table) -> anyhow::Result<PackConfig> {
        let mut pack = PackConfig::default();
        match table.get("out") {
            None => {}
            Some(toml::Value::String(out)) if !out.trim().is_empty() => pack.out = Some(out.replace('\\', "/")),
            Some(_) => bail!("gloss.toml: [pack] out must be a folder, such as \"dist/pack\""),
        }
        match table.get("docs") {
            None => {}
            Some(toml::Value::String(docs)) if ["summary", "strip", "full"].contains(&docs.as_str()) => {
                pack.docs = Some(docs.clone());
            }
            Some(_) => bail!("gloss.toml: [pack] docs must be \"summary\", \"strip\" or \"full\""),
        }
        match table.get("hover-lines") {
            None => {}
            Some(toml::Value::Boolean(on)) => pack.hover_lines = *on,
            Some(_) => bail!("gloss.toml: [pack] hover-lines must be true or false"),
        }
        let known = ["out", "docs", "hover-lines"];
        for key in table.keys() {
            if !known.contains(&key.as_str()) {
                eprintln!("{}", unknown_key(key, "pack", &known));
            }
        }
        Ok(pack)
    }
}

/// The `[output]` table: `[output.site]`, `[output.starlight]`, `[output.markdown]` and `[output.pesde]`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutputConfig {
    pub site: Option<gloss_emit::SiteConfig>,
    pub starlight: Option<gloss_emit::StarlightConfig>,
    pub markdown: Option<gloss_emit::MarkdownConfig>,
    pub pesde: Option<gloss_emit::PesdeConfig>,
}

impl OutputConfig {
    fn parse(table: &toml::Table) -> anyhow::Result<OutputConfig> {
        let mut output = OutputConfig::default();
        if let Some(site) = table.get("site") {
            let config: gloss_emit::SiteConfig =
                site.clone().try_into().map_err(|error| anyhow::anyhow!("gloss.toml: [output.site]: {error}"))?;
            output.site = Some(config);
        }
        if let Some(starlight) = table.get("starlight") {
            let config: gloss_emit::StarlightConfig = starlight
                .clone()
                .try_into()
                .map_err(|error| anyhow::anyhow!("gloss.toml: [output.starlight]: {error}"))?;
            output.starlight = Some(config);
        }
        if let Some(markdown) = table.get("markdown") {
            let config: gloss_emit::MarkdownConfig = markdown
                .clone()
                .try_into()
                .map_err(|error| anyhow::anyhow!("gloss.toml: [output.markdown]: {error}"))?;
            output.markdown = Some(config);
        }
        if let Some(pesde) = table.get("pesde") {
            let config: gloss_emit::PesdeConfig = pesde
                .clone()
                .try_into()
                .map_err(|error| anyhow::anyhow!("gloss.toml: [output.pesde]: {error}"))?;
            output.pesde = Some(config);
        }
        let known = ["site", "starlight", "markdown", "pesde"];
        for key in table.keys() {
            if known.contains(&key.as_str()) {
                continue;
            }
            let help = match gloss_check::suggest(key, known) {
                Some(guess) => format!("did you mean [output.{guess}]?"),
                None => "gloss writes `site`, `starlight`, `markdown` and `pesde`".to_owned(),
            };
            eprintln!("warning: gloss.toml: unknown output [output.{key}] is ignored; {help}");
        }
        Ok(output)
    }
}

/// The `[docs]` table: where the long form of the docs lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocsConfig {
    pub mode: DocsMode,
    /// The docs folder from the project root, `/`-separated with no trailing `/`: `docs/api`.
    pub api: String,
    /// The guides folder, in the same form: every `.md` file below it is a site page.
    pub guides: Option<String>,
}

impl Default for DocsConfig {
    fn default() -> Self {
        DocsConfig { mode: DocsMode::default(), api: Layout::default().api, guides: None }
    }
}

/// `[docs] mode`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DocsMode {
    /// Docs live in source comments. The default when `[docs]` is missing.
    #[default]
    Inline,
    /// The long form lives in the docs folder; source keeps at most a summary line.
    Split,
}

impl DocsMode {
    /// The name `gloss.toml` uses.
    pub fn name(self) -> &'static str {
        match self {
            DocsMode::Inline => "inline",
            DocsMode::Split => "split",
        }
    }
}

/// One package, its docs-folder files and its docs model.
pub struct Built {
    pub package: Package,
    pub model: PackageModel,
    /// The package's docs-folder files (see [`Project::layout`]), merged into `model`.
    pub files: Vec<DocFile>,
}

impl Project {
    pub fn open(target: &Target) -> anyhow::Result<Project> {
        let start = match &target.path {
            Some(path) => std::path::absolute(path)?,
            None => std::env::current_dir()?,
        };
        if !start.is_dir() {
            bail!("{} is not a directory", start.display());
        }
        let root = find_root(&start);
        let config = match &target.config {
            Some(path) => {
                let path = std::path::absolute(path)?;
                if !path.is_file() {
                    bail!("config file {} does not exist", path.display());
                }
                Config::load_file(&path)?
            }
            None => Config::load(&root)?,
        };
        let loaded = {
            let _stage = crate::progress::stage("Finding packages");
            gloss_resolve::load(&root)
        };
        let layout = Layout { api: config.docs.api.clone(), per_package: loaded.packages.len() > 1 };
        let packages = select(loaded.packages, &target.packages, &config, &root)?;
        Ok(Project { root, config, packages, layout })
    }

    /// The selected packages' models, warning about packages that share a docs folder.
    pub fn build_models(&self) -> Vec<Built> {
        let built = self.build_models_with(&gloss_resolve::Overlay::new());
        for warning in self.shared_docs_folders(&built) {
            eprintln!("warning: {warning}");
        }
        built
    }

    /// One message per docs folder that packages with one short name share and that has (or in
    /// split mode will have) files: each entry there documents all of them.
    pub fn shared_docs_folders(&self, built: &[Built]) -> Vec<String> {
        let split = self.config.docs.mode == DocsMode::Split;
        let mut by_dir: Vec<(String, Vec<&Built>)> = Vec::new();
        for b in built {
            let dir = self.layout.package_dir(b.package.short_name());
            match by_dir.iter_mut().find(|(known, _)| *known == dir) {
                Some((_, list)) => list.push(b),
                None => by_dir.push((dir, vec![b])),
            }
        }
        by_dir
            .into_iter()
            .filter(|(_, list)| list.len() > 1 && (split || list.iter().any(|b| !b.files.is_empty())))
            .map(|(dir, list)| {
                let names: Vec<String> =
                    list.iter().map(|b| format!("`{}` ({})", b.model.name, b.model.entry)).collect();
                let names = match names.split_last() {
                    Some((last, [only])) => format!("{only} and {last}"),
                    Some((last, rest)) => format!("{}, and {last}", rest.join(", ")),
                    None => String::new(),
                };
                format!(
                    "packages {names} share the docs folder {dir}, so each entry there documents all of them; \
                     set `entry` under [package] in gloss.toml to pick one"
                )
            })
            .collect()
    }

    /// [`Project::build_models`] with the files in `overlay` read from it instead of disk.
    pub fn build_models_with(&self, overlay: &gloss_resolve::Overlay) -> Vec<Built> {
        let stage = crate::progress::stage("Reading packages");
        self.packages
            .iter()
            .enumerate()
            .map(|(index, package)| {
                stage.count(index + 1, self.packages.len());
                let surface = gloss_resolve::surface_with(package, overlay);
                let files = self.docs_files_with(package, overlay);
                let model = gloss_model::build_with_docs(&self.root, package, &surface, &files);
                Built { package: package.clone(), model, files }
            })
            .collect()
    }

    /// The package's docs-folder files in path order, read through `overlay`. A folder that
    /// cannot be read is reported on stderr and counts as empty.
    pub fn docs_files_with(&self, package: &Package, overlay: &gloss_resolve::Overlay) -> Vec<DocFile> {
        let short = package.short_name();
        match gloss_sidecar::load_package_with(&self.root, &self.layout, short, overlay) {
            Ok(files) => files,
            Err(error) => {
                eprintln!("warning: reading {}: {error}", self.layout.package_dir(short));
                Vec::new()
            }
        }
    }
}

/// The nearest folder with a `gloss.toml`, else the nearest with a package manifest, else `start`.
fn find_root(start: &Path) -> PathBuf {
    if let Some(dir) = start.ancestors().find(|dir| dir.join(CONFIG_FILE).is_file()) {
        return dir.to_path_buf();
    }
    if let Some(dir) = start
        .ancestors()
        .find(|dir| MANIFESTS.iter().any(|manifest| dir.join(manifest).is_file()))
    {
        return dir.to_path_buf();
    }
    start.to_path_buf()
}

impl Config {
    fn load(root: &Path) -> anyhow::Result<Config> {
        let path = root.join(CONFIG_FILE);
        if !path.is_file() {
            return Ok(Config::default());
        }
        Config::load_file(&path)
    }

    fn load_file(path: &Path) -> anyhow::Result<Config> {
        let source =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        // Validates the TOML and the [check] table, with friendly messages.
        let check = CheckConfig::parse(&source).map_err(|error| anyhow::anyhow!("{error}"))?;
        let table: toml::Table = source.parse().context("gloss.toml is not valid TOML")?;

        for key in table.keys() {
            if !KNOWN_TABLES.contains(&key.as_str()) {
                let guess = gloss_check::suggest(key, KNOWN_TABLES)
                    .map(|guess| format!("; did you mean [{guess}]?"))
                    .unwrap_or_default();
                eprintln!("warning: gloss.toml: unknown table [{key}] is ignored{guess}");
            }
        }

        let mut config = Config { check, ..Config::default() };
        if let Some(package) = table.get("package") {
            let Some(package) = package.as_table() else {
                bail!("gloss.toml: [package] must be a table");
            };
            config.include = string_list(package, "include")?;
            config.exclude = string_list(package, "exclude")?;
            config.entry = match package.get("entry") {
                None => None,
                Some(toml::Value::String(entry)) => Some(entry.replace('\\', "/")),
                Some(_) => bail!("gloss.toml: [package] entry must be a string"),
            };
            let known = ["include", "exclude", "entry"];
            for key in package.keys() {
                if !known.contains(&key.as_str()) {
                    eprintln!("{}", unknown_key(key, "package", &known));
                }
            }
        }
        if let Some(example) = table.get("example") {
            let example: ExampleConfig = example
                .clone()
                .try_into()
                .map_err(|error| anyhow::anyhow!("gloss.toml: [example]: {error}"))?;
            config.example = Some(example);
        }
        if let Some(probe) = table.get("probe") {
            let probe: ProbeConfig = probe
                .clone()
                .try_into()
                .map_err(|error| anyhow::anyhow!("gloss.toml: [probe]: {error}"))?;
            probe.validate().map_err(|error| anyhow::anyhow!("gloss.toml: {error}"))?;
            config.probe = Some(probe);
        }
        if let Some(docs) = table.get("docs") {
            let Some(docs) = docs.as_table() else {
                bail!("gloss.toml: [docs] must be a table");
            };
            config.docs = DocsConfig::parse(docs)?;
        }
        if let Some(output) = table.get("output") {
            let Some(output) = output.as_table() else {
                bail!("gloss.toml: [output] must be a table");
            };
            config.output = OutputConfig::parse(output)?;
        }
        if let Some(pack) = table.get("pack") {
            let Some(pack) = pack.as_table() else {
                bail!("gloss.toml: [pack] must be a table");
            };
            config.pack = PackConfig::parse(pack)?;
        }
        if let Some(api) = table.get("api") {
            let api: gloss_api::ApiConfig =
                api.clone().try_into().map_err(|error| anyhow::anyhow!("gloss.toml: [api]: {error}"))?;
            api.folder().map_err(|error| anyhow::anyhow!("gloss.toml: {error}"))?;
            config.api = api;
        }
        if let Some(dts) = table.get("dts") {
            let dts: gloss_dts::DtsConfig =
                dts.clone().try_into().map_err(|error| anyhow::anyhow!("gloss.toml: [dts]: {error}"))?;
            config.dts = Some(dts);
        }
        Ok(config)
    }
}

impl DocsConfig {
    fn parse(table: &toml::Table) -> anyhow::Result<DocsConfig> {
        let mut docs = DocsConfig::default();
        match table.get("mode") {
            None => {}
            Some(toml::Value::String(mode)) => {
                docs.mode = match mode.as_str() {
                    "inline" => DocsMode::Inline,
                    "split" => DocsMode::Split,
                    _ => bail!("gloss.toml: [docs] mode must be \"inline\" or \"split\", not \"{mode}\""),
                }
            }
            Some(_) => bail!("gloss.toml: [docs] mode must be \"inline\" or \"split\""),
        }
        match table.get("api") {
            None => {}
            Some(toml::Value::String(api)) => docs.api = docs_folder(api)?,
            Some(_) => bail!("gloss.toml: [docs] api must be a folder, such as \"docs/api\""),
        }
        match table.get("guides") {
            None => {}
            Some(toml::Value::String(guides)) => {
                let folder = docs_folder(guides).map_err(|_| {
                    anyhow::anyhow!(
                        "gloss.toml: [docs] guides must be a folder inside the project, such as \"docs/guide\", not \"{guides}\""
                    )
                })?;
                docs.guides = Some(folder);
            }
            Some(_) => bail!("gloss.toml: [docs] guides must be a folder, such as \"docs/guide\""),
        }
        let known = ["mode", "api", "guides"];
        for key in table.keys() {
            if !known.contains(&key.as_str()) {
                eprintln!("{}", unknown_key(key, "docs", &known));
            }
        }
        Ok(docs)
    }
}

/// `[docs] api` with `/` separators, no leading `./` or trailing `/`; it must be in the project.
fn docs_folder(api: &str) -> anyhow::Result<String> {
    let normalized = api.trim().replace('\\', "/");
    let folder = normalized.trim_start_matches("./").trim_end_matches('/');
    let inside = !folder.is_empty()
        && folder != "."
        && !folder.starts_with('/')
        && !folder.contains(':')
        && folder.split('/').all(|part| part != "..");
    if !inside {
        bail!("gloss.toml: [docs] api must be a folder inside the project, such as \"docs/api\", not \"{api}\"");
    }
    Ok(folder.to_owned())
}

/// The warning for a gloss.toml key gloss doesn't read, with the known key it most likely means.
fn unknown_key(key: &str, table: &str, known: &[&str]) -> String {
    let mut warning = format!("warning: gloss.toml: unknown key `{key}` in [{table}] is ignored");
    if let Some(guess) = gloss_check::suggest(key, known) {
        warning.push_str(&format!("; did you mean `{guess}`?"));
    }
    warning
}

fn string_list(table: &toml::Table, key: &str) -> anyhow::Result<Vec<String>> {
    match table.get(key) {
        None => Ok(Vec::new()),
        Some(toml::Value::Array(values)) => values
            .iter()
            .map(|value| match value {
                toml::Value::String(text) => Ok(text.clone()),
                _ => bail!("gloss.toml: [package] {key} must be a list of names"),
            })
            .collect(),
        Some(_) => bail!("gloss.toml: [package] {key} must be a list of names"),
    }
}

fn matches(package: &Package, name: &str) -> bool {
    package.name.eq_ignore_ascii_case(name) || package.short_name().eq_ignore_ascii_case(name)
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

/// Applies `--package`, then `[package]` include, exclude and entry.
fn select(
    found: Vec<Package>,
    wanted: &[String],
    config: &Config,
    root: &Path,
) -> anyhow::Result<Vec<Package>> {
    if found.is_empty() {
        bail!(
            "no Luau package found in {}\n  help: gloss looks for pesde.toml, wally.toml, a Rojo project or src/init.luau; \
             set [package] entry in gloss.toml to point at the module to document",
            root.display()
        );
    }
    let names = || found.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ");
    if !wanted.is_empty() {
        for name in wanted {
            if !found.iter().any(|package| matches(package, name)) {
                let known = found.iter().flat_map(|package| [package.name.as_str(), package.short_name()]);
                let help = gloss_check::suggest(name, known)
                    .map(|guess| format!("\n  help: did you mean `{guess}`?"))
                    .unwrap_or_default();
                bail!("no package named `{name}`; found: {}{help}", names());
            }
        }
        return Ok(found
            .into_iter()
            .filter(|package| wanted.iter().any(|name| matches(package, name)))
            .collect());
    }
    let mut selected: Vec<Package> = found
        .iter()
        .filter(|package| {
            config.include.is_empty() || config.include.iter().any(|name| matches(package, name))
        })
        .filter(|package| !config.exclude.iter().any(|name| matches(package, name)))
        .filter(|package| match &config.entry {
            Some(entry) => relative(root, &package.entry) == entry.trim_start_matches("./"),
            None => true,
        })
        .cloned()
        .collect();
    if selected.is_empty() {
        bail!("[package] in gloss.toml leaves no packages to check; found: {}", names());
    }
    selected.sort_by_key(|package| package.entry.clone());
    Ok(selected)
}
