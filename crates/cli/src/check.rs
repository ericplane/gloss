//! `gloss check`.

use std::path::PathBuf;
use std::time::Instant;

use anyhow::bail;
use clap::{Args, ValueEnum};
use gloss_check::{
    Baseline, CheckConfig, Coverage, Diagnostic, ExampleMode, Format, Level, Report, Rule,
    color_enabled, rules,
};
use gloss_example::ApiIndex;
use gloss_model::PackageModel;

use crate::Target;
use crate::project::{Built, Project};

#[derive(Args)]
pub struct CheckArgs {
    #[command(flatten)]
    target: Target,
    /// Output format
    #[arg(long, value_enum, default_value_t = OutputFormat::Text)]
    format: OutputFormat,
    /// Baseline file [default: `baseline` under [check] in gloss.toml]
    #[arg(long, value_name = "FILE")]
    baseline: Option<PathBuf>,
    /// Record every current finding in the baseline file and exit
    #[arg(long)]
    update_baseline: bool,
    /// Fail on warnings as well as errors
    #[arg(long)]
    deny_warnings: bool,
    /// How to check the guides' code blocks: `names` checks only the names they use, which
    /// needs no luau-lsp [default: `example` under [check] in gloss.toml]
    #[arg(long, value_enum, value_name = "MODE", conflicts_with = "no_examples")]
    examples: Option<ExamplesArg>,
    /// Skip the guide code-block check (the same as --examples off)
    #[arg(long)]
    no_examples: bool,
    /// Run the type probes ([probe] in gloss.toml) and check the docs against the types they
    /// find [default: `probe` under [check] in gloss.toml]
    #[arg(long, conflicts_with = "no_probe")]
    probe: bool,
    /// Skip the type probes, even with `probe = "on"` in gloss.toml. With --examples names or
    /// --no-examples, the check needs no luau-lsp
    #[arg(long)]
    no_probe: bool,
    /// When to use color
    #[arg(long, value_enum, default_value_t = ColorChoice::Auto)]
    color: ColorChoice,
}

/// The modes `--examples` takes: those of `example` in gloss.toml that run.
#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ExamplesArg {
    /// Skip the check
    Off,
    /// Check only the names the code uses (no luau-lsp)
    Names,
    /// Type-check the code with luau-lsp
    Typecheck,
}

