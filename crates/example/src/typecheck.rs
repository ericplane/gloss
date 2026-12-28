//! The `typecheck` mode: every block becomes a script in a generated Roblox place next to the
//! package's real source, and one `luau-lsp analyze` run over `blocks/` checks them all.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gloss_check::{Diagnostic, Level, Rule};
use gloss_syntax::{DeclKind, parse_and_lower, parse_source, render_generics};

use crate::analyze::{self, Invocation};
use crate::config::{ExampleConfig, Solver, SourcemapMode, SourcemapSource};
use crate::defs::Globals;
use crate::error::ExampleError;
use crate::lex;
use crate::markdown::Block;
use crate::paths::{compare_key, file_stem, relative, resolve, slash};
use crate::place::{self, Class, ROOTS};
use crate::prelude::{Prelude, inject};
use crate::requires::{Requires, requires};
use crate::results::{self, Finding, Origin, Row};
use crate::scan::Names;
use crate::shape::{Shape, shape};
use crate::sourcemap::{self, MountError, Node};
use crate::tools;

/// What the type check found, before expectations are applied.
#[derive(Debug, Default)]
pub(crate) struct Typechecked {
    pub findings: Vec<Finding>,
    /// Blocks that were type-checked (all but `no-check` ones).
    pub checked: Vec<usize>,
    /// Warnings about the setup: stubbed modules.
    pub warnings: Vec<Diagnostic>,
    pub waived: usize,
    /// Diagnostics in files that are not blocks (the package's own source).
    pub stray: usize,
    pub stubbed: Vec<String>,
    pub sourcemap: Option<SourcemapSource>,
    pub luau_lsp: Option<PathBuf>,
    pub work_dir: Option<PathBuf>,
    pub analyze_elapsed: Duration,
    pub tool_errors: Vec<String>,
    /// For each block, the generated file (for `keep`).
    pub files: Vec<Option<PathBuf>>,
}

/// The generated working directory, removed on drop unless kept.
pub(crate) struct WorkDir {
    pub path: PathBuf,
    keep: bool,
}

impl WorkDir {
    fn create(keep: bool) -> Result<WorkDir, ExampleError> {
        WorkDir::create_named("gloss-example", &["blocks", "unchecked", "support"], keep)
    }

    /// `<temp>/<prefix>-<pid>-<nanos>` with the subdirectories `dirs`.
    pub(crate) fn create_named(
        prefix: &str,
        dirs: &[&str],
        keep: bool,
    ) -> Result<WorkDir, ExampleError> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let work = WorkDir {
            path: std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id())),
            keep,
        };
        for dir in dirs {
            let path = work.path.join(dir);
            fs::create_dir_all(&path).map_err(|e| ExampleError::io(&path, e))?;
        }
        Ok(work)
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// One block on its way into the place.
#[derive(Debug, Clone)]
struct Prepared {
    shape: Shape,
    /// For an unparsed block: its first syntax error in the shaped lines, hidden lines first.
    error: Option<(usize, usize, String)>,
    hidden: usize,
    rows: Vec<Row>,
    class: Class,
    /// The path a header comment or `path=` declares.
    declared: Option<String>,
    /// Declared by `path=` (or the overlay), which beats a header comment.
    explicit: bool,
    /// Where the block is in the place.
    path: Vec<String>,
    file: Option<PathBuf>,
    assumed: BTreeSet<String>,
    requires: Requires,
    module_types: BTreeMap<(String, String), usize>,
}

