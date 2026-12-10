//! The DataModel sourcemap luau-lsp resolves instance requires with, built natively from
//! Rojo 7's file rules, non-script instances included; binary and XML models need Rojo.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use globset::{Glob, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::ExampleError;
use crate::paths::slash;

/// One instance of the sourcemap, in Rojo's format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Node {
    pub name: String,
    #[serde(rename = "className")]
    pub class_name: String,
    #[serde(rename = "filePaths", default, skip_serializing_if = "Vec::is_empty")]
    pub file_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
}

impl Node {
    pub fn new(name: impl Into<String>, class_name: impl Into<String>) -> Node {
        Node {
            name: name.into(),
            class_name: class_name.into(),
            file_paths: Vec::new(),
            children: Vec::new(),
        }
    }

    pub fn with_file(mut self, path: &Path) -> Node {
        self.file_paths.push(slash(path));
        self
    }

    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    /// The node at `path` (segments below this node).
    pub fn find(&self, path: &[impl AsRef<str>]) -> Option<&Node> {
        let mut current = self;
        for segment in path {
            current = current.child(segment.as_ref())?;
        }
        Some(current)
    }

    /// The first Luau file of this node: the module a require of it loads.
    pub fn script_file(&self) -> Option<&str> {
        self.file_paths
            .iter()
            .map(String::as_str)
            .find(|p| p.ends_with(".luau") || p.ends_with(".lua"))
    }

    /// Inserts `leaf` at `path`, its own name last, creating containers on the way.
    /// Returns `false`, changing nothing, when an instance already has that name.
    pub fn graft(&mut self, path: &[String], mut leaf: Node) -> bool {
        let Some((last, parents)) = path.split_last() else {
            return false;
        };
        let mut current = self;
        for (depth, segment) in parents.iter().enumerate() {
            let index = match current.children.iter().position(|c| &c.name == segment) {
                Some(index) => index,
                None => {
                    let parent = if depth == 0 {
                        ""
                    } else {
                        parents[depth - 1].as_str()
                    };
                    current.children.push(Node::new(
                        segment.clone(),
                        container_class(depth, segment, parent),
                    ));
                    current.children.len() - 1
                }
            };
            current = &mut current.children[index];
        }
        if current.child(last).is_some() {
            return false;
        }
        leaf.name = last.clone();
        current.children.push(leaf);
        true
    }
}

/// A container's class: its own name for services and player script containers, else `Folder`.
fn container_class(depth: usize, name: &str, parent: &str) -> String {
    match (depth, parent, name) {
        (0, _, _) => name.to_owned(),
        (1, "StarterPlayer", "StarterPlayerScripts" | "StarterCharacterScripts") => name.to_owned(),
        _ => "Folder".to_owned(),
    }
}

/// Why [`mount`] could not build a node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MountError {
    /// A file needs Rojo (a binary or XML model).
    Unsupported(String),
    /// The mounted path does not exist.
    Missing(PathBuf),
    /// A project, model or meta file is not valid JSON, or cannot be read.
    Invalid(String),
}

/// The sourcemap node named `name` for a project file, directory or file.
/// `Ok(None)` for a file that is no instance, such as a `.md` file.
pub(crate) fn mount(name: &str, target: &Path) -> Result<Option<Node>, MountError> {
    let node = path_node(target, &Settings::default(), 0)?;
    Ok(node.map(|mut node| {
        node.name = name.to_owned();
        node
    }))
}

/// Settings inherited from the enclosing project file.
#[derive(Clone)]
struct Settings {
    legacy: bool,
    ignore: Option<(PathBuf, GlobSet)>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            legacy: true,
            ignore: None,
        }
    }
}

impl Settings {
    fn ignored(&self, path: &Path) -> bool {
        let Some((base, globs)) = &self.ignore else {
            return false;
        };
        match path.strip_prefix(base) {
            Ok(relative) => globs.is_match(slash(relative)),
            Err(_) => false,
        }
    }
}

const MAX_DEPTH: usize = 64;

