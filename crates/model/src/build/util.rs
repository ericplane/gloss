//! Small helpers: paths, names and manifest versions.

use std::path::Path;

use gloss_resolve::{Package, SourceKind};

/// `path` relative to `root` with `/` separators; a path outside `root` is kept whole.
pub(super) fn relative(root: &Path, path: &Path) -> String {
    if let Ok(rest) = path.strip_prefix(root) {
        return slashes(rest);
    }
    let absolute_root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    if let Ok(rest) = path.strip_prefix(&absolute_root) {
        return slashes(rest);
    }
    // Windows paths compare without regard to ASCII case.
    let full = slashes(path);
    let base = slashes(&absolute_root);
    let base = base.trim_end_matches('/');
    if !base.is_empty()
        && full.len() > base.len()
        && full.as_bytes().get(base.len()) == Some(&b'/')
        && full.as_bytes()[..base.len()].eq_ignore_ascii_case(base.as_bytes())
        && let Some(rest) = full.get(base.len() + 1..)
    {
        return rest.to_string();
    }
    full
}

fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// The parent and last segment of a public path, split at the last `.` or `:`.
pub(super) fn split_last(path: &str) -> Option<(&str, &str)> {
    let at = path.rfind(['.', ':'])?;
    Some((&path[..at], &path[at + 1..]))
}

/// The last segment of a path (the whole path when there is one segment).
pub(super) fn last_segment(path: &str) -> &str {
    split_last(path).map_or(path, |(_, last)| last)
}

/// A name without generic parameters or surrounding space: `Codec<T>` gives `Codec`.
pub(super) fn strip_generics(name: &str) -> &str {
    let name = name.trim();
    match name.find('<') {
        Some(at) => name[..at].trim_end(),
        None => name,
    }
}

/// A member path as written in docs, with `.` for every separator.
pub(super) fn dotted(path: &str) -> String {
    path.trim().replace(':', ".")
}

/// The package version: pesde's top-level `version`, else Wally's `[package] version`.
pub(super) fn manifest_version(package: &Package) -> Option<String> {
    let mut sources: Vec<_> = package
        .sources
        .iter()
        .filter(|source| matches!(source.kind, SourceKind::Pesde | SourceKind::Wally))
        .collect();
    sources.sort_by_key(|source| source.kind);
    for source in sources {
        let Ok(text) = std::fs::read_to_string(&source.manifest) else { continue };
        let section = match source.kind {
            SourceKind::Pesde => None,
            _ => Some("package"),
        };
        if let Some(version) = toml_string(&text, section, "version") {
            return Some(version);
        }
    }
    None
}

/// A quoted string `key = "..."` from a TOML table (`None` for the top level), read line by line.
fn toml_string(text: &str, table: Option<&str>, key: &str) -> Option<String> {
    let mut current: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            let name = line.trim_start_matches('[');
            let name = name.split(']').next().unwrap_or("").trim();
            current = Some(name.to_string());
            continue;
        }
        if current.as_deref() != table {
            continue;
        }
        let Some(rest) = line.strip_prefix(key) else { continue };
        let Some(value) = rest.trim_start().strip_prefix('=') else { continue };
        let value = value.trim();
        let Some(quote) = value.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            continue;
        };
        let inner = &value[1..];
        if let Some(end) = inner.find(quote) {
            return Some(inner[..end].to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_paths() {
        assert_eq!(split_last("Net.Server.Flush"), Some(("Net.Server", "Flush")));
        assert_eq!(split_last("Signal:Connect"), Some(("Signal", "Connect")));
        assert_eq!(split_last("Scribe.new().Server"), Some(("Scribe.new()", "Server")));
        assert_eq!(split_last("Net"), None);
        assert_eq!(last_segment("Net"), "Net");
    }

    #[test]
    fn strips_generics() {
        assert_eq!(strip_generics("Codec<T>"), "Codec");
        assert_eq!(strip_generics(" MapOf<K, V> "), "MapOf");
        assert_eq!(strip_generics("Plain"), "Plain");
    }

    #[test]
    fn reads_versions() {
        let pesde = "name = \"a/b\"\nversion = \"1.2.3\"\n[target]\nversion = \"9\"\n";
        assert_eq!(toml_string(pesde, None, "version").as_deref(), Some("1.2.3"));
        let wally = "[package]\nname = \"a/b\"\nversion = '0.4.0'\n";
        assert_eq!(toml_string(wally, Some("package"), "version").as_deref(), Some("0.4.0"));
        assert_eq!(toml_string(wally, None, "version"), None);
        assert_eq!(toml_string("versions = \"x\"", None, "version"), None);
    }

    #[test]
    fn relative_paths_use_slashes() {
        let root = Path::new("/repo");
        assert_eq!(relative(root, Path::new("/repo/src/init.luau")), "src/init.luau");
        assert_eq!(relative(root, Path::new("/elsewhere/x.luau")), "/elsewhere/x.luau");
    }
}