pub(crate) fn typecheck(
    root: &Path,
    config: &ExampleConfig,
    blocks: &[Block],
) -> Result<Typechecked, ExampleError> {
    let mut out = Typechecked::default();
    let luau_lsp = tools::find(tools::LUAU_LSP, root, config.luau_lsp.as_deref())?;
    let definitions = tools::definitions(root, config.definitions.as_deref())?;
    let defs_text =
        fs::read_to_string(&definitions).map_err(|e| ExampleError::io(&definitions, e))?;
    let globals = Globals::from_definitions(&defs_text);
    let (prelude, prelude_name) = load_prelude(root, config)?;
    let work = WorkDir::create(config.keep)?;
    let mounts = mounts(root, config)?;
    let (mut tree, source) = place_tree(root, config, &mounts, &work.path)?;
    out.sourcemap = Some(source);
    let mut fixed: Vec<Vec<String>> = mounts.iter().map(|(path, _)| path.clone()).collect();
    fixed.extend(links(config, &mut tree, &work.path)?);
    let services = services(&globals);

    // Pass 1: shape each block and see where it claims to live.
    let mut prepared: Vec<Prepared> = blocks.iter().map(prepare).collect();
    let claims = claim(&prepared, &tree);

    // Pass 2: placement, injected context and requires.
    let mut stems = HashSet::new();
    for (index, (block, p)) in blocks.iter().zip(prepared.iter_mut()).enumerate() {
        if !block.info.no_check {
            out.checked.push(index);
        }
        if p.shape == Shape::Unparsed {
            continue;
        }
        let stem = unique_stem(block, &mut stems);
        let dir = if block.info.no_check {
            "unchecked"
        } else {
            "blocks"
        };
        let file = work.path.join(dir).join(format!("{stem}.luau"));
        let examples: Vec<String> = vec!["ServerScriptService".into(), "Examples".into(), stem];
        let mut path = match &p.declared {
            Some(declared) if claims.get(declared) == Some(&index) => segments(declared),
            _ => examples.clone(),
        };
        if !tree.graft(&path, Node::new("", p.class.name()).with_file(&file)) {
            path = examples;
            tree.graft(&path, Node::new("", p.class.name()).with_file(&file));
        }
        p.path = path;
        p.file = Some(file);
        add_context(p, &globals, &prelude, &services);
    }

    // Modules the blocks require that nothing defines become stubs.
    let stubs = plan_stubs(
        blocks,
        &prepared,
        &tree,
        &fixed,
        prelude_name.as_deref(),
        &config.stubs,
    );
    out.warnings = stubs.warnings;
    for (path, types) in &stubs.modules {
        let file = work
            .path
            .join("support")
            .join(format!("stub_{}.luau", file_stem(&path.join("_"))));
        write(&file, &stub_module(types))?;
        tree.graft(path, Node::new("", "ModuleScript").with_file(&file));
        out.stubbed.push(path.join("/"));
    }

    for p in &prepared {
        if let Some(file) = &p.file {
            let text: Vec<&str> = p.rows.iter().map(|r| r.text.as_str()).collect();
            write(file, &(text.join("\n") + "\n"))?;
        }
    }
    let mode = if config.strict { "strict" } else { "nonstrict" };
    for dir in ["blocks", "unchecked", "support"] {
        write(
            &work.path.join(dir).join(".luaurc"),
            &format!("{{\"languageMode\": \"{mode}\"}}\n"),
        )?;
    }
    let settings = work.path.join("settings.json");
    let new_solver = config.solver == Solver::New;
    write(
        &settings,
        &format!("{{\"luau-lsp.fflags.enableNewSolver\": {new_solver}}}\n"),
    )?;
    let sourcemap_file = work.path.join("sourcemap.json");
    let sourcemap_text = serde_json::to_string(&tree).map_err(|e| ExampleError::Internal {
        message: format!("could not write the sourcemap: {e}"),
    })?;
    write(&sourcemap_file, &sourcemap_text)?;

    // Syntax errors are found without luau-lsp.
    for &index in &out.checked {
        let (block, p) = (&blocks[index], &prepared[index]);
        if let Some((line, column, message)) = &p.error {
            let (md_line, md_column) = match line.checked_sub(1 + p.hidden) {
                Some(n) => (
                    block.md_line(n),
                    Some((*column as u32).saturating_add(block.indent)),
                ),
                None => (block.fence_line, None),
            };
            out.findings.push(Finding {
                block: index,
                line: md_line,
                column: md_column,
                error: true,
                kind: "SyntaxError".into(),
                message: message.trim().to_owned(),
                help: Some(
                    "fix the code, or mark the block `no-check` if it is not meant to be Luau"
                        .into(),
                ),
                in_block: true,
            });
        }
    }

    let analyzed = out.checked.iter().any(|&i| prepared[i].file.is_some());
    if analyzed {
        let ignore = ignore_globs(&mounts);
        let targets = [PathBuf::from("blocks")];
        let analysis = analyze::run(&Invocation {
            luau_lsp: &luau_lsp,
            work: &work.path,
            sourcemap: &sourcemap_file,
            definitions: &definitions,
            settings: &settings,
            ignore: &ignore,
            extra_args: &[],
            targets: &targets,
        })?;
        out.analyze_elapsed = analysis.elapsed;
        out.tool_errors = analysis.errors;
        map_results(
            blocks,
            &prepared,
            &analysis.diagnostics,
            &work.path,
            &mut out,
        );
    }
    out.files = prepared.iter().map(|p| p.file.clone()).collect();
    if config.keep {
        out.work_dir = Some(work.path.clone());
        for finding in &mut out.findings {
            let Some(file) = out.files.get(finding.block).and_then(Option::as_ref) else {
                continue;
            };
            let note = format!("generated file: {}", slash(file));
            finding.help = Some(match finding.help.take() {
                Some(help) => format!("{help}; {note}"),
                None => note,
            });
        }
    }
    out.luau_lsp = Some(luau_lsp);
    Ok(out)
}

