//! Type probes for `gloss-probe`: one generated module type-checked in the example place next
//! to a typed fixture, in one strict-mode `luau-lsp analyze --annotate` run.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::analyze::{self, GnuDiagnostic, Invocation};
use crate::config::{ExampleConfig, SourcemapSource};
use crate::error::ExampleError;
use crate::paths::{compare_key, resolve, slash};
use crate::sourcemap::{self, MountError, Node};
use crate::tools;
use crate::typecheck::{
    WorkDir, datamodel_path, ignore_globs, links, mounts, place_tree, segments, write,
};

/// Where the probe module goes in the place.
pub const PROBE_PATH: &str = "ServerScriptService/Probes/Probe";

/// Extra arguments: the `--annotate` reprint, untruncated types, and a higher solver limit.
const PROBE_ARGS: [&str; 3] = [
    "--annotate",
    "--flag:LuauTypeMaximumStringifierLength=1000000",
    "--flag:LuauSolverConstraintLimit=1000000",
];

/// A generated module to type-check in the example place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeModule {
    /// A typed module that instantiates the package's API: a file, directory or Rojo project.
    pub fixture: PathBuf,
    /// Where the fixture goes in the place: `ReplicatedStorage/Shared/ProbeFixture`.
    pub fixture_path: String,
    /// The module's source, checked in strict mode at [`PROBE_PATH`].
    pub source: String,
}

/// What `luau-lsp analyze --annotate` reported for a [`ProbeModule`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ProbeOutput {
    /// The probe module's diagnostics, at lines of [`ProbeModule::source`].
    pub diagnostics: Vec<GnuDiagnostic>,
    /// The fixture's diagnostics. Errors there can make every probe wrong.
    pub fixture_diagnostics: Vec<GnuDiagnostic>,
    /// Diagnostics in other files that the mount globs did not ignore.
    pub stray: usize,
    /// The `--annotate` reprint, with each `local` written `local name:<type>=<expression>`.
    pub annotated: String,
    /// `[ERROR]` lines luau-lsp logged, which mean its results may be incomplete.
    pub tool_errors: Vec<String>,
    /// Wall time of `luau-lsp analyze`.
    pub elapsed: Duration,
    /// The luau-lsp binary used.
    pub luau_lsp: PathBuf,
    /// How the sourcemap was built.
    pub sourcemap: SourcemapSource,
    /// The generated workspace, when `[example] keep = true`.
    pub work_dir: Option<PathBuf>,
}

/// Type-checks `module` in the example place `config` builds for the project at `project_root`.
pub fn probe(
    project_root: &Path,
    config: &ExampleConfig,
    module: &ProbeModule,
) -> Result<ProbeOutput, ExampleError> {
    crate::on_large_stack(|| run_probe(project_root, config, module))
}

fn run_probe(
    root: &Path,
    config: &ExampleConfig,
    module: &ProbeModule,
) -> Result<ProbeOutput, ExampleError> {
    let luau_lsp = tools::find(tools::LUAU_LSP, root, config.luau_lsp.as_deref())?;
    let definitions = tools::definitions(root, config.definitions.as_deref())?;
    let fixture_path = datamodel_path(&module.fixture_path).ok_or_else(|| {
        ExampleError::config(
            format!(
                "probe fixture path \"{}\" is not a DataModel path",
                module.fixture_path
            ),
            Some("write it like \"ReplicatedStorage/Shared/ProbeFixture\"".into()),
        )
    })?;
    let fixture = resolve(root, &module.fixture);
    let work = WorkDir::create_named("gloss-probe", &["probes", "support"], config.keep)?;
    let mounts = mounts(root, config)?;
    let (mut tree, sourcemap) = place_tree(root, config, &mounts, &work.path)?;
    links(config, &mut tree, &work.path)?;

    let name = fixture_path.last().map(String::as_str).unwrap_or_default();
    let node = match sourcemap::mount(name, &fixture) {
        Ok(Some(node)) if node.script_file().is_some() => node,
        Ok(_) => {
            return Err(ExampleError::config(
                format!("probe fixture {} holds no Luau module", slash(&fixture)),
                None,
            ));
        }
        Err(MountError::Missing(missing)) => {
            return Err(ExampleError::config(
                format!("probe fixture {} does not exist", slash(&missing)),
                Some("the fixture path is relative to the project root".into()),
            ));
        }
        Err(MountError::Unsupported(why) | MountError::Invalid(why)) => {
            return Err(ExampleError::config(
                format!("probe fixture {}: {why}", slash(&fixture)),
                None,
            ));
        }
    };
    if !tree.graft(&fixture_path, node) {
        return Err(ExampleError::config(
            format!(
                "probe fixture path \"{}\" is already in the place",
                module.fixture_path
            ),
            Some("choose a path no mount uses, such as \"ReplicatedStorage/Shared/ProbeFixture\"".into()),
        ));
    }
    let probe_file = work.path.join("probes").join("Probe.luau");
    write(&probe_file, &module.source)?;
    if !tree.graft(
        &segments(PROBE_PATH),
        Node::new("", "ModuleScript").with_file(&probe_file),
    ) {
        return Err(ExampleError::config(
            format!("{PROBE_PATH} is already in the place"),
            Some("no mount may use ServerScriptService/Probes".into()),
        ));
    }
    for dir in ["probes", "support"] {
        write(
            &work.path.join(dir).join(".luaurc"),
            "{\"languageMode\": \"strict\"}\n",
        )?;
    }
    // Probes read the new solver's messages, and type functions need it.
    let settings = work.path.join("settings.json");
    write(&settings, "{\"luau-lsp.fflags.enableNewSolver\": true}\n")?;
    let sourcemap_file = work.path.join("sourcemap.json");
    let sourcemap_text = serde_json::to_string(&tree).map_err(|e| ExampleError::Internal {
        message: format!("could not write the sourcemap: {e}"),
    })?;
    write(&sourcemap_file, &sourcemap_text)?;

    let ignore = ignore_globs(&mounts);
    let extra_args: Vec<String> = PROBE_ARGS.iter().map(|a| (*a).to_owned()).collect();
    let targets = [PathBuf::from("probes").join("Probe.luau")];
    let analysis = analyze::run(&Invocation {
        luau_lsp: &luau_lsp,
        work: &work.path,
        sourcemap: &sourcemap_file,
        definitions: &definitions,
        settings: &settings,
        ignore: &ignore,
        extra_args: &extra_args,
        targets: &targets,
    })?;
    let (diagnostics, fixture_diagnostics, stray) =
        split(analysis.diagnostics, &work.path, &probe_file, &fixture);
    Ok(ProbeOutput {
        diagnostics,
        fixture_diagnostics,
        stray,
        annotated: analysis.stdout,
        tool_errors: analysis.errors,
        elapsed: analysis.elapsed,
        luau_lsp,
        sourcemap,
        work_dir: config.keep.then(|| work.path.clone()),
    })
}

