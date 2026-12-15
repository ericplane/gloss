//! `gloss`: checks and builds docs for Luau packages.

// Route output through `progress`, which clears its line first; must stay above the `mod` lines.
macro_rules! print {
    ($($arg:tt)*) => {
        $crate::progress::out(&::std::format!($($arg)*))
    };
}

macro_rules! println {
    () => {
        $crate::progress::out("\n")
    };
    ($($arg:tt)*) => {
        $crate::progress::out(&::std::format!("{}\n", ::std::format_args!($($arg)*)))
    };
}

macro_rules! eprint {
    ($($arg:tt)*) => {
        $crate::progress::err(&::std::format!($($arg)*))
    };
}

macro_rules! eprintln {
    () => {
        $crate::progress::err("\n")
    };
    ($($arg:tt)*) => {
        $crate::progress::err(&::std::format!("{}\n", ::std::format_args!($($arg)*)))
    };
}

mod api;
mod changes;
mod check;
mod dts;
mod eject;
mod emit;
mod fix;
mod init;
mod pack;
mod probe;
mod progress;
mod project;
mod serve;
mod slim;
mod sync;
mod terminal;
mod verify;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Context;
use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(
    name = "gloss",
    // Without this, usage lines on Windows say `gloss.exe`.
    bin_name = "gloss",
    version,
    about = "Checks and builds docs for Luau packages",
    propagate_version = true
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Report missing, wrong and broken docs
    Check(check::CheckArgs),
    /// Write the docs model
    Build(BuildArgs),
    /// Write the docs site's pages ([output] in gloss.toml)
    Emit(emit::EmitArgs),
    /// Show the types the Luau type checker gives API members ([probe] in gloss.toml)
    Probe(probe::ProbeArgs),
    /// Write a starter gloss.toml for this project
    Init(init::InitArgs),
    /// Delete doc tags that restate the code (dry run unless --write)
    Slim(slim::SlimArgs),
    /// Apply the fixes `gloss check` suggests (dry run unless --write)
    Fix(fix::FixArgs),
    /// Update the docs folder: signature blocks, review markers and stubs (dry run unless --write)
    Sync(sync::SyncArgs),
    /// Move long docs from source comments into the docs folder (dry run unless --write)
    Eject(eject::EjectArgs),
    /// Move docs from the docs folder back into source comments (dry run unless --write)
    Inline(eject::InlineArgs),
    /// Write a copy of each package's source folder with its docs rewritten for publishing
    Pack(pack::PackArgs),
    /// Write or check the API snapshot: every public name with its signature, one per line (dry run unless --write)
    Api(api::ApiArgs),
    /// Serve the [output.site] site on localhost, rebuilding and reloading it as you edit
    Serve(serve::ServeArgs),
    /// Write roblox-ts doc comments from the Luau docs ([dts] in gloss.toml; dry run unless --write)
    Dts(dts::DtsArgs),
}

/// Which project and packages a command works on.
#[derive(Args, Clone, Debug)]
pub struct Target {
    /// Project directory [default: the nearest directory with a gloss.toml or package manifest]
    pub path: Option<PathBuf>,
    /// Only this package, by full or short name (repeatable)
    #[arg(long = "package", short = 'p', value_name = "NAME")]
    pub packages: Vec<String>,
    /// Read settings from this file instead of <project>/gloss.toml. Relative
    /// paths inside it are still relative to the project directory
    #[arg(long, value_name = "FILE")]
    pub config: Option<PathBuf>,
}

/// How a command that edits files shows and applies its changes.
#[derive(Args, Clone, Debug)]
pub struct WriteArgs {
    /// Apply the changes. Without it, the command prints them as a diff and writes nothing
    #[arg(long)]
    pub write: bool,
    /// Write nothing, and exit with 1 when there are changes to make (for CI)
    #[arg(long, conflicts_with = "write")]
    pub check: bool,
    /// Print only the summary, not the diff
    #[arg(long, short = 'q')]
    pub quiet: bool,
    /// When to color the diff
    #[arg(long, value_enum, default_value_t = check::ColorChoice::Auto)]
    pub color: check::ColorChoice,
}

#[derive(Args)]
struct BuildArgs {
    #[command(flatten)]
    target: Target,
    /// Output format
    #[arg(long, value_enum, default_value_t = BuildFormat::Json)]
    format: BuildFormat,
    /// Write to this file instead of stdout
    #[arg(long, short = 'o', value_name = "FILE")]
    output: Option<PathBuf>,
    /// Also run the type probes ([probe] in gloss.toml) and add each probed member's
    /// computed type to the model (needs luau-lsp)
    #[arg(long)]
    probe: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum BuildFormat {
    /// The versioned JSON model: every package, item and link
    Json,
}

fn main() -> ExitCode {
    terminal::init();
    let cli = Cli::parse();
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        progress::clear_for_panic();
        default_hook(info);
    }));
    // The parser is recursive; give the whole run a deep stack.
    match gloss_syntax::with_large_stack(move || dispatch(cli)) {
        Some(code) => ExitCode::from(code),
        None => {
            progress::finish(false);
            eprintln!("error: gloss crashed; please report this with the project that caused it");
            ExitCode::from(101)
        }
    }
}

fn dispatch(cli: Cli) -> u8 {
    let quiet = match &cli.command {
        Command::Slim(args) => args.write.quiet,
        Command::Fix(args) => args.write.quiet,
        Command::Sync(args) => args.write.quiet,
        Command::Eject(args) => args.write.quiet,
        Command::Inline(args) => args.write.quiet,
        Command::Api(args) => args.write.quiet,
        Command::Dts(args) => args.write.quiet,
        _ => false,
    };
    // `gloss check` ends with its own line that says how long it took.
    let summary = !matches!(cli.command, Command::Check(_));
    progress::start(quiet);
    let result = match cli.command {
        Command::Check(args) => check::run(args),
        Command::Build(args) => build(args),
        Command::Emit(args) => emit::run(args),
        Command::Probe(args) => probe::run(args),
        Command::Init(args) => init::run(args),
        Command::Slim(args) => slim::run(args),
        Command::Fix(args) => fix::run(args),
        Command::Sync(args) => sync::run(args),
        Command::Eject(args) => eject::run_eject(args),
        Command::Inline(args) => eject::run_inline(args),
        Command::Pack(args) => pack::run(args),
        Command::Api(args) => api::run(args),
        Command::Serve(args) => serve::run(args),
        Command::Dts(args) => dts::run(args),
    };
    match result {
        Ok(code) => {
            progress::finish(summary);
            code
        }
        Err(error) => {
            progress::finish(false);
            eprintln!("error: {error:#}");
            2
        }
    }
}

fn build(args: BuildArgs) -> anyhow::Result<u8> {
    let project = project::Project::open(&args.target)?;
    let built = project.build_models();
    let BuildFormat::Json = args.format;
    let mut packages: Vec<gloss_model::PackageModel> = built.into_iter().map(|b| b.model).collect();
    if args.probe {
        let report = probe::run_probes(&project, &mut packages)?;
        eprint!("{}", probe::summary(&report));
    }
    let model = gloss_model::Model::new(packages);
    let mut json = serde_json::to_string_pretty(&model)?;
    json.push('\n');
    match args.output {
        Some(path) => {
            std::fs::write(&path, json).with_context(|| format!("writing {}", path.display()))?;
            eprintln!("wrote {}", path.display());
        }
        None => print!("{json}"),
    }
    Ok(0)
}