pub(crate) fn write(path: &Path, text: &str) -> Result<(), ExampleError> {
    fs::write(path, text).map_err(|e| ExampleError::io(path, e))
}

/// `"A/B/C"` as segments.
pub(crate) fn segments(path: &str) -> Vec<String> {
    path.split('/').map(str::to_owned).collect()
}

/// A DataModel path from the config, as segments: at least a service and a child.
pub(crate) fn datamodel_path(text: &str) -> Option<Vec<String>> {
    place::path_attribute(text, None).map(|p| segments(&p.path))
}

fn load_prelude(
    root: &Path,
    config: &ExampleConfig,
) -> Result<(Prelude, Option<String>), ExampleError> {
    let Some(setting) = &config.prelude else {
        return Ok((Prelude::default(), None));
    };
    let path = resolve(root, setting);
    let text = fs::read_to_string(&path).map_err(|e| ExampleError::io(&path, e))?;
    let source = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let parsed = parse_source(&path, source.clone());
    if let Some(error) = parsed.errors.first() {
        return Err(ExampleError::Prelude {
            path,
            line: error.line,
            message: error.message.clone(),
        });
    }
    Ok((
        Prelude::from_ast(&parsed.ast, &source),
        Some(relative(root, &path)),
    ))
}

pub(crate) fn mounts(
    root: &Path,
    config: &ExampleConfig,
) -> Result<Vec<(Vec<String>, PathBuf)>, ExampleError> {
    config
        .mount
        .iter()
        .map(|(path, target)| {
            let segments = datamodel_path(path).ok_or_else(|| {
                ExampleError::config(
                    format!("mount \"{path}\" is not a DataModel path"),
                    Some("write it like \"ReplicatedStorage/Packages/MyPackage\"".into()),
                )
            })?;
            Ok((segments, resolve(root, target)))
        })
        .collect()
}

/// The place with every mount in it, built natively when possible.
pub(crate) fn place_tree(
    root: &Path,
    config: &ExampleConfig,
    mounts: &[(Vec<String>, PathBuf)],
    work: &Path,
) -> Result<(Node, SourcemapSource), ExampleError> {
    if config.sourcemap != SourcemapMode::Rojo {
        let mut tree = Node::new("GlossExamples", "DataModel");
        let mut unsupported = None;
        for (path, target) in mounts {
            let name = path.last().map(String::as_str).unwrap_or_default();
            match sourcemap::mount(name, target) {
                Ok(Some(node)) => {
                    if !tree.graft(path, node) {
                        return Err(ExampleError::config(
                            format!("two mounts are named \"{}\"", path.join("/")),
                            None,
                        ));
                    }
                }
                Ok(None) => {}
                Err(MountError::Unsupported(why)) => {
                    unsupported = Some(why);
                    break;
                }
                Err(MountError::Missing(missing)) => {
                    return Err(ExampleError::config(
                        format!(
                            "mount \"{}\": {} does not exist",
                            path.join("/"),
                            slash(&missing)
                        ),
                        Some("mount targets are relative to the project root".into()),
                    ));
                }
                Err(MountError::Invalid(why)) => {
                    return Err(ExampleError::Sourcemap { message: why });
                }
            }
        }
        match unsupported {
            None => return Ok((tree, SourcemapSource::Native)),
            Some(why) if config.sourcemap == SourcemapMode::Native => {
                return Err(ExampleError::Sourcemap {
                    message: format!(
                        "{why}, which needs Rojo; set `sourcemap = \"auto\"` in [example]"
                    ),
                });
            }
            Some(_) => {}
        }
    }
    let rojo = tools::find(tools::ROJO, root, config.rojo.as_deref())?;
    let tree = sourcemap::rojo_place(&rojo, mounts, work)?;
    Ok((tree, SourcemapSource::Rojo))
}

