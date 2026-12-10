//! Finding the packages in a repository: `pesde.toml`, `wally.toml`, Rojo
//! `*.project.json` files, and `src/init.luau` as the last resort.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

/// Directories never searched for manifests (installed dependencies, tooling).
const SKIP_DIRS: &[&str] = &["node_modules", "Packages", "DevPackages", "ServerPackages", "_Index"];

/// How deep below the root manifests are searched for.
const MANIFEST_DEPTH: usize = 3;

/// Everything [`load`](crate::load) found in a repository.
#[derive(Debug, Clone, Serialize)]
pub struct Project {
    pub root: PathBuf,
    pub packages: Vec<Package>,
    /// Manifests that did not produce a package, and why.
    pub notes: Vec<Note>,
}

/// One requirable package: an entry module and the Rojo tree it lives in.
#[derive(Debug, Clone, Serialize)]
pub struct Package {
    /// The best name the manifests give: pesde, then Wally, then Rojo.
    pub name: String,
    /// The repository root `load` was called with.
    pub root: PathBuf,
    /// The module file whose `return` is the package's public value.
    pub entry: PathBuf,
    /// The mount `script.Parent` cannot climb above: the entry's folder, or a single-file entry.
    pub tree: PathBuf,
    /// Every manifest that points at this entry.
    pub sources: Vec<Source>,
}

impl Package {
    /// The last segment of the name (`signet` for `ericplane/signet`).
    pub fn short_name(&self) -> &str {
        self.name.rsplit('/').next().unwrap_or(&self.name)
    }

    /// Every `.luau`/`.lua` file in the package tree, sorted.
    pub fn files(&self) -> Vec<PathBuf> {
        if self.tree.is_file() {
            return vec![self.tree.clone()];
        }
        let mut files = Vec::new();
        let walker = ignore::WalkBuilder::new(&self.tree)
            .filter_entry(|entry| {
                let name = entry.file_name().to_string_lossy();
                !SKIP_DIRS.contains(&name.as_ref())
            })
            .build();
        for entry in walker.flatten() {
            let path = entry.path();
            if is_luau(path) && path.is_file() {
                files.push(normalize(path));
            }
        }
        files.sort();
        files
    }
}

/// A manifest that names a package.
#[derive(Debug, Clone, Serialize)]
pub struct Source {
    pub kind: SourceKind,
    pub manifest: PathBuf,
    /// The name this manifest gives the package.
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum SourceKind {
    /// `pesde.toml` `[target] lib`.
    Pesde,
    /// `wally.toml`, entry from the sibling `default.project.json` or `init.luau`.
    Wally,
    /// A Rojo project whose `tree.$path` is a module.
    Rojo,
    /// A module inside a Rojo project whose tree is a folder of modules.
    RojoChild,
    /// No manifest: `src/init.luau`.
    Fallback,
}

#[derive(Debug, Clone, Serialize)]
pub struct Note {
    pub manifest: PathBuf,
    pub message: String,
}

pub(crate) fn is_luau(path: &Path) -> bool {
    matches!(path.extension().and_then(|e| e.to_str()), Some("luau" | "lua"))
}

/// Lexically resolves `.` and `..` (no filesystem access, no `\\?\` prefixes).
pub(crate) fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Makes `path` absolute (against the current directory) and normalized.
pub(crate) fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        normalize(path)
    } else {
        let cwd = std::env::current_dir().unwrap_or_default();
        normalize(&cwd.join(path))
    }
}

/// The `(entry, tree)` of a mounted path: a Luau file, or a folder holding `init.luau`.
pub(crate) fn module_at(path: &Path) -> Option<(PathBuf, PathBuf)> {
    if path.is_file() {
        return is_luau(path).then(|| (path.to_path_buf(), path.to_path_buf()));
    }
    if path.is_dir() {
        for init in ["init.luau", "init.lua"] {
            let candidate = path.join(init);
            if candidate.is_file() {
                return Some((candidate, path.to_path_buf()));
            }
        }
    }
    None
}

