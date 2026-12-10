//! `surface_with` reads overlay texts in place of the files on disk.

use std::path::{Path, PathBuf};

use gloss_resolve::{Overlay, load, surface, surface_with};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name)
}

fn paths(surface: &gloss_resolve::Surface) -> Vec<&str> {
    surface.items.iter().map(|item| item.path.as_str()).collect()
}

#[test]
fn overlay_text_replaces_the_file_on_disk() {
    let root = fixture("fallback");
    let project = load(&root);
    let package = &project.packages[0];
    assert_eq!(paths(&surface(package)), ["M", "M.only"]);

    // A key with `/` separators still matches the resolver's paths.
    let mut overlay = Overlay::new();
    overlay.insert(
        root.join("src/init.luau"),
        Some("local M = {}\nfunction M.only() end\nfunction M.added() end\nreturn M\n".to_owned()),
    );
    let edited = surface_with(package, &overlay);
    assert_eq!(paths(&edited), ["M", "M.only", "M.added"]);
    assert_eq!(paths(&surface(package)), ["M", "M.only"], "the disk is untouched");
}

#[test]
fn a_removed_file_reads_as_missing() {
    let root = fixture("fallback");
    let project = load(&root);
    let mut overlay = Overlay::new();
    overlay.insert(root.join("src").join("init.luau"), None);
    let edited = surface_with(&project.packages[0], &overlay);
    assert!(edited.items.iter().all(|item| item.path != "M.only"), "{:?}", paths(&edited));
    assert!(!edited.unresolved.is_empty(), "the entry could not be read");
}