/// Writes and grafts a link module for each `[example.link]` entry; returns the linked paths.
pub(crate) fn links(
    config: &ExampleConfig,
    tree: &mut Node,
    work: &Path,
) -> Result<Vec<Vec<String>>, ExampleError> {
    let mut linked = Vec::new();
    for (link, target) in &config.link {
        let not_a_path = |path: &str| {
            ExampleError::config(
                format!("link \"{link}\" = \"{target}\": \"{path}\" is not a DataModel path"),
                Some("write it like \"ReplicatedStorage/Packages/MyPackage\"".into()),
            )
        };
        let link_path = datamodel_path(link).ok_or_else(|| not_a_path(link))?;
        let target_path = datamodel_path(target).ok_or_else(|| not_a_path(target))?;
        let file = tree
            .find(&target_path)
            .and_then(Node::script_file)
            .map(PathBuf::from)
            .ok_or_else(|| {
                ExampleError::config(
                    format!("link \"{link}\" points at \"{target}\", which no mount provides"),
                    Some("mount the package at that path in [example.mount]".into()),
                )
            })?;
        let file = if file.is_absolute() {
            file
        } else {
            work.join(file)
        };
        let text = fs::read_to_string(&file).map_err(|e| ExampleError::io(&file, e))?;
        let out = work
            .join("support")
            .join(format!("link_{}.luau", file_stem(&link_path.join("_"))));
        write(&out, &link_module(&target_path, &text))?;
        if !tree.graft(&link_path, Node::new("", "ModuleScript").with_file(&out)) {
            return Err(ExampleError::config(
                format!("link \"{link}\" is already in the place"),
                Some("a link cannot replace a mount".into()),
            ));
        }
        linked.push(link_path);
    }
    Ok(linked)
}

/// A Wally-style link module: the target's value and its exported types.
pub(crate) fn link_module(target: &[String], source: &str) -> String {
    let syntax = parse_and_lower("link.luau", source.to_owned());
    let mut out = format!("local Target = require({})\n", instance_expression(target));
    for decl in syntax.decls.iter().filter(|d| d.depth == 0) {
        let DeclKind::TypeAlias(alias) = &decl.kind else {
            continue;
        };
        if !alias.exported {
            continue;
        }
        let args: Vec<String> = alias
            .generics
            .iter()
            .map(|g| {
                if g.pack {
                    format!("{}...", g.name)
                } else {
                    g.name.clone()
                }
            })
            .collect();
        let args = if args.is_empty() {
            String::new()
        } else {
            format!("<{}>", args.join(", "))
        };
        out.push_str(&format!(
            "export type {}{} = Target.{}{args}\n",
            alias.name,
            render_generics(&alias.generics),
            alias.name
        ));
    }
    out.push_str("return Target\n");
    out
}

/// `game:GetService("ReplicatedStorage").Packages["My Lib"]` for a DataModel path.
pub(crate) fn instance_expression(path: &[String]) -> String {
    let Some((service, rest)) = path.split_first() else {
        return "game".to_owned();
    };
    let mut out = format!("game:GetService(\"{}\")", escape(service));
    for segment in rest {
        if is_identifier(segment) {
            out.push('.');
            out.push_str(segment);
        } else {
            out.push_str(&format!("[\"{}\"]", escape(segment)));
        }
    }
    out
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

const KEYWORDS: [&str; 21] = [
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "if", "in", "local",
    "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
];

fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !KEYWORDS.contains(&text)
}

/// Services a require may start from: the definitions' services and the usual roots.
fn services(globals: &Globals) -> BTreeSet<String> {
    let mut services = globals.services.clone();
    services.extend(
        ROOTS
            .iter()
            .filter(|r| !matches!(**r, "StarterPlayerScripts" | "StarterCharacterScripts"))
            .map(|r| (*r).to_owned()),
    );
    services
}

/// Shapes a block and reads its declared placement.
fn prepare(block: &Block) -> Prepared {
    let mut lines = block.hidden.clone();
    let hidden = lines.len();
    lines.extend(block.lines.iter().cloned());
    let shaped = shape(&lines);
    let explicit = block
        .info
        .path
        .as_deref()
        .and_then(|path| place::path_attribute(path, block.info.class));
    let (declared, class, is_explicit) = match (explicit, place::header(&block.lines)) {
        (Some(placement), _) => (Some(placement.path), placement.class, true),
        (None, Some(header)) => (
            Some(header.path),
            block.info.class.unwrap_or(header.class),
            false,
        ),
        (None, None) => (None, block.info.class.unwrap_or_default(), false),
    };
    Prepared {
        shape: shaped.shape,
        error: shaped.error.clone(),
        hidden,
        rows: rows_of(&shaped.lines, hidden),
        class,
        declared,
        explicit: is_explicit,
        path: Vec::new(),
        file: None,
        assumed: BTreeSet::new(),
        requires: Requires::default(),
        module_types: BTreeMap::new(),
    }
}

