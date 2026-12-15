//! `gloss init`: writes a starter `gloss.toml`, with a docs site set up from `moonwave.toml`
//! when the project has one.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::Args;
use gloss_check::RULES;

use crate::project::CONFIG_FILE;

#[derive(Args)]
pub struct InitArgs {
    /// Project directory [default: current directory]
    path: Option<PathBuf>,
    /// Overwrite an existing gloss.toml
    #[arg(long)]
    force: bool,
}

/// Folders that usually hold guides, in the order they are suggested.
const GUIDE_DIRS: &[&str] = &["docs/guide", "docs/guides", "docgen/guides", "docs"];

/// Writes the `[docs]` table: split mode when the source has no doc comments, else inline.
/// Returns the guides folder it names, if any.
fn docs_table(out: &mut String, root: &std::path::Path, packages: &[gloss_resolve::Package]) -> Option<&'static str> {
    let documented = documented_in_source(root, packages);
    out.push_str("\n[docs]\n");
    out.push_str("# Where the long form of the docs lives. \"inline\": doc comments in the source.\n");
    out.push_str("# \"split\": a one-line `---` summary in the source, the rest in Markdown files\n");
    out.push_str("# under `api`, which `gloss sync` keeps in step with the code.\n");
    if documented == 0 {
        out.push_str("# No doc comments were found, so docs start in the docs folder.\n");
        out.push_str("mode = \"split\"\n");
    } else {
        let _ = writeln!(
            out,
            "# {documented} symbol{} {} doc comments, so docs stay in the source;\n\
             # `gloss eject --all` moves the long ones into the docs folder.",
            if documented == 1 { "" } else { "s" },
            if documented == 1 { "has" } else { "have" },
        );
        out.push_str("mode = \"inline\"\n");
    }
    out.push_str("# api = \"docs/api\"\n");
    // In split mode the docs folder must not be inside the guides folder.
    let guides = GUIDE_DIRS
        .iter()
        .copied()
        .find(|dir| root.join(dir).is_dir() && (documented > 0 || !"docs/api".starts_with(&format!("{dir}/"))));
    out.push_str("# The folder of Markdown guides the docs site shows.\n");
    match guides {
        Some(dir) => {
            let _ = writeln!(out, "guides = \"{dir}\"");
        }
        None => out.push_str("# guides = \"docs/guide\"\n"),
    }
    guides
}

/// How many items of `packages` have a doc comment in the source.
fn documented_in_source(root: &std::path::Path, packages: &[gloss_resolve::Package]) -> usize {
    packages
        .iter()
        .map(|package| {
            let surface = gloss_resolve::surface(package);
            let model = gloss_model::build(root, package, &surface);
            model
                .items
                .values()
                .filter(|item| {
                    item.summary_comment.is_some()
                        || item.doc.as_ref().is_some_and(|doc| doc.form != gloss_model::DocForm::Entry)
                })
                .count()
        })
        .sum()
}