struct Found {
    kind: SourceKind,
    manifest: PathBuf,
    /// The node path inside a Rojo folder tree (`Packages/Scribe`), else empty.
    key: String,
    name: String,
    entry: PathBuf,
    tree: PathBuf,
    depth: usize,
}

/// Finds every package in the repository at `root`.
pub fn load(root: impl AsRef<Path>) -> Project {
    let root = absolute(root.as_ref());
    let mut found: Vec<Found> = Vec::new();
    let mut notes: Vec<Note> = Vec::new();
    if !root.is_dir() {
        notes.push(Note { manifest: root.clone(), message: "not a directory".to_string() });
        return Project { root, packages: Vec::new(), notes };
    }

    let walker = ignore::WalkBuilder::new(&root)
        .max_depth(Some(MANIFEST_DEPTH))
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            !SKIP_DIRS.contains(&name.as_ref())
        })
        .build();
    let mut manifests: Vec<(PathBuf, usize)> = walker
        .flatten()
        .filter(|entry| entry.file_type().is_some_and(|t| t.is_file()))
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy();
            name == "pesde.toml" || name == "wally.toml" || name.ends_with(".project.json")
        })
        .map(|entry| (normalize(entry.path()), entry.depth()))
        .collect();
    manifests.sort();

    for (manifest, depth) in &manifests {
        let file_name = manifest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let result = if file_name == "pesde.toml" {
            pesde(manifest, *depth)
        } else if file_name == "wally.toml" {
            wally(manifest, *depth)
        } else {
            rojo(manifest, *depth)
        };
        match result {
            Ok(mut list) => found.append(&mut list),
            Err(message) => notes.push(Note { manifest: manifest.clone(), message }),
        }
    }

    unbundle(&mut found, &mut notes);

    if found.is_empty() {
        for candidate in [root.join("src"), root.clone()] {
            if let Some((entry, tree)) = module_at(&candidate) {
                let name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                found.push(Found {
                    kind: SourceKind::Fallback,
                    manifest: entry.clone(),
                    key: String::new(),
                    name,
                    entry,
                    tree,
                    depth: 0,
                });
                break;
            }
        }
    }

    // One package per entry file; the manifests that agree are merged.
    let mut by_entry: BTreeMap<PathBuf, Vec<Found>> = BTreeMap::new();
    for item in found {
        by_entry.entry(item.entry.clone()).or_default().push(item);
    }
    let mut packages: Vec<(usize, Package)> = by_entry
        .into_values()
        .map(|mut group| {
            group.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.depth.cmp(&b.depth)));
            let best = &group[0];
            let depth = group.iter().map(|f| f.depth).min().unwrap_or(0);
            // The tree is the largest mount among the sources (a folder beats a file).
            let tree = group
                .iter()
                .map(|f| f.tree.clone())
                .max_by_key(|t| (t.is_dir(), std::cmp::Reverse(t.components().count())))
                .unwrap_or_else(|| best.tree.clone());
            let package = Package {
                name: best.name.clone(),
                root: root.clone(),
                entry: best.entry.clone(),
                tree,
                sources: group
                    .iter()
                    .map(|f| Source { kind: f.kind, manifest: f.manifest.clone(), name: f.name.clone() })
                    .collect(),
            };
            (depth, package)
        })
        .collect();
    packages.sort_by(|(da, a), (db, b)| {
        let ka = a.sources.iter().map(|s| s.kind).min();
        let kb = b.sources.iter().map(|s| s.kind).min();
        da.cmp(db).then(ka.cmp(&kb)).then(a.entry.cmp(&b.entry))
    });
    Project { root, packages: packages.into_iter().map(|(_, p)| p).collect(), notes }
}

