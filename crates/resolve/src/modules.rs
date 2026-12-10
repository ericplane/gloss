//! Require resolution with Rojo semantics: `X.luau` is the ModuleScript `X`, a folder holding
//! `init.luau` is a ModuleScript, and anything above the package mount is external. String
//! requires (`./`, `../`, `@self/`, `@alias/` through `.luaurc`) map onto the same tree.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::project::{is_luau, normalize};

/// Folder names that hold installed dependencies.
const DEPENDENCY_FOLDERS: &[&str] = &["Packages", "DevPackages", "ServerPackages", "_Index"];

/// A position in the instance tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Inst {
    /// A non-init module file.
    File(PathBuf),
    /// A folder (a ModuleScript when it holds `init.luau`).
    Dir(PathBuf),
    /// Outside the package (above the mount, a dependency, a service), as written so far.
    Outside(String),
}

/// Where a `require` leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    File(PathBuf),
    /// Another package or the engine.
    External(String),
    /// Could not be followed, and why.
    Failed(String),
}

pub(crate) struct Modules {
    /// The package mount (folder or file).
    tree: PathBuf,
    /// The repository root, where `.luaurc` lookup stops; alias targets outside it are external.
    repo: PathBuf,
    luaurc: HashMap<PathBuf, Option<HashMap<String, String>>>,
    /// Directory listings, for case-exact lookups on case-insensitive file systems.
    listings: RefCell<HashMap<PathBuf, Vec<String>>>,
}

impl Modules {
    pub(crate) fn new(tree: &Path, repo: &Path) -> Self {
        Modules {
            tree: tree.to_path_buf(),
            repo: repo.to_path_buf(),
            luaurc: HashMap::new(),
            listings: RefCell::new(HashMap::new()),
        }
    }

    /// True when `dir` holds an entry named exactly `name`.
    fn has_entry(&self, dir: &Path, name: &str) -> bool {
        let mut listings = self.listings.borrow_mut();
        let names = listings.entry(dir.to_path_buf()).or_insert_with(|| {
            std::fs::read_dir(dir)
                .map(|entries| {
                    entries.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect()
                })
                .unwrap_or_default()
        });
        names.iter().any(|n| n == name)
    }

    /// `script` for a module file.
    pub(crate) fn script(&self, file: &Path) -> Inst {
        let is_init = file.file_stem().is_some_and(|stem| stem == "init");
        match (is_init, file.parent()) {
            (true, Some(dir)) => Inst::Dir(dir.to_path_buf()),
            _ => Inst::File(file.to_path_buf()),
        }
    }

    fn is_mount(&self, path: &Path) -> bool {
        path == self.tree
    }

    fn inside(&self, path: &Path) -> bool {
        path.starts_with(&self.tree)
    }

    pub(crate) fn parent(&self, inst: Inst) -> Inst {
        match inst {
            Inst::File(file) => {
                if self.is_mount(&file) || !self.inside(&file) {
                    return Inst::Outside(format!("{}.Parent", describe_path(&file)));
                }
                match file.parent() {
                    Some(dir) => Inst::Dir(dir.to_path_buf()),
                    None => Inst::Outside("Parent".to_string()),
                }
            }
            Inst::Dir(dir) => {
                if self.is_mount(&dir) || !self.inside(&dir) {
                    return Inst::Outside(format!("{}.Parent", describe_path(&dir)));
                }
                match dir.parent() {
                    Some(parent) => Inst::Dir(parent.to_path_buf()),
                    None => Inst::Outside("Parent".to_string()),
                }
            }
            Inst::Outside(text) => Inst::Outside(format!("{text}.Parent")),
        }
    }

    pub(crate) fn child(&self, inst: Inst, name: &str) -> Result<Inst, String> {
        match inst {
            Inst::Dir(dir) => {
                if DEPENDENCY_FOLDERS.contains(&name) {
                    return Ok(Inst::Outside(format!("{}.{name}", describe_path(&dir))));
                }
                let mut hits = Vec::new();
                for ext in ["luau", "lua"] {
                    let file_name = format!("{name}.{ext}");
                    let file = dir.join(&file_name);
                    if file.is_file() && self.has_entry(&dir, &file_name) {
                        hits.push(Inst::File(file));
                        break;
                    }
                }
                let folder = dir.join(name);
                if folder.is_dir() && self.has_entry(&dir, name) {
                    hits.push(Inst::Dir(folder));
                }
                match hits.len() {
                    0 => Err(format!("no child {name} in {}", describe_path(&dir))),
                    1 => Ok(hits.swap_remove(0)),
                    _ => Err(format!("{name} is both a file and a folder in {}", describe_path(&dir))),
                }
            }
            Inst::File(file) => Err(format!(
                "{} is a module file and has no child {name}",
                describe_path(&file)
            )),
            Inst::Outside(text) => Ok(Inst::Outside(format!("{text}.{name}"))),
        }
    }

