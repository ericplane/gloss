//! End-to-end tests of `gloss sync` on the `sync` fixture: a split-mode package with a docs
//! folder holding an outdated signature block, an entry with none, and an orphan.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sync")
}

/// A temporary directory, removed when the test ends, pass or fail.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

/// Copies the fixture to a fresh temporary directory, so tests that write leave the repo alone.
fn scratch(test: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("gloss-sync-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    copy_dir(&fixture(), &dir);
    Scratch(dir)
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

fn read(dir: &Path, path: &str) -> String {
    fs::read_to_string(dir.join(path)).unwrap()
}

fn write(dir: &Path, path: &str, text: &str) {
    fs::write(dir.join(path), text).unwrap();
}

/// `gloss check` findings of `rule`, as `file:line message`.
fn findings(dir: &Path, rule: &str) -> Vec<String> {
    let output = gloss(dir, &["check", "--format", "json"]);
    let json: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["rule"] == rule)
        .map(|d| format!("{}:{} {}", d["file"].as_str().unwrap(), d["line"], d["message"].as_str().unwrap()))
        .collect()
}

const NET_AFTER: &str = "# `Net`

## Lifecycle

### `Net.Start`

```luau signature
function Net.Start(port: number): boolean
```
<!-- gloss: signature changed, was: function Net.Start(port: number) -->

Starts the server on a port.

### `Net.Flush`
```luau signature
function Net.Flush(): number
```
Flushes the queue.

### `Net.Strat`

A typo.

## Unsorted

### `Net.Stop`
```luau signature
function Net.Stop(reason: string)
```
";

const SERVER_AFTER: &str = "# `Server`

## Unsorted

### `Server.Kick`
```luau signature
function Server.Kick(player: Player, reason: string?)
```
";

#[test]
fn a_dry_run_shows_the_changes_and_writes_nothing() {
    let dir = scratch("dry");
    let before = read(&dir, "docs/api/Net.md");
    let output = gloss(&dir, &["sync"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let diff = stdout(&output);
    assert!(diff.contains("-function Net.Start(port: number)\n+function Net.Start(port: number): boolean"), "{diff}");
    assert!(diff.contains("+<!-- gloss: signature changed, was: function Net.Start(port: number) -->"), "{diff}");
    assert!(diff.contains("+++ b/docs/api/Server.md"), "{diff}");
    let summary = stderr(&output);
    assert!(
        summary.contains(
            "would write 2 signature blocks, 1 review marker and 3 stubs in 2 files; run with --write to apply"
        ),
        "{summary}"
    );
    // Orphans are listed with their suggestion, and kept.
    assert!(
        summary.contains(
            "docs/api/Net.md:17: `Net.Strat` names no item, so this entry documents nothing (did you mean `Net.Start`?)"
        ),
        "{summary}"
    );
    assert_eq!(read(&dir, "docs/api/Net.md"), before);
    assert!(!dir.join("docs/api/Server.md").exists());

    let output = gloss(&dir, &["sync", "--check", "-q"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn write_then_check_then_review() {
    let dir = scratch("write");
    let output = gloss(&dir, &["sync", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("wrote 2 signature blocks, 1 review marker and 3 stubs in 2 files"),
        "{}",
        stderr(&output)
    );
    assert_eq!(read(&dir, "docs/api/Net.md"), NET_AFTER);
    assert_eq!(read(&dir, "docs/api/Server.md"), SERVER_AFTER);

    // Stubs stay undocumented, the rewritten block stale until reviewed, and the orphan kept.
    assert_eq!(
        findings(&dir, "missing-docs"),
        [
            "src/init.luau:12 function `Net.Stop` has no description",
            "src/init.luau:23 namespace `Server` has no description",
            "src/init.luau:26 function `Server.Kick` has no description",
        ]
    );
    // At the review marker.
    assert_eq!(
        findings(&dir, "stale-signature"),
        ["docs/api/Net.md:10 `Net.Start` changed since its docs were reviewed (was `function Net.Start(port: number)`)"]
    );
    assert_eq!(findings(&dir, "orphan-doc").len(), 1);

    // A second run has nothing to do.
    let output = gloss(&dir, &["sync", "--check"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("nothing to change"), "{}", stderr(&output));

    // The code changes again before the review: the block follows, the marker keeps its `was`.
    let source = read(&dir, "src/init.luau").replace("function Net.Start(port: number): boolean", "function Net.Start(port: number, host: string): boolean");
    write(&dir, "src/init.luau", &source);
    assert_eq!(
        findings(&dir, "stale-signature"),
        [
            "docs/api/Net.md:7 `Net.Start` changed since its docs were written",
            "docs/api/Net.md:10 `Net.Start` changed since its docs were reviewed (was `function Net.Start(port: number)`)",
        ]
    );
    let output = gloss(&dir, &["sync", "--write"]);
    assert!(stderr(&output).contains("wrote 1 signature block in 1 file"), "{}", stderr(&output));
    let net = read(&dir, "docs/api/Net.md");
    assert!(net.contains("```luau signature\nfunction Net.Start(port: number, host: string): boolean\n```\n<!-- gloss: signature changed, was: function Net.Start(port: number) -->\n\nStarts"), "{net}");
    assert_eq!(net.matches("<!-- gloss:").count(), 1, "{net}");

    // Deleting the marker after rereading the text makes the entry current.
    write(&dir, "docs/api/Net.md", &net.replace("<!-- gloss: signature changed, was: function Net.Start(port: number) -->\n", ""));
    assert!(findings(&dir, "stale-signature").is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_reformatted_block_is_left_alone() {
    let dir = scratch("reformatted");
    let net = read(&dir, "docs/api/Net.md")
        .replace("function Net.Start(port: number)\n", "function Net.Start(\n\tport: number\n): boolean\n");
    write(&dir, "docs/api/Net.md", &net);
    let output = gloss(&dir, &["sync", "--write"]);
    assert!(stderr(&output).contains("wrote 1 signature block and 3 stubs in 2 files"), "{}", stderr(&output));
    assert!(read(&dir, "docs/api/Net.md").contains("function Net.Start(\n\tport: number\n): boolean\n```\n\nStarts"));
    assert!(findings(&dir, "stale-signature").is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn crlf_files_stay_crlf() {
    let dir = scratch("crlf");
    let net = read(&dir, "docs/api/Net.md").replace('\n', "\r\n");
    write(&dir, "docs/api/Net.md", &net);
    let output = gloss(&dir, &["sync", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let after = read(&dir, "docs/api/Net.md");
    assert_eq!(after, NET_AFTER.replace('\n', "\r\n"));
    // The new file follows its container's source file, which is LF.
    assert_eq!(read(&dir, "docs/api/Server.md"), SERVER_AFTER);
    let _ = fs::remove_dir_all(&dir);

    // A CRLF source file gives a CRLF docs file, whatever the folder's files use.
    let dir = scratch("crlf-source");
    let source = read(&dir, "src/init.luau").replace('\n', "\r\n");
    write(&dir, "src/init.luau", &source);
    let output = gloss(&dir, &["sync", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(read(&dir, "docs/api/Server.md"), SERVER_AFTER.replace('\n', "\r\n"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn inline_mode_adds_no_stubs() {
    let dir = scratch("inline");
    fs::remove_file(dir.join("gloss.toml")).unwrap();
    let output = gloss(&dir, &["sync", "--write"]);
    assert!(
        stderr(&output).contains("wrote 2 signature blocks and 1 review marker in 1 file"),
        "{}",
        stderr(&output)
    );
    assert!(!read(&dir, "docs/api/Net.md").contains("Unsorted"));
    assert!(!dir.join("docs/api/Server.md").exists());

    // With no docs folder there is nothing to do.
    fs::remove_dir_all(dir.join("docs")).unwrap();
    let output = gloss(&dir, &["sync", "--check"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(stderr(&output).contains("nothing to sync"), "{}", stderr(&output));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn split_mode_starts_a_docs_folder() {
    let dir = scratch("fresh");
    fs::remove_dir_all(dir.join("docs")).unwrap();
    let output = gloss(&dir, &["sync", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    // The `Net` title is only a stub, and `Net.Start`, documented in source, gets none.
    assert_eq!(
        read(&dir, "docs/api/Net.md"),
        "# `Net`\n\n## Unsorted\n\n\
         ### `Net.Stop`\n```luau signature\nfunction Net.Stop(reason: string)\n```\n\n\
         ### `Net.Flush`\n```luau signature\nfunction Net.Flush(): number\n```\n"
    );
    assert_eq!(read(&dir, "docs/api/Server.md"), SERVER_AFTER);
    assert!(findings(&dir, "orphan-doc").is_empty());
    assert!(findings(&dir, "conflict").is_empty());
    let output = gloss(&dir, &["sync", "--check"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let _ = fs::remove_dir_all(&dir);
}
