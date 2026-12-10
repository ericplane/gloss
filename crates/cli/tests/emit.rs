//! End-to-end tests of `gloss emit` on the `basic` fixture.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

/// The `basic` fixture in a fresh temporary directory, with `config` as its `gloss.toml`.
fn project(test: &str, config: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gloss-cli-emit-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    copy_dir(&fixture("basic"), &dir);
    fs::write(dir.join("gloss.toml"), config).unwrap();
    dir
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn gloss(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gloss"))
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n")
}

/// Every file below `dir`, relative to it, with `/` separators.
fn files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else { continue };
        for entry in entries.flatten() {
            if entry.file_type().unwrap().is_dir() {
                stack.push(entry.path());
            } else {
                let path = entry.path();
                out.push(path.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn emit_writes_the_site_and_check_reports_what_is_stale() {
    let dir = project("site", "[output.starlight]\ndir = \"site\"\nclean = true\n");
    let first = gloss(&dir, &["emit"]);
    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    let written = files(&dir.join("site"));
    assert!(!written.is_empty(), "nothing written");
    assert!(written.iter().all(|path| path.ends_with(".md")), "{written:?}");

    let check = gloss(&dir, &["emit", "--check"]);
    assert_eq!(check.status.code(), Some(0), "{}", stderr(&check));
    assert_eq!(stdout(&check), "");

    // A file gloss did not write, in the folder it owns: stale.
    fs::write(dir.join("site/stray.md"), "# Stray\n").unwrap();
    let check = gloss(&dir, &["emit", "--check"]);
    assert_eq!(check.status.code(), Some(1));
    assert!(stdout(&check).contains("would delete"), "{}", stdout(&check));
    assert!(dir.join("site/stray.md").exists(), "--check writes nothing");

    let again = gloss(&dir, &["emit"]);
    assert_eq!(again.status.code(), Some(0), "{}", stderr(&again));
    assert!(!dir.join("site/stray.md").exists());
    assert_eq!(files(&dir.join("site")), written);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn emit_never_cleans_the_project_folder() {
    let dir = project("root", "[output.markdown]\ndir = \".\"\nclean = true\n");
    let before = files(&dir);
    let output = gloss(&dir, &["emit"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("[output.markdown] dir must be a path inside the project, not \".\""),
        "{}",
        stderr(&output)
    );
    assert_eq!(files(&dir), before, "nothing written or deleted");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn emit_never_writes_into_the_docs_folder() {
    // `docs/api` is the default docs folder, so `gloss build` would read the pages as entries.
    let dir = project("docs", "[output.markdown]\ndir = \"docs/api\"\n");
    let output = gloss(&dir, &["emit"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("into the docs folder ([docs] api)"), "{}", stderr(&output));
    assert!(!dir.join("docs").exists());

    let moved = project(
        "docs-moved",
        "[docs]\napi = \"reference/entries\"\n\n[output.markdown]\ndir = \"docs/api\"\n",
    );
    let output = gloss(&moved, &["emit"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&moved);
}

#[test]
fn emit_never_writes_into_the_guides_or_cleans_sources() {
    let guides = project(
        "guides",
        "[docs]\nguides = \"docs\"\n\n[output.markdown]\ndir = \"docs/reference\"\n",
    );
    fs::create_dir_all(guides.join("docs")).unwrap();
    fs::write(guides.join("docs/intro.md"), "# Intro\n").unwrap();
    let output = gloss(&guides, &["emit"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("into the guides folder ([docs] guides)"), "{}", stderr(&output));

    let sources = project("sources", "[output.markdown]\ndir = \"src\"\nclean = true\n");
    let before = files(&sources);
    let output = gloss(&sources, &["emit"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("clean = true would delete the source file src/init.luau"),
        "{}",
        stderr(&output)
    );
    assert_eq!(files(&sources), before);
    let _ = fs::remove_dir_all(&guides);
    let _ = fs::remove_dir_all(&sources);
}

/// Files another tool put in the destination, or rewrote there, stay.
#[test]
fn emit_deletes_copies_whose_source_is_gone() {
    let dir = project(
        "copies",
        "[output.starlight]\ndir = \"site/content\"\n\n[output.starlight.copy]\n\"site/public/assets\" = \"theme\"\n",
    );
    let theme = dir.join("theme");
    let assets = dir.join("site/public/assets");
    fs::create_dir_all(theme.join("img/old")).unwrap();
    fs::write(theme.join("favicon.png"), "icon").unwrap();
    fs::write(theme.join("logo.svg"), "<svg/>").unwrap();
    fs::write(theme.join("img/old/card.png"), "card").unwrap();
    fs::write(theme.join("notes.txt"), "notes").unwrap();
    let first = gloss(&dir, &["emit"]);
    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    assert_eq!(files(&assets), [".gloss-copied", "favicon.png", "img/old/card.png", "logo.svg", "notes.txt"]);

    // Another tool writes a file, an empty folder, and over one of the copies.
    fs::write(assets.join("api.json"), "{}").unwrap();
    fs::create_dir_all(assets.join("cache")).unwrap();
    fs::write(assets.join("notes.txt"), "the other tool's notes").unwrap();
    // The sources: one renamed, a folder deleted, and the rewritten copy's source deleted.
    fs::rename(theme.join("favicon.png"), theme.join("signet-favicon.png")).unwrap();
    fs::remove_dir_all(theme.join("img")).unwrap();
    fs::remove_file(theme.join("notes.txt")).unwrap();

    let check = gloss(&dir, &["emit", "--check"]);
    assert_eq!(check.status.code(), Some(1), "{}", stderr(&check));
    let listed = stdout(&check).replace('\\', "/");
    assert!(listed.contains("would delete") && listed.contains("site/public/assets/favicon.png\n"), "{listed}");
    assert!(listed.contains("site/public/assets/img/old/card.png\n"), "{listed}");
    assert!(listed.contains("would copy") && listed.contains("site/public/assets/signet-favicon.png\n"), "{listed}");
    assert!(!listed.contains("notes.txt") && !listed.contains("api.json"), "{listed}");
    assert!(assets.join("favicon.png").exists(), "--check writes nothing");

    let again = gloss(&dir, &["emit"]);
    assert_eq!(again.status.code(), Some(0), "{}", stderr(&again));
    assert_eq!(files(&assets), [".gloss-copied", "api.json", "logo.svg", "notes.txt", "signet-favicon.png"]);
    assert!(!assets.join("img").exists(), "the folders the deleted copy was in go once empty");
    assert!(assets.join("cache").is_dir(), "an empty folder gloss did not empty stays");
    assert_eq!(fs::read_to_string(assets.join("notes.txt")).unwrap(), "the other tool's notes");
    let record = fs::read_to_string(assets.join(".gloss-copied")).unwrap();
    let listed: Vec<&str> = record.lines().filter(|line| !line.starts_with('#')).map(|line| &line[18..]).collect();
    assert_eq!(listed, ["logo.svg", "signet-favicon.png"], "{record}");

    let check = gloss(&dir, &["emit", "--check"]);
    assert_eq!(check.status.code(), Some(0), "{}{}", stdout(&check), stderr(&check));
    let _ = fs::remove_dir_all(&dir);
}
