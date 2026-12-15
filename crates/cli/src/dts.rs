//! `gloss dts`: writes the doc comments of roblox-ts declarations from the Luau docs ([dts] in
//! gloss.toml), and the `dts-*` findings `gloss check` reports. Only comments and line breaks
//! change: a file whose tokens would change is not written.

use anyhow::{Context as _, bail};
use clap::Args;
use gloss_check::{Diagnostic, Rule};
use gloss_dts::parse::DtsFile;
use gloss_dts::{DtsConfig, Outcome, PackageConfig};
use gloss_edit::Changes;
use gloss_model::PackageModel;

use crate::changes::{self, plural};
use crate::project::{Built, Project};
use crate::{Target, WriteArgs};

#[derive(Args)]
pub struct DtsArgs {
    #[command(flatten)]
    pub target: Target,
    #[command(flatten)]
    pub write: WriteArgs,
}

const HELP: &str = "add a [dts] table to gloss.toml that lists the declaration files, such as:\n\n  \
    [[dts.packages]]\n  \
    files = [\"types/index.d.ts\"]";

pub fn run(args: DtsArgs) -> anyhow::Result<u8> {
    let project = Project::open(&args.target)?;
    let Some(config) = &project.config.dts else {
        bail!("gloss.toml has no [dts] table, so there are no declarations to check\n  help: {HELP}");
    };
    let built = project.build_models();
    let outcome = check_all(&project, config, &built, &args.target)?;

    let mut changes = Changes::new(&project.root);
    let count = outcome.comments;
    for (path, edit) in outcome.edits {
        changes.edit(&path, edit);
    }
    let files = changes.resolve()?;
    for file in &files {
        let Some(before) = &file.before else { continue };
        if let Err(error) = gloss_dts::guard::same_tokens(before, &file.after) {
            bail!("{}: {error}, so nothing was written; this is a bug in `gloss dts`", file.path);
        }
    }
    let code = changes::finish_resolved(&project.root, &files, &args.write, &format!("write {}", plural(count, "doc comment")))?;

    if !outcome.skipped.is_empty() {
        eprintln!(
            "skipped {} on declarations that share their line with code before them; move each to a \
             line of its own:",
            plural(outcome.skipped.len(), "comment")
        );
        for (path, line, decl) in outcome.skipped.iter().take(20) {
            eprintln!("  {path}:{line} `{decl}`");
        }
        if outcome.skipped.len() > 20 {
            eprintln!("  and {} more", outcome.skipped.len() - 20);
        }
    }
    let names = outcome
        .diagnostics
        .into_iter()
        .filter(|diagnostic| diagnostic.rule != Rule::DtsDocs)
        .filter_map(|diagnostic| project.config.check.apply(diagnostic))
        .count();
    if names == 0 {
        eprintln!("declaration names and parameters match the Luau API");
    } else {
        eprintln!("{} in declaration names and parameters; run `gloss check` to see them", plural(names, "finding"));
    }
    Ok(code)
}

/// The `dts-*` findings for `gloss check`; none without [dts].
pub fn diagnostics(project: &Project, built: &[Built], target: &Target) -> anyhow::Result<Vec<Diagnostic>> {
    match &project.config.dts {
        Some(config) => Ok(check_all(project, config, built, target)?.diagnostics),
        None => Ok(Vec::new()),
    }
}

/// Every configured package that is selected, checked against its declarations.
fn check_all(project: &Project, config: &DtsConfig, built: &[Built], target: &Target) -> anyhow::Result<Outcome> {
    let others = left_out(project, built, target)?;
    let mut models: Vec<&PackageModel> = built.iter().map(|built| &built.model).collect();
    models.extend(&others);
    let links = crate::emit::hover_links(project, &models, "links in doc comments");
    let loose = project.config.probe.as_ref().map(|probe| probe.summaries.as_slice()).unwrap_or_default();
    let mut total = Outcome::default();
    for package in &config.packages {
        let Some(built) = package_of(project, package, built)? else { continue };
        let files = read_files(project, package)?;
        let summary = |id: Option<&str>, text: &str| links.summary(&built.model.name, id, text);
        let input = gloss_dts::Input {
            model: &built.model,
            config: package,
            mode: config.docs,
            files: &files,
            summary: &summary,
            loose,
        };
        let outcome = gloss_dts::check(&input);
        total.diagnostics.extend(outcome.diagnostics);
        total.edits.extend(outcome.edits);
        total.comments += outcome.comments;
        total.skipped.extend(outcome.skipped);
    }
    Ok(total)
}

/// Models of the packages `--package` left out, for links into them: comments come out as in a
/// full run. None without a site to link to.
fn left_out(project: &Project, built: &[Built], target: &Target) -> anyhow::Result<Vec<PackageModel>> {
    if target.packages.is_empty() || !crate::emit::links_to_site(project) {
        return Ok(Vec::new());
    }
    let full = Project::open(&Target { packages: Vec::new(), ..target.clone() })?;
    let overlay = gloss_resolve::Overlay::new();
    let others = full.packages.iter().filter(|package| !built.iter().any(|built| built.package.name == package.name));
    let models = others.map(|package| {
        let surface = gloss_resolve::surface_with(package, &overlay);
        let files = full.docs_files_with(package, &overlay);
        gloss_model::build_with_docs(&full.root, package, &surface, &files)
    });
    Ok(models.collect())
}

/// The built package a [dts] entry names, or `None` when it was not selected with `--package`.
fn package_of<'b>(project: &Project, package: &PackageConfig, built: &'b [Built]) -> anyhow::Result<Option<&'b Built>> {
    let Some(name) = &package.package else {
        return match built {
            [only] => Ok(Some(only)),
            _ => bail!("gloss.toml: [dts]: each [[dts.packages]] entry needs `package` when the project has more than one"),
        };
    };
    let named = |package: &gloss_resolve::Package| {
        package.name.eq_ignore_ascii_case(name) || package.short_name().eq_ignore_ascii_case(name)
    };
    if let Some(found) = built.iter().find(|built| named(&built.package)) {
        return Ok(Some(found));
    }
    // Not selected with `--package`, or not a package at all.
    let all = gloss_resolve::load(&project.root).packages;
    if all.iter().any(named) {
        return Ok(None);
    }
    let known: Vec<&str> = all.iter().map(|package| package.name.as_str()).collect();
    bail!("gloss.toml: [dts]: no package named `{name}`; found: {}", known.join(", "))
}

fn read_files(project: &Project, package: &PackageConfig) -> anyhow::Result<Vec<DtsFile>> {
    let mut files = Vec::new();
    for path in &package.files {
        let path = path.replace('\\', "/");
        let text = std::fs::read_to_string(project.root.join(&path))
            .with_context(|| format!("gloss.toml: [dts]: reading {path}"))?;
        let file = gloss_dts::parse::parse(&path, &text)
            .map_err(|error| anyhow::anyhow!("{path}:{}: {}", error.line, error.message))?;
        files.push(file);
    }
    Ok(files)
}