/// Rows for shaped lines whose first `hidden` lines came from the overlay.
fn rows_of(lines: &[(String, Option<usize>)], hidden: usize) -> Vec<Row> {
    let mut rows: Vec<Row> = lines
        .iter()
        .map(|(text, line)| Row {
            text: text.clone(),
            origin: match line {
                Some(n) if *n < hidden => Origin::Hidden,
                Some(n) => Origin::Block(n - hidden),
                None => Origin::Wrapper(None),
            },
        })
        .collect();
    let block_line = |row: &Row| match row.origin {
        Origin::Block(n) => Some(n),
        _ => None,
    };
    for i in 0..rows.len() {
        if rows[i].origin != Origin::Wrapper(None) {
            continue;
        }
        let after = rows[i..].iter().find_map(block_line);
        let before = rows[..i].iter().rev().find_map(block_line);
        // `local _ = {` belongs with the fields below it, `}` with the fields above.
        let anchor = if rows[i].text.trim() == "}" {
            before.or(after)
        } else {
            after.or(before)
        };
        rows[i].origin = Origin::Wrapper(anchor);
    }
    rows
}

/// Which block gets each free declared path: the first to claim it, unless one uses `path=`.
fn claim(prepared: &[Prepared], tree: &Node) -> HashMap<String, usize> {
    let mut claims: HashMap<String, (usize, bool)> = HashMap::new();
    for (index, p) in prepared.iter().enumerate() {
        if p.shape == Shape::Unparsed {
            continue;
        }
        let Some(path) = &p.declared else { continue };
        if tree.find(&segments(path)).is_some() {
            continue;
        }
        match claims.get(path) {
            None => {
                claims.insert(path.clone(), (index, p.explicit));
            }
            Some(&(_, false)) if p.explicit => {
                claims.insert(path.clone(), (index, true));
            }
            Some(_) => {}
        }
    }
    claims
        .into_iter()
        .map(|(path, (index, _))| (path, index))
        .collect()
}

/// `docs_guide_intro_L12`, made unique (case-insensitively) among the blocks.
fn unique_stem(block: &Block, taken: &mut HashSet<String>) -> String {
    let md = block.md.strip_suffix(".md").unwrap_or(&block.md);
    let base = format!("{}_L{}", file_stem(md), block.first_line);
    let mut stem = base.clone();
    let mut n = 2;
    while !taken.insert(stem.to_lowercase()) {
        stem = format!("{base}_{n}");
        n += 1;
    }
    stem
}

/// Injects the context a block needs and reads its requires.
fn add_context(
    p: &mut Prepared,
    globals: &Globals,
    prelude: &Prelude,
    services: &BTreeSet<String>,
) {
    let shaped: Vec<&str> = p.rows.iter().map(|r| r.text.as_str()).collect();
    let shaped = shaped.join("\n");
    let names = Names::of(parse_source("block.luau", shaped.clone()).ast.nodes());
    let injection = inject(&names, globals, prelude);
    // Comments and `--!` directives above the first code line stay first.
    let at = lex::code_tokens(&shaped)
        .first()
        .map_or(p.rows.len(), |t| t.line.saturating_sub(1).min(p.rows.len()));
    let injected = injection.lines.iter().map(|text| Row {
        text: text.clone(),
        origin: Origin::Injected,
    });
    p.rows.splice(at..at, injected);
    let text: Vec<&str> = p.rows.iter().map(|r| r.text.as_str()).collect();
    let parsed = parse_source("block.luau", text.join("\n"));
    p.requires = requires(parsed.ast.nodes(), &p.path, services);
    p.module_types = Names::of(parsed.ast.nodes()).module_types;
    p.assumed = injection.assumed_values;
}

/// The stubs to write and the warnings that announce them.
struct Stubs {
    /// Path to the types the stub must export, with their arity.
    modules: BTreeMap<Vec<String>, BTreeMap<String, usize>>,
    warnings: Vec<Diagnostic>,
}

const PACKAGE_FOLDERS: [&str; 3] = ["Packages", "DevPackages", "ServerPackages"];

/// Whether a required path may be stubbed: undefined, not in a mount, and in a package folder
/// only when `listed` in `[example] stubs`.
fn stubbable(path: &[String], tree: &Node, fixed: &[Vec<String>], listed: bool) -> bool {
    path.len() >= 2
        && ROOTS.contains(&path[0].as_str())
        && (listed
            || !path[1..]
                .iter()
                .any(|s| PACKAGE_FOLDERS.contains(&s.as_str())))
        && !fixed.iter().any(|m| path.starts_with(m))
        && tree.find(path).is_none()
}

