//! `gloss api`: shows, writes or checks each package's API snapshot ([`gloss_api`]), or lists
//! how the API changed since a git ref (`--since`) or a snapshot file (`--against`).

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};
use clap::Args;
use gloss_api::ApiConfig;
use gloss_edit::FileChange;

use crate::changes::{self, plural};
use crate::project::{Built, Project};
use crate::{Target, WriteArgs};

#[derive(Args)]
pub struct ApiArgs {
    #[command(flatten)]
    pub target: Target,
    #[command(flatten)]
    pub write: WriteArgs,
    /// List how the API changed since the snapshots committed at this git ref (a tag, branch
    /// or commit), for writing a changelog; writes nothing
    #[arg(long, value_name = "REF", conflicts_with_all = ["against", "write", "check"])]
    pub since: Option<String>,
    /// List how the API changed since this snapshot file; writes nothing. Needs one package
    #[arg(long, value_name = "FILE", conflicts_with_all = ["write", "check"])]
    pub against: Option<PathBuf>,
}

/// One package's snapshot as the code has it now.
struct Snapshot<'b> {
    built: &'b Built,
    /// Relative to the project root, `/` separators: `api/signet.api`.
    path: String,
    text: String,
}

impl Snapshot<'_> {
    fn short_name(&self) -> &str {
        gloss_api::short_name(&self.built.model.name)
    }
}

pub fn run(args: ApiArgs) -> anyhow::Result<u8> {
    let project = Project::open(&args.target)?;
    let config = &project.config.api;
    let folder = config.folder().map_err(|error| anyhow::anyhow!("gloss.toml: {error}"))?;
    let built = project.build_models();
    let selected = select(&built, config, !args.target.packages.is_empty())?;
    refuse_parse_errors(&selected)?;
    let snapshots: Vec<Snapshot> = selected
        .into_iter()
        .map(|built| Snapshot {
            built,
            path: gloss_api::snapshot_path(&folder, &built.model.name),
            text: gloss_api::render(&built.model),
        })
        .collect();
    refuse_shared_paths(&snapshots)?;

    if let Some(reference) = &args.since {
        // Every snapshot is read before anything is printed, so a missing one fails cleanly.
        let olds = snapshots
            .iter()
            .map(|snapshot| git_show(&project.root, reference, &snapshot.path))
            .collect::<anyhow::Result<Vec<String>>>()?;
        for (index, (snapshot, old)) in snapshots.iter().zip(&olds).enumerate() {
            print_changes(snapshot, old, &format!("since {reference}"), args.write.quiet, index > 0);
        }
        return Ok(0);
    }
    if let Some(file) = &args.against {
        let [snapshot] = snapshots.as_slice() else {
            bail!(
                "--against compares one package's snapshot, and {} are selected; pick one with -p",
                plural(snapshots.len(), "package")
            );
        };
        let old = match std::fs::read_to_string(file) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                bail!("no API snapshot at {}: the file does not exist", file.display())
            }
            Err(error) => return Err(error).with_context(|| format!("reading {}", file.display())),
        };
        print_changes(snapshot, &old, &format!("against {}", file.display()), args.write.quiet, false);
        return Ok(0);
    }
    update(&project, &snapshots, &args.write)
}

/// Shows or writes the snapshots that differ from disk, with a summary line per package.
fn update(project: &Project, snapshots: &[Snapshot], args: &WriteArgs) -> anyhow::Result<u8> {
    let mut files = Vec::new();
    let mut reports = Vec::new();
    for snapshot in snapshots {
        let full = project.root.join(&snapshot.path);
        let before = match std::fs::read_to_string(&full) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error).with_context(|| format!("reading {}", snapshot.path)),
        };
        // A CRLF checkout keeps its line endings: only a real change shows.
        let after = match &before {
            Some(before) if before.contains("\r\n") => snapshot.text.replace('\n', "\r\n"),
            _ => snapshot.text.clone(),
        };
        if before.as_deref() == Some(after.as_str()) {
            continue;
        }
        let new = gloss_api::parse(&after);
        let report = match &before {
            None => {
                let entries = if new.len() == 1 { "entry" } else { "entries" };
                format!("{}: new snapshot {}, {} {entries}", snapshot.short_name(), snapshot.path, changes::thousands(new.len()))
            }
            Some(before) => {
                let diff = gloss_api::compare(&gloss_api::parse(before), &new);
                if diff.is_empty() {
                    format!("{}: no names changed; only the file's other lines differ", snapshot.short_name())
                } else {
                    format!("{}: {}", snapshot.short_name(), diff.summary())
                }
            }
        };
        files.push(FileChange { path: snapshot.path.clone(), before, after, removed: false });
        reports.push(report);
    }
    let verb = if files.iter().all(|file| file.before.is_none()) { "write" } else { "update" };
    let what = match files.len() {
        1 => format!("{verb} the API snapshot"),
        _ => format!("{verb} the API snapshots"),
    };
    let code = changes::finish_resolved(&project.root, &files, args, &what)?;
    for report in reports {
        eprintln!("{report}");
    }
    Ok(code)
}

