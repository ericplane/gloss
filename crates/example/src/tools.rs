//! Finding `luau-lsp`, `rojo` and the Roblox definitions file. A Rokit shim on `PATH` is
//! replaced by the binary the project pins, since tools run from a temporary directory.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::ExampleError;
use crate::paths::resolve;

/// A tool gloss runs, and where Rokit keeps it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Tool {
    /// The binary's name without extension, and the `[example]` key that sets it.
    pub name: &'static str,
    /// The owner directory in `~/.rokit/tool-storage`, lowercase.
    pub owner: &'static str,
    pub install: &'static str,
}

pub(crate) const LUAU_LSP: Tool = Tool {
    name: "luau-lsp",
    owner: "johnnymorganz",
    install: "rokit add JohnnyMorganz/luau-lsp",
};

pub(crate) const ROJO: Tool = Tool {
    name: "rojo",
    owner: "rojo-rbx",
    install: "rokit add rojo-rbx/rojo",
};

fn exe(name: &str) -> String {
    format!("{name}{}", env::consts::EXE_SUFFIX)
}

fn home() -> Option<PathBuf> {
    env::var_os("USERPROFILE")
        .filter(|_| cfg!(windows))
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
}

fn storage(tool: Tool) -> Option<PathBuf> {
    Some(
        home()?
            .join(".rokit")
            .join("tool-storage")
            .join(tool.owner)
            .join(tool.name),
    )
}

/// A version string such as `1.70.1`.
fn is_version(text: &str) -> bool {
    let text = text.strip_prefix('v').unwrap_or(text);
    !text.is_empty()
        && text
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

fn version_key(text: &str) -> Vec<u64> {
    text.strip_prefix('v')
        .unwrap_or(text)
        .split(['.', '-', '+'])
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

/// The binary of `version` in Rokit's tool storage, if installed.
fn stored(tool: Tool, version: &str) -> Option<PathBuf> {
    let version = version.strip_prefix('v').unwrap_or(version);
    let path = storage(tool)?.join(version).join(exe(tool.name));
    path.is_file().then_some(path)
}

/// The newest installed version in Rokit's tool storage.
fn newest_stored(tool: Tool) -> Option<PathBuf> {
    let dir = storage(tool)?;
    let mut versions: Vec<(Vec<u64>, PathBuf)> = fs::read_dir(&dir)
        .ok()?
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let version = entry.file_name().to_string_lossy().into_owned();
            let binary = entry.path().join(exe(tool.name));
            binary.is_file().then(|| (version_key(&version), binary))
        })
        .collect();
    versions.sort();
    versions.pop().map(|(_, path)| path)
}

/// The version pinned in a `rokit.toml`, `aftman.toml` or `foreman.toml` at or above `root`.
fn pinned_version(tool: Tool, root: &Path) -> Option<String> {
    for dir in root.ancestors() {
        for manifest in ["rokit.toml", "aftman.toml", "foreman.toml"] {
            let Ok(text) = fs::read_to_string(dir.join(manifest)) else {
                continue;
            };
            for line in text.lines() {
                let line = line.split('#').next().unwrap_or("");
                // `luau-lsp = "JohnnyMorganz/luau-lsp@1.70.1"`
                let Some((_, value)) = line.split_once('=') else {
                    continue;
                };
                let value = value.trim().trim_matches('"');
                let Some((spec, version)) = value.split_once('@') else {
                    continue;
                };
                let repo = spec.rsplit('/').next().unwrap_or("");
                if repo.eq_ignore_ascii_case(tool.name) {
                    return Some(version.trim().to_owned());
                }
            }
        }
    }
    None
}

fn is_rokit_shim(path: &Path) -> bool {
    let parent = path.parent();
    let grandparent = parent.and_then(Path::parent);
    parent.and_then(Path::file_name).is_some_and(|n| n == "bin")
        && grandparent
            .and_then(Path::file_name)
            .is_some_and(|n| n == ".rokit" || n == ".aftman")
}