pub fn run(args: InitArgs) -> anyhow::Result<u8> {
    let root = match &args.path {
        Some(path) => std::path::absolute(path)?,
        None => std::env::current_dir()?,
    };
    let path = root.join(CONFIG_FILE);
    if path.exists() && !args.force {
        bail!("{} already exists; use --force to overwrite it", path.display());
    }
    let project = gloss_resolve::load(&root);

    let mut out = String::new();
    out.push_str("# gloss.toml: settings for `gloss check`, `gloss emit` and the other commands.\n");
    out.push_str("# Every setting is optional. Commented lines show the defaults.\n\n");

    out.push_str("[package]\n");
    if project.packages.is_empty() {
        out.push_str("# No package was detected. Point gloss at the module to document:\n");
        out.push_str("# entry = \"src/init.luau\"\n");
    } else {
        out.push_str("# Packages found in this repository:\n");
        let width = project.packages.iter().map(|p| p.name.len()).max().unwrap_or(0);
        for package in &project.packages {
            let entry = package
                .entry
                .strip_prefix(&root)
                .unwrap_or(&package.entry)
                .to_string_lossy()
                .replace('\\', "/");
            let mut manifests: Vec<String> = package
                .sources
                .iter()
                .map(|source| {
                    source
                        .manifest
                        .strip_prefix(&root)
                        .unwrap_or(&source.manifest)
                        .to_string_lossy()
                        .replace('\\', "/")
                })
                .collect();
            manifests.dedup();
            let _ = writeln!(out, "#   {:<width$}  {entry}  ({})", package.name, manifests.join(", "));
        }
        out.push_str("# Check only some of them, by full or short name:\n");
        out.push_str("# include = [\"name\"]\n# exclude = [\"name\"]\n");
    }

    let guides = docs_table(&mut out, &root, &project.packages);

    out.push_str("\n[check]\n");
    out.push_str("# Each check is \"allow\", \"warn\" or \"deny\". The defaults:\n");
    let width = RULES.iter().map(|info| info.id.len() + info.default_level.to_string().len()).max().unwrap_or(0) + 6;
    for info in RULES.iter() {
        let setting = if info.id == "example" {
            "example = \"names\"".to_string()
        } else {
            format!("{} = \"{}\"", info.id, info.default_level)
        };
        let _ = writeln!(out, "# {setting:<width$} # {}", info.summary);
    }
    out.push_str("#\n# Fail when less than this percent of public symbols are documented:\n");
    out.push_str("# coverage = 90\n");
    out.push_str("# Record today's findings so only new ones fail CI: `gloss check --update-baseline`\n");
    out.push_str("# baseline = \"gloss-baseline.json\"\n");

    out.push_str("\n# Check the Luau code blocks in your guides. `example = \"names\"` above checks\n");
    out.push_str("# that `Package.Member` references exist; \"typecheck\" also runs luau-lsp.\n");
    match guides {
        Some(dir) => {
            let _ = writeln!(out, "[example]\nguides = [\"{dir}/**/*.md\"]");
        }
        None => out.push_str("# [example]\n# guides = [\"docs/**/*.md\"]\n"),
    }

    let moonwave = read_moonwave(&root)?;
    site_table(&mut out, &root, &project.packages, moonwave.as_ref());

    std::fs::write(&path, out).with_context(|| format!("writing {}", path.display()))?;
    println!("wrote {}", path.display());
    if moonwave.is_some() {
        println!("set up [output.site] from moonwave.toml");
    }
    println!("next: run `gloss check`, then `gloss serve` to see the docs site");
    Ok(0)
}

/// `moonwave.toml`, when the project has one.
fn read_moonwave(root: &Path) -> anyhow::Result<Option<toml::Table>> {
    let path = root.join("moonwave.toml");
    let Ok(text) = std::fs::read_to_string(&path) else { return Ok(None) };
    let table = text.parse::<toml::Table>().with_context(|| format!("reading {}", path.display()))?;
    Ok(Some(table))
}

/// A TOML string.
fn quote(text: &str) -> String {
    toml::Value::String(text.to_owned()).to_string()
}

/// The string at a dotted path of a TOML table.
fn text_at<'a>(table: &'a toml::Table, path: &str) -> Option<&'a str> {
    let mut parts = path.split('.');
    let mut value = table.get(parts.next()?)?;
    for part in parts {
        value = value.get(part)?;
    }
    value.as_str().map(str::trim).filter(|text| !text.is_empty())
}

/// The web address of the `origin` remote in `.git/config`, as Moonwave reads it.
fn origin_url(root: &Path) -> Option<String> {
    let config = std::fs::read_to_string(root.join(".git/config")).ok()?;
    let mut in_origin = false;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            in_origin = line == "[remote \"origin\"]";
        } else if in_origin && let Some(url) = line.strip_prefix("url").map(str::trim_start).and_then(|rest| rest.strip_prefix('=')) {
            let url = url.trim();
            let url = match url.strip_prefix("git@") {
                Some(rest) => format!("https://{}", rest.replacen(':', "/", 1)),
                None => url.to_owned(),
            };
            return url.starts_with("https://").then_some(url);
        }
    }
    None
}