/// The node for a `$path` target, named after the file; callers rename it.
fn path_node(path: &Path, settings: &Settings, depth: usize) -> Result<Option<Node>, MountError> {
    if depth > MAX_DEPTH {
        return Err(MountError::Invalid(format!(
            "{} nests too deeply",
            slash(path)
        )));
    }
    let file_name = file_name(path);
    if file_name.ends_with(".project.json") && path.is_file() {
        return project_node(path, depth).map(Some);
    }
    if path.is_dir() {
        let nested = path.join("default.project.json");
        if nested.is_file() {
            return project_node(&nested, depth).map(Some);
        }
        return dir_node(&file_name, path, settings, depth).map(Some);
    }
    if path.is_file() {
        return file_node(path, settings);
    }
    Err(MountError::Missing(path.to_path_buf()))
}

fn read_json(path: &Path) -> Result<Value, MountError> {
    let text = fs::read_to_string(path)
        .map_err(|e| MountError::Invalid(format!("{}: {e}", slash(path))))?;
    serde_json::from_str(&text).map_err(|e| MountError::Invalid(format!("{}: {e}", slash(path))))
}

fn project_node(path: &Path, depth: usize) -> Result<Node, MountError> {
    let project = read_json(path)?;
    let base = path.parent().unwrap_or(Path::new("")).to_path_buf();
    let mut builder = GlobSetBuilder::new();
    if let Some(globs) = project.get("globIgnorePaths").and_then(Value::as_array) {
        for glob in globs.iter().filter_map(Value::as_str) {
            let glob = Glob::new(glob).map_err(|e| {
                MountError::Invalid(format!("{}: globIgnorePaths: {e}", slash(path)))
            })?;
            builder.add(glob);
        }
    }
    let globs = builder
        .build()
        .map_err(|e| MountError::Invalid(format!("{}: globIgnorePaths: {e}", slash(path))))?;
    let settings = Settings {
        legacy: project
            .get("emitLegacyScripts")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        ignore: Some((base.clone(), globs)),
    };
    let name = project
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| file_name(path).trim_end_matches(".project.json").to_owned());
    let tree = project
        .get("tree")
        .and_then(Value::as_object)
        .ok_or_else(|| MountError::Invalid(format!("{}: no `tree`", slash(path))))?;
    let mut node = tree_node(&name, tree, &base, &settings, depth + 1)?
        .unwrap_or_else(|| Node::new(name.clone(), "Folder"));
    node.file_paths.push(slash(path));
    Ok(node)
}

/// A node of a project's `tree`.
fn tree_node(
    name: &str,
    tree: &Map<String, Value>,
    base: &Path,
    settings: &Settings,
    depth: usize,
) -> Result<Option<Node>, MountError> {
    if depth > MAX_DEPTH {
        return Err(MountError::Invalid(format!(
            "the tree of {name} nests too deeply"
        )));
    }
    let mut node = match tree.get("$path") {
        Some(value) => {
            let (target, optional) = match value {
                Value::String(target) => (target.as_str(), false),
                Value::Object(object) => match object.get("optional").and_then(Value::as_str) {
                    Some(target) => (target, true),
                    None => {
                        return Err(MountError::Invalid(format!("{name}: unknown `$path` form")));
                    }
                },
                _ => return Err(MountError::Invalid(format!("{name}: unknown `$path` form"))),
            };
            let full = base.join(target);
            if optional && !full.exists() {
                return Ok(None);
            }
            match path_node(&full, settings, depth + 1)? {
                Some(mut node) => {
                    node.name = name.to_owned();
                    node
                }
                None => Node::new(name, "Folder"),
            }
        }
        None => {
            let class = tree
                .get("$className")
                .and_then(Value::as_str)
                .unwrap_or("Folder");
            Node::new(name, class)
        }
    };
    if let Some(class) = tree.get("$className").and_then(Value::as_str)
        && tree.contains_key("$path")
        && node.class_name == "Folder"
    {
        node.class_name = class.to_owned();
    }
    for (key, value) in tree {
        if key.starts_with('$') {
            continue;
        }
        if let Some(child) = value.as_object()
            && let Some(child) = tree_node(key, child, base, settings, depth + 1)?
        {
            node.children.retain(|c| c.name != child.name);
            node.children.push(child);
        }
    }
    Ok(Some(node))
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `(stem, kind)` for a script file name: `Foo.server.luau` -> `("Foo", Some("server"))`.
fn script_name(file: &str) -> Option<(&str, Option<&str>)> {
    let stem = file
        .strip_suffix(".luau")
        .or_else(|| file.strip_suffix(".lua"))?;
    for kind in ["server", "client", "plugin"] {
        if let Some(base) = stem.strip_suffix(&format!(".{kind}"))
            && !base.is_empty()
        {
            return Some((base, Some(kind)));
        }
    }
    (!stem.is_empty()).then_some((stem, None))
}

fn script_class(kind: Option<&str>, legacy: bool) -> &'static str {
    match kind {
        Some("server") | Some("plugin") => "Script",
        Some("client") if legacy => "LocalScript",
        Some("client") => "Script",
        _ => "ModuleScript",
    }
}