    /// The module file an instance stands for.
    pub(crate) fn module(&self, inst: Inst) -> Target {
        match inst {
            Inst::File(file) => {
                if is_luau(&file) {
                    Target::File(file)
                } else {
                    Target::Failed(format!("{} is not a Luau module", describe_path(&file)))
                }
            }
            Inst::Dir(dir) => {
                for init in ["init.luau", "init.lua"] {
                    let file = dir.join(init);
                    if file.is_file() {
                        return Target::File(file);
                    }
                }
                Target::Failed(format!("folder {} has no init.luau", describe_path(&dir)))
            }
            Inst::Outside(text) => Target::External(text),
        }
    }

    /// Resolves `require("<path>")` from `file`.
    pub(crate) fn string_require(&mut self, file: &Path, path: &str) -> Target {
        let mut parts = path.split('/').filter(|p| !p.is_empty()).peekable();
        let Some(&first) = parts.peek() else {
            return Target::Failed("empty require path".to_string());
        };
        let mut inst = match first {
            "." => self.parent(self.script(file)),
            ".." => self.parent(self.parent(self.script(file))),
            "@self" => self.script(file),
            alias if alias.starts_with('@') => {
                let rest: Vec<&str> = parts.skip(1).collect();
                return self.alias_require(file, &alias[1..], &rest);
            }
            _ => {
                return Target::Failed(format!(
                    "require path {path:?} does not start with ./, ../ or @"
                ));
            }
        };
        parts.next();
        let rest: Vec<&str> = parts.collect();
        let last = rest.len().saturating_sub(1);
        for (i, part) in rest.iter().enumerate() {
            inst = match *part {
                "." => inst,
                ".." => self.parent(inst),
                name => {
                    let name = if i == last { strip_extension(name) } else { name };
                    match self.child(inst, name) {
                        Ok(next) => next,
                        Err(problem) => return Target::Failed(problem),
                    }
                }
            };
        }
        self.module(inst)
    }

    fn alias_require(&mut self, file: &Path, alias: &str, rest: &[&str]) -> Target {
        let Some(base) = self.find_alias(file, alias) else {
            return Target::External(format!("@{alias} (no .luaurc alias)"));
        };
        let mut path = base;
        for part in rest {
            path.push(part);
        }
        let path = normalize(&path);
        if !path.starts_with(&self.repo)
            || path.components().any(|c| DEPENDENCY_FOLDERS.iter().any(|d| c.as_os_str() == *d))
        {
            return Target::External(format!("@{alias}/{}", rest.join("/")));
        }
        resolve_fs_module(&path)
            .map(Target::File)
            .unwrap_or_else(|| Target::Failed(format!("@{alias}/{} not found", rest.join("/"))))
    }

    /// The directory an alias names, from the nearest `.luaurc` that defines it.
    fn find_alias(&mut self, file: &Path, alias: &str) -> Option<PathBuf> {
        let alias = alias.to_lowercase();
        let mut dir = file.parent();
        while let Some(current) = dir {
            if let Some(aliases) = self.luaurc_aliases(current)
                && let Some(target) = aliases.get(&alias)
            {
                if target.starts_with('~') {
                    return Some(PathBuf::from(target)); // outside the repo: external
                }
                return Some(normalize(&current.join(target)));
            }
            if current == self.repo {
                break;
            }
            dir = current.parent();
        }
        None
    }

    fn luaurc_aliases(&mut self, dir: &Path) -> Option<&HashMap<String, String>> {
        let entry = self.luaurc.entry(dir.to_path_buf()).or_insert_with(|| {
            let text = std::fs::read_to_string(dir.join(".luaurc")).ok()?;
            let json: serde_json::Value = serde_json::from_str(&text).ok()?;
            let aliases = json.get("aliases")?.as_object()?;
            Some(
                aliases
                    .iter()
                    .filter_map(|(k, v)| v.as_str().map(|v| (k.to_lowercase(), v.to_string())))
                    .collect(),
            )
        });
        entry.as_ref()
    }
}

fn strip_extension(name: &str) -> &str {
    name.strip_suffix(".luau").or_else(|| name.strip_suffix(".lua")).unwrap_or(name)
}

/// `path.luau`, `path.lua`, `path/init.luau` or `path/init.lua`.
fn resolve_fs_module(path: &Path) -> Option<PathBuf> {
    if path.is_file() && is_luau(path) {
        return Some(path.to_path_buf());
    }
    let name = path.file_name()?.to_string_lossy().to_string();
    for ext in ["luau", "lua"] {
        let file = path.with_file_name(format!("{name}.{ext}"));
        if file.is_file() {
            return Some(file);
        }
    }
    for init in ["init.luau", "init.lua"] {
        let file = path.join(init);
        if file.is_file() {
            return Some(file);
        }
    }
    None
}

fn describe_path(path: &Path) -> String {
    let parts: Vec<String> = path
        .components()
        .rev()
        .take(2)
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    parts.into_iter().rev().collect::<Vec<_>>().join("/")
}