/// Prints how snapshot text `old` differs from the current API; `quiet` keeps only the summary.
fn print_changes(snapshot: &Snapshot, old: &str, compared: &str, quiet: bool, gap: bool) {
    let diff = gloss_api::compare(&gloss_api::parse(old), &gloss_api::parse(&snapshot.text));
    if gap && !quiet {
        println!();
    }
    println!("{} {compared}: {}", snapshot.short_name(), diff.summary());
    if !quiet && !diff.is_empty() {
        println!();
        print!("{}", diff.listing());
    }
}

/// The text of the snapshot at `path` in the commit `reference`.
fn git_show(root: &Path, reference: &str, path: &str) -> anyhow::Result<String> {
    let output = Command::new("git")
        .arg("show")
        .arg(format!("{reference}:./{path}"))
        .current_dir(root)
        .output()
        .context("running git (--since needs git on the PATH)")?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        let message = message.trim();
        bail!("no API snapshot {path} at {reference}: {}", message.strip_prefix("fatal: ").unwrap_or(message));
    }
    String::from_utf8(output.stdout).with_context(|| format!("{path} at {reference} is not UTF-8"))
}

/// The packages that get a snapshot: those `[api] packages` names, else every selected one.
/// `narrowed` (set by `-p`) excuses names in `[api] packages` that aren't selected.
fn select<'b>(built: &'b [Built], config: &ApiConfig, narrowed: bool) -> anyhow::Result<Vec<&'b Built>> {
    if config.packages.is_empty() {
        return Ok(built.iter().collect());
    }
    let named = |built: &Built, name: &str| {
        built.model.name.eq_ignore_ascii_case(name) || gloss_api::short_name(&built.model.name).eq_ignore_ascii_case(name)
    };
    let names = || built.iter().map(|b| b.model.name.as_str()).collect::<Vec<_>>().join(", ");
    if !narrowed
        && let Some(name) = config.packages.iter().find(|name| !built.iter().any(|b| named(b, name)))
    {
        bail!("gloss.toml: [api] packages lists `{name}`, and there is no package by that name; found: {}", names());
    }
    let selected: Vec<&Built> = built.iter().filter(|b| config.packages.iter().any(|name| named(b, name))).collect();
    if selected.is_empty() {
        bail!(
            "no package to snapshot: [api] packages in gloss.toml lists {}, and -p selects none of them",
            config.packages.join(", ")
        );
    }
    Ok(selected)
}

/// Fails when a file doesn't parse: its names would drop out of the snapshot.
fn refuse_parse_errors(selected: &[&Built]) -> anyhow::Result<()> {
    let notes: Vec<String> = selected
        .iter()
        .flat_map(|built| &built.model.parse_errors)
        .map(|note| format!("  {}:{}: {}", note.file, note.line, note.message))
        .collect();
    if !notes.is_empty() {
        bail!(
            "these files do not parse, so the API snapshot would leave out what they declare:\n{}",
            notes.join("\n")
        );
    }
    Ok(())
}

/// Fails when two packages would write the same snapshot file.
fn refuse_shared_paths(snapshots: &[Snapshot]) -> anyhow::Result<()> {
    for (index, snapshot) in snapshots.iter().enumerate() {
        if let Some(other) = snapshots[..index].iter().find(|other| other.path == snapshot.path) {
            bail!(
                "packages `{}` ({}) and `{}` ({}) would both write {}; set `entry` under [package] or `packages` \
                 under [api] in gloss.toml so that only one of them gets a snapshot",
                other.built.model.name,
                other.built.model.entry,
                snapshot.built.model.name,
                snapshot.built.model.entry,
                snapshot.path
            );
        }
    }
    Ok(())
}