fn dir_node(
    name: &str,
    path: &Path,
    settings: &Settings,
    depth: usize,
) -> Result<Node, MountError> {
    let mut entries: Vec<PathBuf> = fs::read_dir(path)
        .map_err(|e| MountError::Invalid(format!("{}: {e}", slash(path))))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    let mut node = Node::new(name, "Folder");
    let init = entries.iter().find(|p| {
        p.is_file() && script_name(&file_name(p)).is_some_and(|(stem, _)| stem == "init")
    });
    if let Some(init) = init {
        let file = file_name(init);
        let kind = script_name(&file).and_then(|(_, kind)| kind);
        node.class_name = script_class(kind, settings.legacy).to_owned();
        node.file_paths.push(slash(init));
    }
    let init_meta = path.join("init.meta.json");
    if init_meta.is_file() {
        let meta = read_json(&init_meta)?;
        if init.is_none()
            && let Some(class) = meta.get("className").and_then(Value::as_str)
        {
            node.class_name = class.to_owned();
        }
        node.file_paths.push(slash(&init_meta));
    }
    let mut metas = Vec::new();
    for entry in &entries {
        if Some(entry) == init || entry == &init_meta || settings.ignored(entry) {
            continue;
        }
        let file = file_name(entry);
        if entry.is_dir() {
            let child = match path_node(entry, settings, depth + 1)? {
                Some(child) => child,
                None => continue,
            };
            node.children.push(child);
        } else if let Some(stem) = file.strip_suffix(".meta.json") {
            metas.push((stem.to_owned(), entry.clone()));
        } else if file.ends_with(".project.json") {
            node.children.push(project_node(entry, depth + 1)?);
        } else if let Some(child) = file_node(entry, settings)? {
            node.children.push(child);
        }
    }
    // `Foo.meta.json` belongs to the instance `Foo`.
    for (stem, meta) in metas {
        if let Some(child) = node.children.iter_mut().find(|c| c.name == stem) {
            child.file_paths.push(slash(&meta));
        }
    }
    Ok(node)
}

fn file_node(path: &Path, settings: &Settings) -> Result<Option<Node>, MountError> {
    let file = file_name(path);
    if let Some((stem, kind)) = script_name(&file) {
        return Ok(Some(
            Node::new(stem, script_class(kind, settings.legacy)).with_file(path),
        ));
    }
    for suffix in [".model.json", ".model.jsonc"] {
        if let Some(stem) = file.strip_suffix(suffix) {
            let model = read_json(path)?;
            let mut node = model_node(stem, &model, 0)?;
            node.file_paths.push(slash(path));
            return Ok(Some(node));
        }
    }
    if file.ends_with(".rbxm") || file.ends_with(".rbxmx") {
        return Err(MountError::Unsupported(format!(
            "{} is a Roblox model file",
            slash(path)
        )));
    }
    if file.ends_with(".meta.json") || file.ends_with(".project.json") {
        return Ok(None);
    }
    for (suffix, class) in [
        (".json", "ModuleScript"),
        (".jsonc", "ModuleScript"),
        (".toml", "ModuleScript"),
        (".yaml", "ModuleScript"),
        (".yml", "ModuleScript"),
        (".txt", "StringValue"),
        (".csv", "LocalizationTable"),
    ] {
        if let Some(stem) = file.strip_suffix(suffix) {
            return Ok(Some(Node::new(stem, class).with_file(path)));
        }
    }
    Ok(None)
}