/// Drops the other children of a Rojo folder tree that mounts another manifest's package
/// (a bundle), with a [`Note`] for each bundle.
fn unbundle(found: &mut Vec<Found>, notes: &mut Vec<Note>) {
    let primary: BTreeSet<PathBuf> =
        found.iter().filter(|f| f.kind != SourceKind::RojoChild).map(|f| f.entry.clone()).collect();
    let bundles: BTreeSet<PathBuf> = found
        .iter()
        .filter(|f| f.kind == SourceKind::RojoChild && primary.contains(&f.entry))
        .map(|f| f.manifest.clone())
        .collect();
    if bundles.is_empty() {
        return;
    }
    // The name the package will get: the best source for that entry.
    let package_name = |entry: &Path| -> String {
        found
            .iter()
            .filter(|f| f.entry == entry && f.kind != SourceKind::RojoChild)
            .min_by(|a, b| a.kind.cmp(&b.kind).then(a.depth.cmp(&b.depth)))
            .map(|f| f.name.clone())
            .unwrap_or_default()
    };
    for manifest in &bundles {
        let children = found.iter().filter(|f| &f.manifest == manifest && f.kind == SourceKind::RojoChild);
        let (kept, skipped): (Vec<&Found>, Vec<&Found>) = children.partition(|f| primary.contains(&f.entry));
        if skipped.is_empty() {
            continue;
        }
        let kept: Vec<String> = kept.iter().map(|f| format!("{} at {}", package_name(&f.entry), f.key)).collect();
        let skipped: Vec<&str> = skipped.iter().map(|f| f.key.as_str()).collect();
        notes.push(Note {
            manifest: manifest.clone(),
            message: format!(
                "bundle: mounts the package {}, so its other children are not packages: {}",
                kept.join(", "),
                skipped.join(", ")
            ),
        });
    }
    found.retain(|f| f.kind != SourceKind::RojoChild || !bundles.contains(&f.manifest) || primary.contains(&f.entry));
}

fn read_toml(path: &Path) -> Result<toml::Table, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("unreadable: {e}"))?;
    text.parse::<toml::Table>().map_err(|e| format!("invalid TOML: {e}"))
}

fn pesde(manifest: &Path, depth: usize) -> Result<Vec<Found>, String> {
    let table = read_toml(manifest)?;
    let dir = manifest.parent().unwrap_or(Path::new("."));
    let name = table.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let lib = table
        .get("target")
        .and_then(|t| t.get("lib"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| "pesde.toml has no [target] lib".to_string())?;
    let entry = normalize(&dir.join(lib));
    if !entry.is_file() {
        return Err(format!("[target] lib {lib} does not exist"));
    }
    let tree = tree_for_entry(&entry);
    Ok(vec![Found {
        kind: SourceKind::Pesde,
        manifest: manifest.to_path_buf(),
        key: String::new(),
        name,
        entry,
        tree,
        depth,
    }])
}

fn wally(manifest: &Path, depth: usize) -> Result<Vec<Found>, String> {
    let table = read_toml(manifest)?;
    let dir = manifest.parent().unwrap_or(Path::new("."));
    let name = table
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    // The module comes from `default.project.json`, else the folder itself is the module.
    let project = dir.join("default.project.json");
    if project.is_file()
        && let Ok(mounts) = rojo_mounts(&project, 0)
        && let Some((_, path)) = mounts.into_iter().next()
        && let Some((entry, tree)) = module_at(&path)
    {
        return Ok(vec![Found {
            kind: SourceKind::Wally,
            manifest: manifest.to_path_buf(),
            key: String::new(),
            name,
            entry,
            tree,
            depth,
        }]);
    }
    match module_at(dir) {
        Some((entry, tree)) => Ok(vec![Found {
            kind: SourceKind::Wally,
            manifest: manifest.to_path_buf(),
            key: String::new(),
            name,
            entry,
            tree,
            depth,
        }]),
        None => Err("wally.toml has no default.project.json module and no init.luau".to_string()),
    }
}

fn rojo(manifest: &Path, depth: usize) -> Result<Vec<Found>, String> {
    let mounts = rojo_mounts(manifest, 0)?;
    let direct = mounts.len() == 1 && mounts[0].0.is_empty();
    let project_name = project_name(manifest);
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for (key, path) in mounts {
        match module_at(&path) {
            Some((entry, tree)) => found.push(Found {
                kind: if direct { SourceKind::Rojo } else { SourceKind::RojoChild },
                manifest: manifest.to_path_buf(),
                name: if key.is_empty() { project_name.clone() } else { format!("{project_name}/{key}") },
                key,
                entry,
                tree,
                depth,
            }),
            None => missing.push(format!("{} -> {}", if key.is_empty() { "tree" } else { &key }, path.display())),
        }
    }
    if found.is_empty() {
        return Err(if missing.is_empty() {
            "Rojo project mounts no module".to_string()
        } else {
            format!("Rojo project mounts no module: {}", missing.join(", "))
        });
    }
    Ok(found)
}

fn project_name(manifest: &Path) -> String {
    std::fs::read_to_string(manifest)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|json| json.get("name").and_then(|n| n.as_str()).map(str::to_string))
        .unwrap_or_else(|| {
            manifest
                .file_name()
                .map(|n| n.to_string_lossy().trim_end_matches(".project.json").to_string())
                .unwrap_or_default()
        })
}

