//! The `example` check: fenced Luau blocks in guides, checked against the package's exports
//! (`names`) or type-checked with `luau-lsp analyze` in a generated Roblox place (`typecheck`).
//! [`probe()`] type-checks one generated module in the same place, for `gloss-probe`.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod analyze;
mod api;
mod config;
mod defs;
mod error;
mod lex;
mod markdown;
mod overlay;
mod paths;
mod place;
mod prelude;
mod probe;
mod requires;
mod results;
mod scan;
mod shape;
mod sourcemap;
mod tools;
mod typecheck;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use globset::{GlobBuilder, GlobSetBuilder};
use gloss_check::{CONFIG_FILE, Diagnostic, ExampleMode, Level, Rule, suggest};
use ignore::WalkBuilder;

pub use analyze::{GnuDiagnostic, parse_gnu};
pub use api::ApiIndex;
pub use config::{ExampleConfig, Solver, SourcemapMode, SourcemapSource};
pub use error::ExampleError;
pub use probe::{PROBE_PATH, ProbeModule, ProbeOutput, probe};

use markdown::Block;

/// What one run of the `example` check found.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ExampleReport {
    /// Findings and setup warnings, sorted by file and line.
    pub diagnostics: Vec<Diagnostic>,
    /// Markdown files read.
    pub guides: usize,
    /// `lua` and `luau` blocks found.
    pub blocks: usize,
    /// Blocks checked: all but the `no-check` ones.
    pub checked: usize,
    /// Blocks marked `no-check`.
    pub skipped: usize,
    /// Checked blocks with at least one error or unknown member.
    pub failing: usize,
    /// Type and syntax errors reported, unmet expectations included.
    pub errors: usize,
    /// Errors that `fails` blocks and `--! error` lines expected.
    pub expected_errors: usize,
    /// `fails` blocks and `--! error` lines that produced no error.
    pub unmet_expectations: usize,
    /// Errors the guides' conventions explain (elided fields, placeholder requires).
    pub waived: usize,
    /// luau-lsp lints in the blocks (reported only with `lints = true`).
    pub lints: usize,
    /// `Alias.Member` references the names pass checked.
    pub references: usize,
    /// Of those, references to members the package does not export.
    pub unknown_members: usize,
    /// DataModel paths that were required but defined by nothing, checked as `any`.
    pub stubbed: Vec<String>,
    /// luau-lsp diagnostics outside the blocks (in the package's own source), ignored.
    pub stray: usize,
    /// How the sourcemap was built, when the type check ran.
    pub sourcemap: Option<SourcemapSource>,
    /// The luau-lsp binary used.
    pub luau_lsp: Option<PathBuf>,
    /// The generated workspace, when `keep = true`.
    pub work_dir: Option<PathBuf>,
    /// `[ERROR]` lines luau-lsp logged, which mean its results may be incomplete.
    pub tool_errors: Vec<String>,
    /// Wall time of the whole check.
    pub elapsed: Duration,
    /// Wall time of `luau-lsp analyze`.
    pub analyze_elapsed: Duration,
}

/// Runs the `example` check in `mode` on the project at `project_root`.
/// Problems in the guides are diagnostics; an error means the check could not run.
pub fn run(
    project_root: &Path,
    config: &ExampleConfig,
    mode: ExampleMode,
    api: &ApiIndex,
) -> Result<ExampleReport, ExampleError> {
    let started = Instant::now();
    let typecheck = match mode {
        ExampleMode::Off => {
            return Ok(ExampleReport {
                elapsed: started.elapsed(),
                ..ExampleReport::default()
            });
        }
        ExampleMode::Run => return Err(ExampleError::RunNotImplemented),
        ExampleMode::Names => false,
        ExampleMode::Typecheck => true,
    };
    let mut report = on_large_stack(|| check(project_root, config, typecheck, api))?;
    report.elapsed = started.elapsed();
    Ok(report)
}

/// Runs `f` on a thread with a large stack, since the parser recurses on user input.
pub(crate) fn on_large_stack<T: Send>(
    f: impl FnOnce() -> Result<T, ExampleError> + Send,
) -> Result<T, ExampleError> {
    const STACK: usize = 256 * 1024 * 1024;
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new()
            .name("gloss-example".to_owned())
            .stack_size(STACK)
            .spawn_scoped(scope, f)
            .map_err(|e| ExampleError::Internal {
                message: format!("could not start a thread: {e}"),
            })?;
        thread.join().unwrap_or_else(|_| {
            Err(ExampleError::Internal {
                message: "the check panicked".to_owned(),
            })
        })
    })
}

