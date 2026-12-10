//! `gloss init`: writes a starter `gloss.toml`.

use std::fmt::Write as _;
use std::path::PathBuf;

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
fn docs_table(out: &mut String, root: &std::path::Path, packages: &[gloss_resolve::Package]) {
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
    out.push_str("# gloss.toml: settings for `gloss check` and `gloss build`.\n");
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

    docs_table(&mut out, &root, &project.packages);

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

    let guides = GUIDE_DIRS.iter().find(|dir| root.join(dir).is_dir());
    out.push_str("\n# Check the Luau code blocks in your guides. `example = \"names\"` above checks\n");
    out.push_str("# that `Package.Member` references exist; \"typecheck\" also runs luau-lsp.\n");
    match guides {
        Some(dir) => {
            let _ = writeln!(out, "[example]\nguides = [\"{dir}/**/*.md\"]");
        }
        None => out.push_str("# [example]\n# guides = [\"docs/**/*.md\"]\n"),
    }

    std::fs::write(&path, out).with_context(|| format!("writing {}", path.display()))?;
    println!("wrote {}", path.display());
    println!("next: run `gloss check`");
    Ok(0)
}