/// The `(node path, file path)` pairs a Rojo project mounts, the node path empty for the tree's
/// own `$path`. A place (`DataModel`) is an error.
pub(crate) fn rojo_mounts(manifest: &Path, nesting: u32) -> Result<Vec<(String, PathBuf)>, String> {
    if nesting > 4 {
        return Err("Rojo projects nest too deeply".to_string());
    }
    let text = std::fs::read_to_string(manifest).map_err(|e| format!("unreadable: {e}"))?;
    let json: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("invalid JSON: {e}"))?;
    let tree = json.get("tree").ok_or_else(|| "Rojo project has no tree".to_string())?;
    let dir = manifest.parent().unwrap_or(Path::new("."));
    if tree.get("$className").and_then(|c| c.as_str()) == Some("DataModel") {
        return Err("place project (tree is a DataModel), not a package".to_string());
    }
    let mut mounts = Vec::new();
    collect_mounts(tree, dir, String::new(), nesting, &mut mounts, 0);
    Ok(mounts)
}

fn json_path(node: &serde_json::Value) -> Option<&str> {
    match node.get("$path")? {
        serde_json::Value::String(path) => Some(path),
        serde_json::Value::Object(object) => object.get("optional").and_then(|v| v.as_str()),
        _ => None,
    }
}

fn collect_mounts(
    node: &serde_json::Value,
    dir: &Path,
    key: String,
    nesting: u32,
    out: &mut Vec<(String, PathBuf)>,
    depth: u32,
) {
    if depth > 6 {
        return;
    }
    if let Some(path) = json_path(node) {
        let target = normalize(&dir.join(path));
        if target.to_string_lossy().ends_with(".project.json") {
            if let Ok(inner) = rojo_mounts(&target, nesting + 1) {
                for (inner_key, path) in inner {
                    let joined = match (key.is_empty(), inner_key.is_empty()) {
                        (_, true) => key.clone(),
                        (true, false) => inner_key,
                        (false, false) => format!("{key}/{inner_key}"),
                    };
                    out.push((joined, path));
                }
            }
        } else {
            out.push((key, target));
        }
        return;
    }
    let Some(object) = node.as_object() else { return };
    for (child_key, child) in object {
        if child_key.starts_with('$') || !child.is_object() {
            continue;
        }
        let joined = if key.is_empty() { child_key.clone() } else { format!("{key}/{child_key}") };
        collect_mounts(child, dir, joined, nesting, out, depth + 1);
    }
}

/// The tree of an entry named directly (pesde `lib`): its folder for `init.luau`, else the file.
fn tree_for_entry(entry: &Path) -> PathBuf {
    let is_init = entry
        .file_stem()
        .is_some_and(|stem| stem == "init" || stem.to_string_lossy().starts_with("init."));
    match (is_init, entry.parent()) {
        (true, Some(parent)) => parent.to_path_buf(),
        _ => entry.to_path_buf(),
    }
}