fn check(
    root: &Path,
    config: &ExampleConfig,
    typecheck: bool,
    api: &ApiIndex,
) -> Result<ExampleReport, ExampleError> {
    let mut report = ExampleReport::default();
    let guides = find_guides(root, &config.guides)?;
    report.guides = guides.len();
    if guides.is_empty() {
        report.diagnostics.push(
            Diagnostic::new(
                Rule::Example,
                CONFIG_FILE,
                0,
                format!(
                    "[example] guides = {:?} matches no Markdown files",
                    config.guides
                ),
            )
            .with_level(Level::Warn)
            .with_help("patterns are relative to the project root; `**` crosses directories"),
        );
    }
    let mut blocks = Vec::new();
    for path in &guides {
        let text = fs::read(path).map_err(|e| ExampleError::io(path, e))?;
        let text = String::from_utf8_lossy(&text);
        blocks.extend(markdown::extract(&paths::relative(root, path), &text));
    }
    if let Some(setting) = &config.overlay {
        let path = paths::resolve(root, setting);
        let overlay = overlay::load(&path, paths::relative(root, &path))?;
        report.diagnostics.extend(overlay.apply(&mut blocks));
    }
    report.diagnostics.extend(annotation_warnings(&blocks));
    report.blocks = blocks.len();
    report.skipped = blocks.iter().filter(|b| b.info.no_check).count();
    report.checked = report.blocks - report.skipped;

    let names = api::check(&blocks, api);
    report.references = names.references;
    report.unknown_members = names.diagnostics.len();
    report.diagnostics.extend(names.diagnostics);
    let mut failing = names.failing;

    // Nothing to type-check needs no tools.
    if typecheck && report.checked > 0 {
        let checked = typecheck::typecheck(root, config, &blocks)?;
        let settled = results::settle(&blocks, &checked.checked, checked.findings, config.lints);
        report.diagnostics.extend(checked.warnings);
        report.diagnostics.extend(settled.diagnostics);
        report.errors = settled.errors;
        report.expected_errors = settled.expected;
        report.unmet_expectations = settled.unmet;
        report.lints = settled.lints;
        report.waived = checked.waived;
        report.stray = checked.stray;
        report.stubbed = checked.stubbed;
        report.sourcemap = checked.sourcemap;
        report.luau_lsp = checked.luau_lsp;
        report.work_dir = checked.work_dir;
        report.tool_errors = checked.tool_errors;
        report.analyze_elapsed = checked.analyze_elapsed;
        failing.extend(settled.failing);
    }
    report.failing = failing.len();
    report.diagnostics.sort_by(|a, b| {
        (
            a.file.as_str(),
            a.line,
            a.column,
            a.rule,
            a.message.as_str(),
        )
            .cmp(&(
                b.file.as_str(),
                b.line,
                b.column,
                b.rule,
                b.message.as_str(),
            ))
    });
    Ok(report)
}

/// The files `patterns` match, sorted, skipping `.gitignore`d files and hidden directories.
fn find_guides(root: &Path, patterns: &[String]) -> Result<Vec<PathBuf>, ExampleError> {
    let mut set = GlobSetBuilder::new();
    let mut bases = BTreeSet::new();
    for pattern in patterns {
        let normalized = pattern.replace('\\', "/");
        let normalized = normalized.trim_start_matches("./");
        let glob = GlobBuilder::new(normalized)
            .literal_separator(true)
            .build()
            .map_err(|e| {
                ExampleError::config(format!("guides: invalid pattern \"{pattern}\": {e}"), None)
            })?;
        set.add(glob);
        bases.insert(literal_base(normalized));
    }
    let set = set
        .build()
        .map_err(|e| ExampleError::config(format!("guides: {e}"), None))?;
    let mut found = BTreeSet::new();
    for base in bases {
        let dir = root.join(&base);
        if !dir.is_dir() {
            continue;
        }
        for entry in WalkBuilder::new(&dir).build().flatten() {
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            if set.is_match(paths::relative(root, entry.path())) {
                found.insert(entry.path().to_path_buf());
            }
        }
    }
    Ok(found.into_iter().collect())
}

/// The directories of `pattern` before its first wildcard: where to start walking.
fn literal_base(pattern: &str) -> String {
    let segments: Vec<&str> = pattern.split('/').collect();
    let dirs = &segments[..segments.len().saturating_sub(1)];
    dirs.iter()
        .take_while(|s| !s.contains(['*', '?', '[', '{']))
        .copied()
        .collect::<Vec<_>>()
        .join("/")
}

