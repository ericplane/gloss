//! End-to-end tests of `gloss emit` with `[output.pesde]` on the `basic` fixture.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

/// The `basic` fixture in a fresh temp directory, with two guides and `config` as `gloss.toml`.
fn project(test: &str, config: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gloss-cli-pesde-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    copy_dir(&fixture("basic"), &dir);
    fs::write(dir.join("gloss.toml"), config).unwrap();
    fs::create_dir_all(dir.join("docs/guide")).unwrap();
    fs::write(
        dir.join("docs/guide/getting-started.md"),
        "# Getting started\n\nCall Basic:Greet, or [Basic.Greet]. Then read [more](more.md#details).\n\n\
         !!! tip \"Short\"\n    Keep it short.\n",
    )
    .unwrap();
    fs::write(dir.join("docs/guide/more.md"), "# More\n\n## Details\n").unwrap();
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

const CONFIG: &str = "[docs]\nguides = \"docs/guide\"\n\n[output.pesde]\ndir = \"dist/docs\"\n\
                      guides = [\"getting-started.md\"]\nsource-url = \"https://example.dev/blob/main/\"\nclean = true\n";

#[test]
fn emit_writes_the_docs_folder_and_check_covers_it() {
    let dir = project("docs", CONFIG);
    let first = gloss(&dir, &["emit"]);
    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    assert_eq!(
        files(&dir.join("dist/docs")),
        ["api/_category_.json", "api/basic.md", "api/types.md", "getting-started.md", "intro.md"]
    );
    let read = |path: &str| fs::read_to_string(dir.join("dist/docs").join(path)).unwrap();
    let guide = read("getting-started.md");
    assert!(guide.starts_with("---\nlabel: \"Getting started\"\nsidebar_position: 2\n---\n\n# Getting started\n"), "{guide}");
    assert!(guide.contains("Call Basic\\:Greet, or [`Basic.Greet`](api/basic.md#greet)."), "{guide}");
    assert!(guide.contains("[more](https://example.dev/blob/main/docs/guide/more.md#details)"), "{guide}");
    assert!(guide.contains("> [!TIP]\n> **Short**\n> Keep it short."), "{guide}");
    let api = read("api/basic.md");
    assert!(api.contains("```luau\nBasic.Greet(name: string): string\n```"), "{api}");
    assert_eq!(read("api/_category_.json"), "{\n  \"label\": \"API\",\n  \"position\": 3\n}\n");
    let intro = read("intro.md");
    assert!(intro.contains("- [Getting started](getting-started.md)"), "{intro}");

    let check = gloss(&dir, &["emit", "--check"]);
    assert_eq!(check.status.code(), Some(0), "{}{}", stdout(&check), stderr(&check));

    // A changed guide and a file gloss did not write are both reported, and fixed by emit.
    fs::write(dir.join("docs/guide/getting-started.md"), "# Getting started\n\nNew text.\n").unwrap();
    fs::write(dir.join("dist/docs/stray.md"), "# Stray\n").unwrap();
    let check = gloss(&dir, &["emit", "--check"]);
    assert_eq!(check.status.code(), Some(1));
    let listed = stdout(&check);
    assert!(listed.contains("would write dist/docs/getting-started.md"), "{listed}");
    assert!(listed.contains("would delete") && listed.contains("stray.md"), "{listed}");
    let again = gloss(&dir, &["emit"]);
    assert_eq!(again.status.code(), Some(0), "{}", stderr(&again));
    assert!(!dir.join("dist/docs/stray.md").exists());
    assert_eq!(gloss(&dir, &["emit", "--check"]).status.code(), Some(0));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_guide_can_be_the_intro() {
    let config = CONFIG.replace("guides = [\"getting-started.md\"]", "intro = \"getting-started.md\"\nguides = [\"more.md\"]");
    let dir = project("intro", &config);
    let output = gloss(&dir, &["emit"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        files(&dir.join("dist/docs")),
        ["api/_category_.json", "api/basic.md", "api/types.md", "intro.md", "more.md"]
    );
    let intro = fs::read_to_string(dir.join("dist/docs/intro.md")).unwrap();
    assert!(intro.starts_with("---\nlabel: \"Getting started\"\nsidebar_position: 1\n---\n"), "{intro}");
    assert!(intro.contains("[more](more.md#details)"), "{intro}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn bad_configs_are_refused() {
    let unknown = project("unknown", "[output.pesde]\ndir = \"dist/docs\"\nsidebar = \"x\"\n");
    let output = gloss(&unknown, &["emit"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("[output.pesde]") && stderr(&output).contains("sidebar"), "{}", stderr(&output));
    let _ = fs::remove_dir_all(&unknown);

    let missing = project("missing", &CONFIG.replace("getting-started.md", "nope.md"));
    let output = gloss(&missing, &["emit"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("there is no guide `nope.md` (docs/guide/nope.md)"), "{}", stderr(&output));
    let _ = fs::remove_dir_all(&missing);

    let inside = project("inside", &CONFIG.replace("dist/docs", "docs/guide/pesde"));
    let output = gloss(&inside, &["emit"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("into the guides folder ([docs] guides)"), "{}", stderr(&output));
    assert!(!inside.join("docs/guide/pesde").exists());
    let _ = fs::remove_dir_all(&inside);
}