/// The stubs the blocks need, each with a warning unless `listed` in `[example] stubs`.
fn plan_stubs(
    blocks: &[Block],
    prepared: &[Prepared],
    tree: &Node,
    fixed: &[Vec<String>],
    prelude: Option<&str>,
    listed: &[String],
) -> Stubs {
    let mut stubs = Stubs {
        modules: BTreeMap::new(),
        warnings: Vec::new(),
    };
    let mut seen = HashSet::new();
    let mut from_prelude = BTreeSet::new();
    for (block, p) in blocks.iter().zip(prepared) {
        if p.file.is_none() {
            continue;
        }
        for require in &p.requires.requires {
            let shown = require.path.join("/");
            let is_listed = listed.contains(&shown);
            if !stubbable(&require.path, tree, fixed, is_listed) {
                continue;
            }
            let types = stubs.modules.entry(require.path.clone()).or_default();
            for ((alias, ty), arity) in &p.module_types {
                if p.requires.module_locals.get(alias) == Some(&require.path) {
                    let entry = types.entry(ty.clone()).or_insert(0);
                    *entry = (*entry).max(*arity);
                }
            }
            if block.info.no_check || is_listed {
                continue;
            }
            let line = match p.rows.get(require.line.saturating_sub(1)).map(|r| r.origin) {
                Some(Origin::Injected) => {
                    from_prelude.insert(shown);
                    continue;
                }
                Some(Origin::Block(n) | Origin::Wrapper(Some(n))) => block.md_line(n),
                _ => block.fence_line,
            };
            if seen.insert((block.md.clone(), line, shown.clone())) {
                stubs
                    .warnings
                    .push(stub_warning(block.md.clone(), line, &shown));
            }
        }
    }
    for shown in from_prelude {
        let file = prelude.unwrap_or("[example] prelude").to_owned();
        stubs.warnings.push(stub_warning(file, 0, &shown));
    }
    stubs
}

fn stub_warning(file: String, line: u32, path: &str) -> Diagnostic {
    let leaf = path.rsplit('/').next().unwrap_or(path);
    Diagnostic::new(
        Rule::Example,
        file,
        line,
        format!("no block or mount defines `{path}`; it was checked as a stub of type `any`"),
    )
    .with_level(Level::Warn)
    .with_symbol(path.to_owned())
    .with_help(format!(
        "start the block that defines it with `-- {path}.luau`, give its fence `path={path}`, \
         or mount a support module for `{leaf}` in [example.mount]"
    ))
}

fn stub_module(types: &BTreeMap<String, usize>) -> String {
    let mut out = String::from("-- Generated by gloss: a module no block or mount defines.\n");
    for (name, arity) in types {
        if *arity == 0 {
            out.push_str(&format!("export type {name} = any\n"));
        } else {
            let params: Vec<String> = (1..=*arity).map(|i| format!("T{i}")).collect();
            out.push_str(&format!(
                "export type {name}<{}> = any\n",
                params.join(", ")
            ));
        }
    }
    out.push_str("return (nil :: any)\n");
    out
}

/// `--ignore` globs for unchecked blocks, support modules and mounts, by their last two parts.
pub(crate) fn ignore_globs(mounts: &[(Vec<String>, PathBuf)]) -> Vec<String> {
    let mut globs = vec!["unchecked/**".to_owned(), "support/**".to_owned()];
    let name = |path: &Path| path.file_name().map(|n| n.to_string_lossy().into_owned());
    for (_, target) in mounts {
        let is_project = name(target).is_some_and(|n| n.ends_with(".project.json"));
        let glob = if target.is_dir() || is_project {
            let dir = if is_project {
                target.parent()
            } else {
                Some(target.as_path())
            };
            let Some(dir) = dir else { continue };
            match (dir.parent().and_then(name), name(dir)) {
                (Some(parent), Some(dir)) => format!("**/{parent}/{dir}/**"),
                (None, Some(dir)) => format!("**/{dir}/**"),
                _ => continue,
            }
        } else {
            match (target.parent().and_then(name), name(target)) {
                (Some(parent), Some(file)) => format!("**/{parent}/{file}"),
                _ => continue,
            }
        };
        if glob.contains(['[', ']', '{', '}', '?', ',']) || glob.matches('*').count() > 4 {
            continue;
        }
        if !globs.contains(&glob) {
            globs.push(glob);
        }
    }
    globs
}