/// Warnings for info-string words gloss does not understand and invalid `path=` values.
fn annotation_warnings(blocks: &[Block]) -> Vec<Diagnostic> {
    let mut warnings = Vec::new();
    for block in blocks {
        for word in &block.info.unknown {
            let mut warning = Diagnostic::new(
                Rule::Example,
                block.md.clone(),
                block.fence_line,
                format!("unknown code block attribute `{word}`"),
            )
            .with_level(Level::Warn);
            let known = [
                "no-check",
                "fails",
                "path=",
                "class=ModuleScript",
                "class=Script",
                "class=LocalScript",
            ];
            if let Some(similar) = suggest(word, known) {
                warning = warning.with_help(format!("did you mean `{similar}`?"));
            }
            warnings.push(warning);
        }
        if let Some(path) = &block.info.path
            && place::path_attribute(path, None).is_none()
        {
            warnings.push(
                Diagnostic::new(
                    Rule::Example,
                    block.md.clone(),
                    block.fence_line,
                    format!("`path={path}` is not a DataModel path"),
                )
                .with_level(Level::Warn)
                .with_help("write it like `path=ReplicatedStorage/Shared/Module`"),
            );
        }
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_bases() {
        assert_eq!(literal_base("docs/guide/**/*.md"), "docs/guide");
        assert_eq!(literal_base("docgen/guides/*.md"), "docgen/guides");
        assert_eq!(literal_base("README.md"), "");
        assert_eq!(literal_base("**/*.md"), "");
    }

    fn project(files: &[(&str, &str)]) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "gloss-example-test-project-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        for (path, text) in files {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        dir
    }

    #[test]
    fn names_mode_reports_unknown_members_at_markdown_lines() {
        let dir = project(&[
            (
                "docs/guide/a.md",
                "# A\n\n```lua\nlocal x = Net.Defne()\n```\n",
            ),
            (
                "docs/guide/deep/b.md",
                "```lua no-check\nNet.Nope()\n```\n\n```lua nochek\nNet.Server()\n```\n",
            ),
            ("docs/other.txt", "```lua\nNet.Nope()\n```\n"),
        ]);
        let config = ExampleConfig {
            guides: vec!["docs/guide/**/*.md".into()],
            ..ExampleConfig::default()
        };
        let mut api = ApiIndex::new();
        api.insert("Net", ["Define", "Server"]);
        let report = run(&dir, &config, ExampleMode::Names, &api).unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(
            (report.guides, report.blocks, report.checked, report.skipped),
            (2, 3, 2, 1)
        );
        assert_eq!(
            (report.references, report.unknown_members, report.failing),
            (2, 1, 1)
        );
        let found: Vec<(String, Rule)> = report
            .diagnostics
            .iter()
            .map(|d| (d.location(), d.rule))
            .collect();
        assert_eq!(
            found,
            [
                ("docs/guide/a.md:4:11".to_owned(), Rule::UnknownMember),
                ("docs/guide/deep/b.md:5".to_owned(), Rule::Example),
            ]
        );
        assert_eq!(report.diagnostics[1].level, Level::Warn);
    }

    #[test]
    fn modes_off_and_run() {
        let config = ExampleConfig::default();
        let api = ApiIndex::new();
        let off = run(Path::new("/nowhere"), &config, ExampleMode::Off, &api).unwrap();
        assert!(off.diagnostics.is_empty() && off.blocks == 0);
        let error = run(Path::new("/nowhere"), &config, ExampleMode::Run, &api).unwrap_err();
        assert!(matches!(error, ExampleError::RunNotImplemented));
        assert!(error.to_string().contains("not implemented"));
    }

    #[test]
    fn config_reads_kebab_case_keys_with_defaults() {
        let config: ExampleConfig = toml::from_str(
            "guides = [\"docs/*.md\"]\nluau-lsp = \"1.70.1\"\nsourcemap = \"native\"\n[mount]\n\"ReplicatedStorage/Packages/X\" = \"default.project.json\"\n",
        )
        .unwrap();
        assert_eq!(config.luau_lsp.as_deref(), Some("1.70.1"));
        assert_eq!(config.sourcemap, SourcemapMode::Native);
        assert!(config.strict && !config.keep && config.solver == Solver::New);
        assert_eq!(config.mount.len(), 1);
        assert!(toml::from_str::<ExampleConfig>("luau_lsp = \"x\"").is_err());
    }
}