impl From<ExamplesArg> for ExampleMode {
    fn from(mode: ExamplesArg) -> ExampleMode {
        match mode {
            ExamplesArg::Off => ExampleMode::Off,
            ExamplesArg::Names => ExampleMode::Names,
            ExamplesArg::Typecheck => ExampleMode::Typecheck,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum OutputFormat {
    Text,
    Json,
    /// GitHub Actions annotations
    Github,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ColorChoice {
    Auto,
    Always,
    Never,
}

impl ColorChoice {
    /// Whether to color stdout; `auto` needs a color terminal that takes ANSI codes.
    pub fn enabled(self) -> bool {
        match self {
            ColorChoice::Auto => color_enabled() && crate::terminal::ansi_stdout(),
            ColorChoice::Always => true,
            ColorChoice::Never => false,
        }
    }
}

pub fn run(args: CheckArgs) -> anyhow::Result<u8> {
    let started = Instant::now();
    let project = Project::open(&args.target)?;
    let mut built = project.build_models();
    let config = &project.config.check;
    let source = |file: &str| std::fs::read_to_string(project.root.join(file)).ok();

    let mut report = Report::new();
    // Type probes first: the probe rules read what they store in the models.
    let mut probe_line = None;
    if !args.no_probe && (args.probe || config.probe) {
        let mut models: Vec<PackageModel> = built.iter_mut().map(|b| std::mem::take(&mut b.model)).collect();
        let probes = crate::probe::run_probes(&project, &mut models);
        for (b, model) in built.iter_mut().zip(models) {
            b.model = model;
        }
        match probes {
            Ok(probes) => {
                eprint!("{}", crate::probe::warnings(&probes));
                probe_line = Some(crate::probe::check_line(&probes));
            }
            Err(error) => {
                let text = error.to_string();
                let (message, help) = match text.split_once("\n  help: ") {
                    Some((message, help)) => (message.to_owned(), Some(help.to_owned())),
                    None => (text, None),
                };
                let mut diagnostic = Diagnostic::new(
                    Rule::ProbeMismatch,
                    crate::project::CONFIG_FILE,
                    0,
                    format!("the type probes could not run: {message}"),
                )
                .with_level(Level::Deny);
                if let Some(help) = help {
                    diagnostic = diagnostic.with_help(help);
                }
                report.push(diagnostic);
            }
        }
    }

    let mut total = Coverage::new();
    let mut per_package = Vec::new();
    let stage = crate::progress::stage("Checking docs");
    for (index, b) in built.iter().enumerate() {
        stage.count(index + 1, built.len());
        for diagnostic in rules::run_with_sources(&b.model, &source) {
            if let Some(diagnostic) = config.apply(diagnostic) {
                report.push(diagnostic);
            }
        }
        let coverage = rules::coverage(&b.model);
        per_package.push((b.package.name.clone(), coverage.documented, coverage.total));
        total.documented += coverage.documented;
        total.total += coverage.total;
        total.undocumented.extend(coverage.undocumented);
    }
    stage.next("Checking links");
    for diagnostic in crate::emit::guide_links(&project, &built) {
        if let Some(diagnostic) = config.apply(diagnostic) {
            report.push(diagnostic);
        }
    }
    if project.config.dts.is_some() {
        stage.next("Checking declarations");
        for diagnostic in crate::dts::diagnostics(&project, &built, &args.target)? {
            if let Some(diagnostic) = config.apply(diagnostic) {
                report.push(diagnostic);
            }
        }
    }

    let example_mode = if args.no_examples {
        ExampleMode::Off
    } else {
        args.examples.map_or(config.example_mode, ExampleMode::from)
    };
    let mut example_line = None;
    if let Some(example) = &project.config.example
        && example_mode != ExampleMode::Off
    {
        stage.next(match example_mode {
            ExampleMode::Typecheck => "Type-checking guide examples with luau-lsp",
            _ => "Checking the names in guide examples",
        });
        let api = api_index(&built);
        match gloss_example::run(&project.root, example, example_mode, &api) {
            Ok(result) => {
                example_line = Some(format!(
                    "examples: {} blocks checked, {} failing, {} skipped ({:.1}s)",
                    result.checked,
                    result.failing,
                    result.skipped,
                    result.elapsed.as_secs_f64()
                ));
                for diagnostic in result.diagnostics {
                    if let Some(diagnostic) = apply_example(config, diagnostic) {
                        report.push(diagnostic);
                    }
                }
            }
            Err(error) => report.push(
                Diagnostic::new(
                    Rule::Example,
                    crate::project::CONFIG_FILE,
                    0,
                    format!("the example check could not run: {error}"),
                )
                .with_level(Level::Deny),
            ),
        }
    }
    drop(stage);
    report.set_coverage(total, config.coverage);

    let baseline_path = args
        .baseline
        .clone()
        .or_else(|| config.baseline.clone())
        .map(|path| project.root.join(path));
    if args.update_baseline {
        let path = baseline_path.unwrap_or_else(|| project.root.join("gloss-baseline.json"));
        let baseline = Baseline::from_diagnostics(report.findings());
        baseline.save(&path)?;
        eprintln!("recorded {} findings in {}", baseline.len(), path.display());
        if config.baseline.is_none() {
            eprintln!(
                "  help: add `baseline = \"{}\"` under [check] in gloss.toml so `gloss check` uses it",
                path.strip_prefix(&project.root).unwrap_or(&path).to_string_lossy().replace('\\', "/")
            );
        }
        return Ok(0);
    }
    if let Some(path) = baseline_path {
        if path.is_file() {
            report.set_baseline(Baseline::load(&path)?);
        } else if args.baseline.is_some() {
            bail!("baseline file {} does not exist", path.display());
        }
    }

    let format = match args.format {
        OutputFormat::Text => Format::Text,
        OutputFormat::Json => Format::Json,
        OutputFormat::Github => Format::Github,
    };
    let rendered = report.render(format, args.color.enabled());
    print!("{rendered}");
    if !rendered.is_empty() && !rendered.ends_with('\n') {
        println!();
    }
    if args.format == OutputFormat::Text {
        if per_package.len() > 1 {
            let width = per_package.iter().map(|(name, ..)| name.len()).max().unwrap_or(0);
            println!("coverage by package:");
            for (name, documented, total) in &per_package {
                let percent = if *total == 0 { 100.0 } else { *documented as f64 * 100.0 / *total as f64 };
                println!("  {name:<width$}  {documented:>4} of {total:<4} ({percent:.1}%)");
            }
        }
        if let Some(line) = example_line {
            println!("{line}");
        }
        if let Some(line) = probe_line {
            println!("{line}");
        }
        if let Some(hint) = fix_hint(&report.diagnostics()) {
            eprintln!("{hint}");
        }
        eprintln!(
            "checked {} package{} in {:.2}s",
            built.len(),
            if built.len() == 1 { "" } else { "s" },
            started.elapsed().as_secs_f64()
        );
    }
    Ok(report.exit_code(args.deny_warnings || config.deny_warnings))
}

/// [`CheckConfig::apply`], except that the example check's setup warnings stay warnings when
/// `example` is `deny`: only real errors in the guides should fail a build.
fn apply_example(config: &CheckConfig, diagnostic: Diagnostic) -> Option<Diagnostic> {
    if diagnostic.rule == Rule::Example && diagnostic.level == Level::Warn {
        if config.level(Rule::Example) == Level::Allow || config.is_ignored(&diagnostic.file) {
            return None;
        }
        if config.level(Rule::Example) == Level::Deny && is_setup_warning(&diagnostic) {
            return Some(diagnostic);
        }
    }
    config.apply(diagnostic)
}

/// The closing hint that says how many `diagnostics` `gloss fix` (or `--suggested`) can fix.
fn fix_hint(diagnostics: &[&Diagnostic]) -> Option<String> {
    let fixes: Vec<_> = diagnostics.iter().filter_map(|diagnostic| diagnostic.fix.as_ref()).collect();
    let safe = fixes.iter().filter(|fix| fix.applicability.is_safe()).count();
    let suggested = fixes.len() - safe;
    let fixable = match (safe, suggested) {
        (0, 0) => return None,
        (0, suggested) => format!("{suggested} of these can be fixed with `gloss fix --suggested`"),
        (safe, 0) => format!("{safe} of these can be fixed with `gloss fix`"),
        (safe, suggested) => {
            format!("{safe} of these can be fixed with `gloss fix`, and {suggested} more with `gloss fix --suggested`")
        }
    };
    Some(format!("help: {fixable} (add --write to apply)"))
}

fn is_setup_warning(diagnostic: &Diagnostic) -> bool {
    let message = diagnostic.message.as_str();
    message.contains("stubbed") || message.contains("overlay") || message.contains("annotation")
}

/// What the names-only pass checks `Alias.Member` against: per package, the root's members and
/// types, plus every container's members when the root is callable (`require(X)(React)`).
fn api_index(built: &[Built]) -> ApiIndex {
    let mut api = ApiIndex::new();
    for b in built {
        let model = &b.model;
        let Some(root) = model.get(&model.root) else { continue };
        let mut names: Vec<String> = model.members(root).map(|item| item.name.clone()).collect();
        names.extend(
            model
                .items
                .values()
                .filter(|item| item.kind.is_type() && item.parent.as_deref() == Some(model.root.as_str()))
                .map(|item| item.name.clone()),
        );
        let callable = model.members(root).any(|item| item.kind == gloss_model::Kind::Callable);
        if callable {
            names.extend(
                model
                    .items
                    .values()
                    .filter(|item| !item.kind.is_type() && item.parent.is_some())
                    .map(|item| item.name.clone()),
            );
        }
        names.sort();
        names.dedup();
        api.insert(model.root.clone(), names);
    }
    api
}
