//! Path helpers.

use std::path::{Path, PathBuf};

/// `path` with `/` separators.
pub(crate) fn slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// `path` relative to `root` with `/` separators, or absolute (with `/`) outside it.
pub(crate) fn relative(root: &Path, path: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(rel) => slash(rel),
        Err(_) => slash(path),
    }
}

/// `path` resolved against `root` unless it is absolute.
pub(crate) fn resolve(root: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

/// A key for comparing paths: `/` separators, no `./` segments, lowercase on Windows.
pub(crate) fn compare_key(path: &str) -> String {
    let mut key = path.replace('\\', "/");
    while key.contains("/./") {
        key = key.replace("/./", "/");
    }
    let key = key.strip_prefix("./").map(str::to_owned).unwrap_or(key);
    if cfg!(windows) {
        key.to_lowercase()
    } else {
        key
    }
}

/// A file name made of `text`: ASCII letters and digits kept, everything else `_`.
pub(crate) fn file_stem(text: &str) -> String {
    let stem: String = text
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    stem.trim_matches('_').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_stems() {
        assert_eq!(compare_key("./a/./b\\c.luau"), compare_key("a/b/c.luau"));
        assert_eq!(
            file_stem("docs/guide/big-numbers.md"),
            "docs_guide_big_numbers_md"
        );
        assert_eq!(
            relative(Path::new("/r"), Path::new("/r/docs/a.md")),
            "docs/a.md"
        );
    }
}