/// Writes the `[output.site]` table: a docs website for `gloss emit` and `gloss serve`, with
/// what `moonwave.toml` says mapped onto it.
fn site_table(out: &mut String, root: &Path, packages: &[gloss_resolve::Package], moonwave: Option<&toml::Table>) {
    let empty = toml::Table::new();
    let moon = moonwave.unwrap_or(&empty);
    out.push_str("\n# The docs website: `gloss emit` writes it and `gloss serve` previews it. Guides come\n");
    out.push_str("# from [docs] guides, the home page from README.md.\n");
    out.push_str("[output.site]\n");
    out.push_str("dir = \"site\"\n");
    let manifest_title = packages.first().map(|package| {
        let short = package.name.rsplit('/').next().unwrap_or(&package.name);
        let mut chars = short.chars();
        chars.next().map(|first| first.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default()
    });
    if let Some(title) = text_at(moon, "title").map(str::to_owned).or(manifest_title).filter(|title| !title.is_empty()) {
        let _ = writeln!(out, "title = {}", quote(&title));
    }
    if !root.join("site").exists() {
        out.push_str("# Delete the files in `dir` that gloss did not write.\n");
        out.push_str("clean = true\n");
    }

    let repo = text_at(moon, "gitRepoUrl")
        .map(str::to_owned)
        .or_else(|| moonwave.and_then(|_| origin_url(root)))
        .map(|url| url.trim_end_matches('/').trim_end_matches(".git").to_owned());
    match &repo {
        Some(repo) => {
            let branch = text_at(moon, "gitSourceBranch").unwrap_or("master");
            let _ = writeln!(out, "repo = {}", quote(repo));
            let _ = writeln!(out, "edit-url = {}", quote(&format!("{repo}/edit/{branch}/")));
            let _ = writeln!(out, "source-url = {}", quote(&format!("{repo}/blob/{branch}/")));
        }
        None => {
            out.push_str("# The repository, and links to each page's source and each member's code:\n");
            out.push_str("# repo = \"https://github.com/me/mylib\"\n");
            out.push_str("# edit-url = \"https://github.com/me/mylib/edit/main/\"\n");
            out.push_str("# source-url = \"https://github.com/me/mylib/blob/main/\"\n");
        }
    }
    if let Some(url) = text_at(moon, "docusaurus.url") {
        // Moonwave's default base is the repository's name.
        let default_base = repo.as_deref().and_then(|repo| repo.rsplit('/').next()).map(|name| format!("/{name}/"));
        let base = text_at(moon, "docusaurus.baseUrl").or(default_base.as_deref()).unwrap_or("/");
        let site = format!("{}{base}", url.trim_end_matches('/'));
        let _ = writeln!(out, "site = {}", quote(site.trim_end_matches('/')));
    }
    let statics = root.join(".moonwave/static");
    if let Some(favicon) = text_at(moon, "docusaurus.favicon")
        && statics.join(favicon).is_file()
    {
        let _ = writeln!(out, "favicon = {}", quote(&format!(".moonwave/static/{}", favicon.trim_start_matches('/'))));
    }
    if root.join(".moonwave/custom.css").is_file() {
        out.push_str("css = [\".moonwave/custom.css\"]\n");
    }
    if let Some(footer) = moonwave_footer(moon) {
        let _ = writeln!(out, "footer = {}", quote(&footer));
    }
    let nav: Vec<String> = moon
        .get("navbar")
        .and_then(|navbar| navbar.get("items"))
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let label = item.get("label")?.as_str()?;
            let link = item.get("href").or_else(|| item.get("to"))?.as_str()?;
            Some(format!("{{ label = {}, link = {} }}", quote(label), quote(link)))
        })
        .collect();
    if !nav.is_empty() {
        let _ = writeln!(out, "nav = [{}]", nav.join(", "));
    }
    if let Some(order) = moonwave_order(moon) {
        out.push_str(&order);
    }

    let home = moon.get("home");
    let features: Vec<String> = home
        .and_then(|home| home.get("features"))
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|feature| {
            let title = feature.get("title")?.as_str()?;
            let text = feature.get("description").and_then(toml::Value::as_str).unwrap_or("");
            Some(format!("    {{ title = {}, text = {} }},", quote(title), quote(text)))
        })
        .collect();
    let tagline = text_at(moon, "docusaurus.tagline");
    let readme = home.and_then(|home| home.get("includeReadme")).and_then(toml::Value::as_bool).unwrap_or(false);
    if moonwave.is_some() && (tagline.is_some() || !features.is_empty() || !readme) {
        out.push_str("\n[output.site.home]\n");
        if let Some(tagline) = tagline {
            let _ = writeln!(out, "tagline = {}", quote(tagline));
        }
        if !readme {
            out.push_str("# Moonwave shows the README on the home page only with includeReadme.\n");
            out.push_str("readme = false\n");
        }
        if !features.is_empty() {
            let _ = writeln!(out, "features = [\n{}\n]", features.join("\n"));
        }
    }

    let changelog = moon.get("changelog").and_then(toml::Value::as_bool).unwrap_or(true);
    if changelog && root.join("CHANGELOG.md").is_file() {
        out.push_str("\n[output.site.pages]\n");
        out.push_str("\"changelog.md\" = { source = \"CHANGELOG.md\", toc = 2 }\n");
    }
    if moonwave.is_some() && statics.is_dir() {
        out.push_str("\n# Moonwave's static files, served from the site's root.\n");
        out.push_str("[output.site.copy]\n");
        out.push_str("\"site\" = \".moonwave/static\"\n");
    }
}