/// Finds `tool` for the project at `root`, honoring the `[example]` setting.
pub(crate) fn find(
    tool: Tool,
    root: &Path,
    setting: Option<&str>,
) -> Result<PathBuf, ExampleError> {
    let mut searched = Vec::new();
    if let Some(setting) = setting {
        if is_version(setting) {
            if let Some(found) = stored(tool, setting) {
                return Ok(found);
            }
            let place = storage(tool)
                .map(|dir| dir.join(setting).display().to_string())
                .unwrap_or_else(|| "~/.rokit/tool-storage".to_owned());
            return Err(ExampleError::ToolNotFound {
                tool: tool.name,
                searched: vec![format!("version {setting} at {place}")],
                help: format!("install it with `{}@{setting}`", tool.install),
            });
        }
        let path = resolve(root, Path::new(setting));
        if path.is_file() {
            return Ok(path);
        }
        return Err(ExampleError::ToolNotFound {
            tool: tool.name,
            searched: vec![format!("{} (the `{}` setting)", path.display(), tool.name)],
            help: format!("fix the `{}` path in [example]", tool.name),
        });
    }
    searched.push(format!("`{}` on PATH", tool.name));
    if let Some(paths) = env::var_os("PATH") {
        for dir in env::split_paths(&paths) {
            let candidate = dir.join(exe(tool.name));
            if !candidate.is_file() {
                continue;
            }
            if !is_rokit_shim(&candidate) {
                return Ok(candidate);
            }
            if let Some(found) = pinned_version(tool, root).and_then(|v| stored(tool, &v)) {
                return Ok(found);
            }
        }
    }
    if let Some(found) = newest_stored(tool) {
        return Ok(found);
    }
    searched.push(match storage(tool) {
        Some(dir) => format!("{}/<version>/{}", dir.display(), exe(tool.name)),
        None => "~/.rokit/tool-storage".to_owned(),
    });
    Err(ExampleError::ToolNotFound {
        tool: tool.name,
        searched,
        help: format!(
            "install it with `{}`, or set `{} = \"path/to/{}\"` in [example]",
            tool.install, tool.name, tool.name
        ),
    })
}

/// Finds the Roblox definitions file from the setting or the default locations.
pub(crate) fn definitions(root: &Path, setting: Option<&Path>) -> Result<PathBuf, ExampleError> {
    let candidates = match setting {
        Some(path) => vec![resolve(root, path)],
        None => vec![
            root.join(".cache").join("globalTypes.d.luau"),
            root.join("globalTypes.d.luau"),
        ],
    };
    match candidates.iter().find(|p| p.is_file()) {
        Some(found) => Ok(found.clone()),
        None => Err(ExampleError::DefinitionsNotFound {
            searched: candidates,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_version("1.70.1") && is_version("v7.7.1") && !is_version("bin/luau-lsp"));
        assert!(version_key("1.70.1") > version_key("1.9.0"));
        assert!(is_rokit_shim(Path::new("/home/u/.rokit/bin/luau-lsp")));
        assert!(!is_rokit_shim(Path::new("/usr/bin/luau-lsp")));
    }

    #[test]
    fn manifest_pins() {
        let dir =
            std::env::temp_dir().join(format!("gloss-example-test-pin-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(
            dir.join("rokit.toml"),
            "[tools]\n# luau-lsp = \"x/luau-lsp@0.0.1\"\nrojo = \"rojo-rbx/rojo@7.7.1\"\nluau-lsp = \"JohnnyMorganz/luau-lsp@1.70.1\" # pinned\n",
        )
        .unwrap();
        let pin = pinned_version(LUAU_LSP, &dir.join("sub"));
        let rojo = pinned_version(ROJO, &dir);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(pin.as_deref(), Some("1.70.1"));
        assert_eq!(rojo.as_deref(), Some("7.7.1"));
    }

    #[test]
    fn missing_definitions_list_what_was_tried() {
        let err = definitions(Path::new("/nowhere"), None).unwrap_err();
        let ExampleError::DefinitionsNotFound { searched } = &err else {
            panic!("{err}")
        };
        assert_eq!(searched.len(), 2);
        assert!(err.to_string().contains("help: download"));
    }
}