/// Maps luau-lsp's diagnostics to findings at Markdown lines.
fn map_results(
    blocks: &[Block],
    prepared: &[Prepared],
    diagnostics: &[analyze::GnuDiagnostic],
    work: &Path,
    out: &mut Typechecked,
) {
    let mut by_path = HashMap::new();
    let mut by_name = HashMap::new();
    for (index, p) in prepared.iter().enumerate() {
        let Some(file) = &p.file else { continue };
        by_path.insert(compare_key(&slash(file)), index);
        if let Some(name) = file.file_name() {
            by_name.insert(name.to_string_lossy().to_lowercase(), index);
        }
    }
    for diagnostic in diagnostics {
        let printed = Path::new(&diagnostic.file);
        let file = if printed.is_absolute() {
            printed.to_path_buf()
        } else {
            work.join(printed)
        };
        let key = compare_key(&slash(&file));
        let index = by_path.get(&key).copied().or_else(|| {
            // The same file under another spelling of the temp directory (8.3 names).
            let (dir, name) = key.rsplit_once('/')?;
            (dir == "blocks" || dir.ends_with("/blocks"))
                .then(|| by_name.get(&name.to_lowercase()).copied())
                .flatten()
        });
        let Some(index) = index else {
            out.stray += 1;
            continue;
        };
        let (block, p) = (&blocks[index], &prepared[index]);
        if block.info.no_check {
            out.stray += 1;
            continue;
        }
        let error = diagnostic.is_error();
        let waived = error
            && results::waiver(
                &diagnostic.message,
                &p.rows,
                diagnostic.start_line,
                diagnostic.end_line,
                &p.assumed,
            )
            .is_some();
        if waived {
            out.waived += 1;
            continue;
        }
        let (line, column, in_block, context) =
            results::locate(block, &p.rows, diagnostic.start_line, diagnostic.start_col);
        out.findings.push(Finding {
            block: index,
            line,
            column,
            error,
            kind: diagnostic.kind.clone(),
            message: results::compact(&diagnostic.message),
            help: context,
            in_block,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::extract;

    #[test]
    fn link_modules_re_export_types_with_generics() {
        let source = "export type Config = { Debug: boolean }\n\
                      export type Remote<T, U = nil> = { Fire: (T) -> U }\n\
                      export type Pack<A...> = (A...) -> ()\n\
                      type Private = number\n\
                      local function f() export_type = 1 end\n\
                      return {}";
        let path = segments("ReplicatedStorage/Packages/Signet");
        assert_eq!(
            link_module(&path, source),
            "local Target = require(game:GetService(\"ReplicatedStorage\").Packages.Signet)\n\
             export type Config = Target.Config\n\
             export type Remote<T, U = nil> = Target.Remote<T, U>\n\
             export type Pack<A...> = Target.Pack<A...>\n\
             return Target\n"
        );
        assert_eq!(
            instance_expression(&segments("ServerScriptService/Examples/Combat.types")),
            "game:GetService(\"ServerScriptService\").Examples[\"Combat.types\"]"
        );
    }

    #[test]
    fn wrappers_anchor_to_their_fields() {
        let md = "```lua\nName = \"x\",\n\nlocal y = 1\n```\n";
        let block = &extract("a.md", md)[0];
        let p = prepare(block);
        assert_eq!(p.shape, Shape::Mixed);
        let origins: Vec<Origin> = p.rows.iter().map(|r| r.origin).collect();
        assert_eq!(
            origins,
            [
                Origin::Wrapper(Some(0)),
                Origin::Block(0),
                Origin::Wrapper(Some(0)),
                Origin::Block(1),
                Origin::Block(2),
            ]
        );
    }

    #[test]
    fn claims_prefer_the_first_header_and_any_explicit_path() {
        let md = "```lua\n-- ReplicatedStorage/Shared/Shop.luau\nreturn {}\n```\n\n\
                  ```lua\n-- ReplicatedStorage/Shared/Shop.luau\nreturn {}\n```\n\n\
                  ```lua path=ReplicatedStorage/Shared/Shop\nreturn {}\n```\n\n\
                  ```lua\n-- ReplicatedStorage/Packages/Lib.luau\nreturn {}\n```\n";
        let blocks = extract("a.md", md);
        let prepared: Vec<Prepared> = blocks.iter().map(prepare).collect();
        let mut tree = Node::new("Game", "DataModel");
        tree.graft(
            &segments("ReplicatedStorage/Packages/Lib"),
            Node::new("", "ModuleScript"),
        );
        let claims = claim(&prepared, &tree);
        assert_eq!(claims.get("ReplicatedStorage/Shared/Shop"), Some(&2));
        assert_eq!(claims.len(), 1);
    }

    #[test]
    fn stubs_skip_packages_mounts_and_defined_paths() {
        let mut tree = Node::new("Game", "DataModel");
        tree.graft(
            &segments("ReplicatedStorage/Shared/Net"),
            Node::new("", "ModuleScript"),
        );
        let fixed = vec![segments("ServerScriptService/Lib")];
        assert!(stubbable(
            &segments("ReplicatedStorage/Shared/Combat"),
            &tree,
            &fixed,
            false
        ));
        assert!(!stubbable(
            &segments("ReplicatedStorage/Shared/Net"),
            &tree,
            &fixed,
            false
        ));
        assert!(!stubbable(
            &segments("ReplicatedStorage/Packages/Fusion"),
            &tree,
            &fixed,
            false
        ));
        assert!(!stubbable(
            &segments("ServerScriptService/Lib/Inner"),
            &tree,
            &fixed,
            false
        ));
        assert!(!stubbable(&segments("Nowhere/Thing"), &tree, &fixed, false));
        // Listing a package path in `[example] stubs` stubs it; a mount or a defined path still wins.
        assert!(stubbable(
            &segments("ReplicatedStorage/DevPackages/Fusion"),
            &tree,
            &fixed,
            true
        ));
        assert!(!stubbable(
            &segments("ServerScriptService/Lib/Packages/Inner"),
            &tree,
            &fixed,
            true
        ));
        assert!(!stubbable(
            &segments("ReplicatedStorage/Shared/Net"),
            &tree,
            &fixed,
            true
        ));

        // A listed stub is still checked as `any`, without a warning, also in a package folder; an
        // unlisted package is left for luau-lsp to report.
        let md = "```lua\nlocal ReplicatedStorage = game:GetService(\"ReplicatedStorage\")\n\
                  local Combat = require(ReplicatedStorage.Shared.Combat)\n\
                  local Shop = require(ReplicatedStorage.Shared.Shop)\n\
                  local React = require(ReplicatedStorage.Packages.React)\n\
                  local Fusion = require(ReplicatedStorage.Packages.Fusion)\n```\n";
        let blocks = extract("a.md", md);
        let mut prepared: Vec<Prepared> = blocks.iter().map(prepare).collect();
        let services: BTreeSet<String> = ["ReplicatedStorage".to_owned()].into();
        for p in &mut prepared {
            p.path = segments("ServerScriptService/Examples/a");
            p.file = Some(PathBuf::from("a.luau"));
            add_context(p, &Globals::builtin(), &Prelude::default(), &services);
        }
        let listed = [
            "ReplicatedStorage/Shared/Shop".to_owned(),
            "ReplicatedStorage/Packages/React".to_owned(),
        ];
        let stubs = plan_stubs(&blocks, &prepared, &tree, &fixed, None, &listed);
        let stubbed: Vec<String> = stubs.modules.keys().map(|path| path.join("/")).collect();
        assert_eq!(
            stubbed,
            [
                "ReplicatedStorage/Packages/React",
                "ReplicatedStorage/Shared/Combat",
                "ReplicatedStorage/Shared/Shop"
            ]
        );
        let warned: Vec<&str> = stubs
            .warnings
            .iter()
            .filter_map(|d| d.symbol.as_deref())
            .collect();
        assert_eq!(warned, ["ReplicatedStorage/Shared/Combat"]);
        let types: BTreeMap<String, usize> = [("Item".to_owned(), 0), ("Box".to_owned(), 2)].into();
        assert_eq!(
            stub_module(&types),
            "-- Generated by gloss: a module no block or mount defines.\n\
             export type Box<T1, T2> = any\nexport type Item = any\nreturn (nil :: any)\n"
        );
    }

    #[test]
    fn ignore_globs_name_mounts_by_their_last_components() {
        let base =
            std::env::temp_dir().join(format!("gloss-example-test-ignore-{}", std::process::id()));
        fs::create_dir_all(base.join("Lib/src")).unwrap();
        fs::write(base.join("Lib/default.project.json"), "{}").unwrap();
        fs::write(base.join("Lib/Support.luau"), "return 1").unwrap();
        let mounts = vec![
            (
                segments("ReplicatedStorage/Packages/Lib"),
                base.join("Lib/default.project.json"),
            ),
            (
                segments("ReplicatedStorage/Shared/Support"),
                base.join("Lib/Support.luau"),
            ),
            (
                segments("ReplicatedStorage/Packages/Src"),
                base.join("Lib/src"),
            ),
        ];
        let globs = ignore_globs(&mounts);
        let _ = fs::remove_dir_all(&base);
        let base_name = base.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(
            globs,
            [
                "unchecked/**".to_owned(),
                "support/**".to_owned(),
                format!("**/{base_name}/Lib/**"),
                "**/Lib/Support.luau".to_owned(),
                "**/Lib/src/**".to_owned(),
            ]
        );
    }
}