/// Moonwave's footer: the copyright line, then each group of links.
fn moonwave_footer(moon: &toml::Table) -> Option<String> {
    let footer = moon.get("footer")?;
    let mut lines = Vec::new();
    if let Some(copyright) = footer.get("copyright").and_then(toml::Value::as_str) {
        lines.push(copyright.trim().to_owned());
    }
    for group in footer.get("links").and_then(toml::Value::as_array).into_iter().flatten() {
        let links: Vec<String> = group
            .get("items")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| {
                let label = item.get("label")?.as_str()?;
                let href = item.get("href").or_else(|| item.get("to"))?.as_str()?;
                Some(format!("[{label}]({href})"))
            })
            .collect();
        if links.is_empty() {
            continue;
        }
        match group.get("title").and_then(toml::Value::as_str) {
            Some(title) => lines.push(format!("{title}: {}", links.join(" · "))),
            None => lines.push(links.join(" · ")),
        }
    }
    (!lines.is_empty()).then(|| lines.join("\n\n"))
}

/// Moonwave's `classOrder` as `order` lines. Sections chosen by tag have no equivalent and
/// are left as a comment.
fn moonwave_order(moon: &toml::Table) -> Option<String> {
    let entries = moon.get("classOrder")?.as_array()?;
    let mut items = Vec::new();
    let mut skipped = Vec::new();
    for entry in entries {
        match entry {
            toml::Value::String(name) => items.push(format!("    {},", quote(name))),
            toml::Value::Table(table) => {
                let classes: Vec<String> = table
                    .get("classes")
                    .and_then(toml::Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(toml::Value::as_str)
                    .map(quote)
                    .collect();
                match table.get("section").and_then(toml::Value::as_str) {
                    _ if classes.is_empty() => skipped.extend(table.get("section").and_then(toml::Value::as_str).map(str::to_owned)),
                    Some(section) => {
                        let collapsed = table.get("collapsed").and_then(toml::Value::as_bool).unwrap_or(true);
                        items.push(format!(
                            "    {{ section = {}, collapsed = {collapsed}, classes = [{}] }},",
                            quote(section),
                            classes.join(", ")
                        ));
                    }
                    None => items.extend(classes.into_iter().map(|class| format!("    {class},"))),
                }
            }
            _ => {}
        }
    }
    let mut out = String::new();
    if !skipped.is_empty() {
        let _ = writeln!(out, "# classOrder sections by tag have no equivalent; list their classes: {}", skipped.join(", "));
    }
    if !items.is_empty() {
        let _ = writeln!(out, "order = [\n{}\n]", items.join("\n"));
    }
    (!out.is_empty()).then_some(out)
}