fn model_node(name: &str, model: &Value, depth: usize) -> Result<Node, MountError> {
    if depth > MAX_DEPTH {
        return Err(MountError::Invalid(format!(
            "the model {name} nests too deeply"
        )));
    }
    let field = |key: &str, legacy: &str| model.get(key).or_else(|| model.get(legacy));
    let class = field("className", "ClassName")
        .and_then(Value::as_str)
        .ok_or_else(|| MountError::Invalid(format!("the model {name} has no className")))?;
    let mut node = Node::new(name, class);
    if let Some(children) = field("children", "Children").and_then(Value::as_array) {
        for child in children {
            let child_name = child
                .get("name")
                .or_else(|| child.get("Name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            node.children
                .push(model_node(child_name, child, depth + 1)?);
        }
    }
    Ok(node)
}

/// One instance of a generated Rojo project tree.
#[derive(Default)]
struct ProjectEntry {
    class: Option<String>,
    path: Option<String>,
    children: std::collections::BTreeMap<String, ProjectEntry>,
}

impl ProjectEntry {
    fn to_json(&self) -> Value {
        let mut object = Map::new();
        if let Some(class) = &self.class {
            object.insert("$className".into(), Value::from(class.as_str()));
        }
        if let Some(path) = &self.path {
            object.insert("$path".into(), Value::from(path.as_str()));
        }
        for (name, child) in &self.children {
            object.insert(name.clone(), child.to_json());
        }
        Value::Object(object)
    }
}

/// The `tree` of a Rojo project that mounts each target at its DataModel path.
fn project_tree(mounts: &[(Vec<String>, PathBuf)]) -> Value {
    let mut root = ProjectEntry {
        class: Some("DataModel".to_owned()),
        ..ProjectEntry::default()
    };
    for (path, target) in mounts {
        let Some((last, parents)) = path.split_last() else {
            continue;
        };
        let mut current = &mut root;
        for (depth, segment) in parents.iter().enumerate() {
            let parent = if depth == 0 {
                ""
            } else {
                parents[depth - 1].as_str()
            };
            let class = container_class(depth, segment, parent);
            current = current
                .children
                .entry(segment.clone())
                .or_insert_with(|| ProjectEntry {
                    class: Some(class),
                    ..ProjectEntry::default()
                });
        }
        let leaf = current.children.entry(last.clone()).or_default();
        leaf.class = None;
        leaf.path = Some(slash(target));
    }
    root.to_json()
}

/// Builds the place for `mounts` with `rojo sourcemap`, working in `work`.
pub(crate) fn rojo_place(
    rojo: &Path,
    mounts: &[(Vec<String>, PathBuf)],
    work: &Path,
) -> Result<Node, ExampleError> {
    let project = work.join("place.project.json");
    let output = work.join("place.sourcemap.json");
    let text = serde_json::json!({ "name": "GlossExamples", "tree": project_tree(mounts) });
    fs::write(&project, text.to_string()).map_err(|e| ExampleError::io(&project, e))?;
    let result = Command::new(rojo)
        .arg("sourcemap")
        .arg(&project)
        .arg("--absolute")
        .arg("--include-non-scripts")
        .arg("--output")
        .arg(&output)
        .current_dir(work)
        .output()
        .map_err(|e| ExampleError::Sourcemap {
            message: format!("could not run {}: {e}", rojo.display()),
        })?;
    if !result.status.success() {
        let stderr = String::from_utf8_lossy(&result.stderr);
        let stdout = String::from_utf8_lossy(&result.stdout);
        return Err(ExampleError::Sourcemap {
            message: format!(
                "`rojo sourcemap` failed: {}{}",
                stdout.trim(),
                stderr.trim()
            ),
        });
    }
    let text = fs::read_to_string(&output).map_err(|e| ExampleError::io(&output, e))?;
    serde_json::from_str(&text).map_err(|e| ExampleError::Sourcemap {
        message: format!("`rojo sourcemap` wrote an unreadable sourcemap: {e}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/place")
    }

    /// A node with file paths relative to `base`, children sorted, for comparison.
    fn canon(node: &Node, base: &str) -> Node {
        let mut out = node.clone();
        out.file_paths = node
            .file_paths
            .iter()
            .map(|p| {
                p.strip_prefix(base)
                    .unwrap_or(p)
                    .trim_start_matches('/')
                    .to_owned()
            })
            .collect();
        out.children = node.children.iter().map(|c| canon(c, base)).collect();
        out.children.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    fn native_place(root: &Path) -> Node {
        let mut place = Node::new("GlossExamples", "DataModel");
        for (path, target) in [
            ("ReplicatedStorage/Packages/Lib", "lib/default.project.json"),
            ("ReplicatedStorage/Shared/Addon", "addon.luau"),
            ("StarterPlayer/StarterPlayerScripts/Plugin", "plugin"),
            ("ServerScriptService/LibDir", "lib"),
        ] {
            let segments: Vec<String> = path.split('/').map(str::to_owned).collect();
            let node = mount(segments.last().unwrap(), &root.join(target))
                .unwrap()
                .unwrap();
            assert!(place.graft(&segments, node));
        }
        place
    }

    /// The expected file is Rojo 7.7.1's output for the same mounts, with relative paths.
    #[test]
    fn native_generation_matches_rojo() {
        let root = fixture();
        let expected: Node = serde_json::from_str(
            &fs::read_to_string(root.join("expected.sourcemap.json")).unwrap(),
        )
        .unwrap();
        let actual = native_place(&root);
        let base = slash(&root);
        let mut expected = canon(&expected, "");
        expected.file_paths.clear();
        assert_eq!(canon(&actual, &base), expected);
    }

    #[test]
    fn binary_models_need_rojo() {
        let dir =
            std::env::temp_dir().join(format!("gloss-example-test-rbxm-{}", std::process::id()));
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/init.luau"), "return {}").unwrap();
        fs::write(dir.join("src/Thing.rbxm"), [0u8, 1, 2]).unwrap();
        let result = mount("Lib", &dir.join("src"));
        let _ = fs::remove_dir_all(&dir);
        assert!(
            matches!(result, Err(MountError::Unsupported(_))),
            "{result:?}"
        );
        assert!(matches!(
            mount("X", Path::new("definitely/not/here")),
            Err(MountError::Missing(_))
        ));
    }

    #[test]
    fn graft_creates_containers_and_refuses_duplicates() {
        let mut root = Node::new("Game", "DataModel");
        let path: Vec<String> = ["StarterPlayer", "StarterPlayerScripts", "Ui"]
            .map(String::from)
            .to_vec();
        assert!(root.graft(&path, Node::new("", "LocalScript")));
        assert!(!root.graft(&path, Node::new("", "ModuleScript")));
        let player = root.child("StarterPlayer").unwrap();
        assert_eq!(player.class_name, "StarterPlayer");
        assert_eq!(player.children[0].class_name, "StarterPlayerScripts");
        assert_eq!(root.find(&path).unwrap().class_name, "LocalScript");
        let deep: Vec<String> = ["ReplicatedStorage", "Shared", "Net", "Shop"]
            .map(String::from)
            .to_vec();
        assert!(root.graft(&deep, Node::new("", "ModuleScript")));
        assert_eq!(root.find(&deep[..3]).unwrap().class_name, "Folder");
    }

    #[test]
    fn a_project_of_non_script_instances_mounts() {
        let dir =
            std::env::temp_dir().join(format!("gloss-example-test-tools-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let project = dir.join("Tools.project.json");
        fs::write(
            &project,
            r#"{ "name": "Tools", "tree": { "$className": "Folder", "SpeedCoil": { "$className": "Tool" } } }"#,
        )
        .unwrap();
        let result = mount("Tools", &project);
        let _ = fs::remove_dir_all(&dir);
        let node = result.unwrap().unwrap();
        assert_eq!(node.class_name, "Folder");
        assert_eq!(node.child("SpeedCoil").unwrap().class_name, "Tool");
    }
}