/// Splits diagnostics into the probe module's, the fixture's, and a count of the rest.
fn split(
    diagnostics: Vec<GnuDiagnostic>,
    work: &Path,
    probe_file: &Path,
    fixture: &Path,
) -> (Vec<GnuDiagnostic>, Vec<GnuDiagnostic>, usize) {
    let probe_key = compare_key(&slash(probe_file));
    // Matches the probe file under another spelling of the temp directory (8.3 names).
    let probe_tail = work
        .file_name()
        .map(|name| compare_key(&format!("/{}/probes/Probe.luau", name.to_string_lossy())));
    let fixture_key = compare_key(&slash(fixture));
    let fixture_dir = format!("{}/", fixture_key.trim_end_matches('/'));
    let (mut probe, mut fixture_found, mut stray) = (Vec::new(), Vec::new(), 0);
    for diagnostic in diagnostics {
        let printed = Path::new(&diagnostic.file);
        let file = if printed.is_absolute() {
            printed.to_path_buf()
        } else {
            work.join(printed)
        };
        let key = compare_key(&slash(&file));
        let by_tail = probe_tail.as_ref().is_some_and(|tail| key.ends_with(tail.as_str()));
        if key == probe_key || by_tail {
            probe.push(diagnostic);
        } else if key == fixture_key || key.starts_with(&fixture_dir) {
            fixture_found.push(diagnostic);
        } else {
            stray += 1;
        }
    }
    (probe, fixture_found, stray)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diagnostic(file: &str, line: u32) -> GnuDiagnostic {
        GnuDiagnostic {
            file: file.to_owned(),
            start_line: line,
            start_col: 1,
            end_line: line,
            end_col: 2,
            kind: "TypeError".to_owned(),
            message: "m".to_owned(),
        }
    }

    #[test]
    fn diagnostics_split_by_file() {
        let temp = std::env::temp_dir();
        let work = temp.join("gloss-probe-test-split");
        let probe_file = work.join("probes").join("Probe.luau");
        let fixture = temp.join("lib").join("docs").join("probe.luau");
        let printed = |path: &Path| slash(path);
        let diagnostics = vec![
            diagnostic(&printed(&probe_file), 9),
            diagnostic("probes/Probe.luau", 3),
            diagnostic("C:/SHORT~1/gloss-probe-test-split/probes/Probe.luau", 7),
            diagnostic(&printed(&fixture), 4),
            diagnostic(&printed(&temp.join("lib/src/init.luau")), 5),
            diagnostic(&printed(&temp.join("elsewhere/probes/Probe.luau")), 6),
        ];
        let (probe, fixture_found, stray) = split(diagnostics, &work, &probe_file, &fixture);
        assert_eq!(
            probe.iter().map(|d| d.start_line).collect::<Vec<_>>(),
            [9, 3, 7]
        );
        assert_eq!(fixture_found.len(), 1);
        assert_eq!(stray, 2);
    }
}
