//! End-to-end tests of `slim`, `fix` and the `[docs]` table `init` writes.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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

/// A Rojo project for the package `Lib` in a fresh temporary directory, with `files` (path, text).
fn project(test: &str, files: &[(&str, &str)]) -> Scratch {
    let dir = std::env::temp_dir().join(format!("gloss-edit-cli-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("default.project.json"), "{\"name\": \"Lib\", \"tree\": {\"$path\": \"src\"}}\n").unwrap();
    for (path, text) in files {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    Scratch(dir)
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

/// The `gloss build` model without provenance, as `slim` compares it.
fn model_content(dir: &Path) -> serde_json::Value {
    let output = gloss(dir, &["build"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let mut json: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    fn strip(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                for key in ["code", "doc", "summary_comment", "note", "file", "line", "end_line"] {
                    map.remove(key);
                }
                map.values_mut().for_each(strip);
            }
            serde_json::Value::Array(values) => values.iter_mut().for_each(strip),
            _ => {}
        }
    }
    for package in json["packages"].as_array_mut().unwrap() {
        for key in ["entry", "unresolved", "issues"] {
            package.as_object_mut().unwrap().remove(key);
        }
        for item in package["items"].as_object_mut().unwrap().values_mut() {
            strip(item);
        }
    }
    json["packages"].take()
}

const SLIM_SOURCE: &str = "\
--[=[
	@class Lib

	A small library for slim tests.
]=]
local Lib = {}

--[=[
	@within Lib
	@function Start
	@param port number
	@return boolean

	Starts the server on `port`.
]=]
-- Starts listening on a port.
function Lib.Start(port: number): boolean
	return port > 0
end

--[=[
	@within Lib
	@function Stop
]=]
function Lib.Stop()
end

--- @within Lib
--- @function Count
---
--- Counts the things.
function Lib.Count(): number
	return 0
end

--[=[
	Moves by an offset.

	@param dx number -- How far right.
	@param dy number
]=]
function Lib.Move(dx: number, dy: number)
end

return Lib
";

const SLIM_RESULT: &str = "\
--[=[
	@class Lib

	A small library for slim tests.
]=]
local Lib = {}

--[=[
	Starts the server on `port`.
]=]
-- Starts listening on a port.
function Lib.Start(port: number): boolean
	return port > 0
end

function Lib.Stop()
end

--- Counts the things.
function Lib.Count(): number
	return 0
end

--[=[
	Moves by an offset.

	@param dx -- How far right.
]=]
function Lib.Move(dx: number, dy: number)
end

return Lib
";

#[test]
fn slim_dry_run_shows_the_deletions_and_writes_nothing() {
    let dir = project("slim-dry", &[("src/init.luau", SLIM_SOURCE)]);
    let output = gloss(&dir, &["slim"]);
    let (out, err) = (stdout(&output), stderr(&output));
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert!(out.starts_with("--- a/src/init.luau\n+++ b/src/init.luau\n@@ "), "{out}");
    assert!(out.contains("\n-\t@within Lib\n-\t@function Start\n-\t@param port number\n"), "{out}");
    assert!(
        out.contains("\n-\t@param dx number -- How far right.\n-\t@param dy number\n+\t@param dx -- How far right.\n"),
        "{out}"
    );
    // 13 lines: 9 tags, Start's blank line, Count's bare `---` and Stop's two delimiters.
    assert_eq!(
        err,
        "would delete 13 lines (9 tags, 2 blank lines, 1 emptied block) and 1 restated type in 1 file; \
         run with --write to apply\n"
    );
    assert_eq!(read(&dir, "src/init.luau"), SLIM_SOURCE, "a dry run writes nothing");

    let quiet = gloss(&dir, &["slim", "-q"]);
    assert_eq!(stdout(&quiet), "", "-q prints only the summary");
    assert!(stderr(&quiet).starts_with("would delete 13 lines"), "{}", stderr(&quiet));

    let check = gloss(&dir, &["slim", "--check"]);
    assert_eq!(check.status.code(), Some(1), "--check fails when there is work");
    assert_eq!(read(&dir, "src/init.luau"), SLIM_SOURCE);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn slim_write_deletes_restated_tags_and_keeps_the_model() {
    let dir = project("slim-write", &[("src/init.luau", SLIM_SOURCE)]);
    let before = model_content(&dir);
    let output = gloss(&dir, &["slim", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "", "--write prints no diff");
    assert!(stderr(&output).starts_with("deleted 13 lines (9 tags"), "{}", stderr(&output));
    assert_eq!(read(&dir, "src/init.luau"), SLIM_RESULT);
    assert_eq!(model_content(&dir), before, "the docs model is unchanged");

    let again = gloss(&dir, &["slim", "--check"]);
    assert_eq!(again.status.code(), Some(0), "{}", stderr(&again));
    assert_eq!(stderr(&again), "nothing to change\n");

    fs::write(dir.join("gloss.toml"), "[check]\nredundant-tag = \"warn\"\n").unwrap();
    let check = gloss(&dir, &["check", "--format", "json"]);
    let json: serde_json::Value = serde_json::from_str(&stdout(&check)).unwrap();
    let fixable: Vec<&serde_json::Value> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["rule"] == "redundant-tag" && !d["fix"].is_null())
        .collect();
    assert!(fixable.is_empty(), "{fixable:?}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn slim_keeps_crlf_and_the_bom() {
    let source = format!("\u{feff}{}", SLIM_SOURCE.replace('\n', "\r\n"));
    let dir = project("slim-crlf", &[("src/init.luau", &source)]);
    let output = gloss(&dir, &["slim", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let expected = format!("\u{feff}{}", SLIM_RESULT.replace('\n', "\r\n"));
    assert_eq!(read(&dir, "src/init.luau"), expected);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn slim_hover_lines() {
    let dir = project("slim-hover", &[("src/init.luau", SLIM_SOURCE)]);
    let before = model_content(&dir);
    let output = gloss(&dir, &["slim", "--hover-lines", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("1 hover line"), "{}", stderr(&output));
    let text = read(&dir, "src/init.luau");
    assert!(!text.contains("-- Starts listening on a port."), "{text}");
    assert!(text.contains("]=]\nfunction Lib.Start(port: number): boolean\n"), "{text}");
    assert_eq!(model_content(&dir), before);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn slim_keeps_a_block_with_prose_on_its_first_line() {
    let source = "\
local Lib = {}

--[=[ Stops it.
	@within Lib
	@function Stop
]=]
function Lib.Stop()
end

return Lib
";
    let dir = project("slim-opener", &[("src/init.luau", source)]);
    let before = model_content(&dir);
    let output = gloss(&dir, &["slim", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(read(&dir, "src/init.luau"), source.replace("\t@within Lib\n\t@function Stop\n", ""));
    assert_eq!(model_content(&dir), before);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn slim_keeps_a_param_whose_deletion_would_move_another() {
    // Deleting the restated `@param a` would hand `second`'s description to `a`, so no fix.
    let source = "\
local Lib = {}

--[=[
	Starts it.
	@param a number
	@param second string -- The second one.
]=]
function Lib.Start(a: number, b: string)
end

return Lib
";
    let dir = project("slim-verify", &[("src/init.luau", source)]);
    let before = model_content(&dir);
    let output = gloss(&dir, &["slim", "--write"]);
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert!(err.contains("nothing to change"), "{err}");
    assert_eq!(stdout(&output), "");
    assert_eq!(read(&dir, "src/init.luau"), source);
    assert_eq!(model_content(&dir), before);
    let _ = fs::remove_dir_all(&dir);
}

const FIX_SOURCE: &str = "\
--[=[
	@class Lib

	A library.
]=]
local Lib = {}

--- Greets someone.
--- @param who string -- Who to greet.
function Lib.Greet(name: string): string
	return name
end

-- Counts the things.
function Lib.Count(): number
	return 0
end

return Lib
";

#[test]
fn fix_applies_safe_fixes_and_suggested_ones_on_request() {
    let dir = project("fix", &[("src/init.luau", FIX_SOURCE)]);
    let output = gloss(&dir, &["fix"]);
    let (out, err) = (stdout(&output), stderr(&output));
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert!(out.contains("\n---- @param who string -- Who to greet.\n+--- @param name string -- Who to greet.\n"), "{out}");
    assert!(err.contains("would apply 1 fix in 1 file; run with --write to apply"), "{err}");
    assert!(err.contains("1 suggested fix not applied; add --suggested to apply them too"), "{err}");
    assert_eq!(read(&dir, "src/init.luau"), FIX_SOURCE);

    assert_eq!(gloss(&dir, &["fix", "--check", "-q"]).status.code(), Some(1));

    let output = gloss(&dir, &["fix", "--suggested", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("applied 2 fixes in 1 file"), "{}", stderr(&output));
    let text = read(&dir, "src/init.luau");
    assert!(text.contains("--- @param name string -- Who to greet.\n"), "{text}");
    assert!(text.contains("--- Counts the things.\nfunction Lib.Count()"), "{text}");
    assert_eq!(stderr(&gloss(&dir, &["fix", "--suggested"])), "nothing to change\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn fix_filters_combine() {
    let dir = project("fix-filters", &[("src/init.luau", FIX_SOURCE)]);
    let only = |args: &[&str]| {
        let mut all = vec!["fix", "--suggested", "-q"];
        all.extend_from_slice(args);
        stderr(&gloss(&dir, &all))
    };
    assert!(only(&["--rule", "missing-docs"]).starts_with("would apply 1 fix in 1 file"));
    assert!(only(&["--rule", "missing-docs", "--rule", "param-mismatch"]).starts_with("would apply 2 fixes"));
    assert!(only(&["--symbol", "Lib.Greet"]).starts_with("would apply 1 fix"));
    assert!(only(&["--symbol", "Lib"]).starts_with("would apply 2 fixes"), "a container selects its members");
    assert!(only(&["--file", "src/init.luau"]).starts_with("would apply 2 fixes"));
    assert!(only(&["--file", "src"]).starts_with("would apply 2 fixes"), "a folder selects its files");
    assert_eq!(only(&["--file", "src/other.luau"]), "nothing to change\n");
    assert_eq!(only(&["--rule", "missing-docs", "--symbol", "Lib.Greet"]), "nothing to change\n", "filters AND");

    let output = gloss(&dir, &["fix", "--rule", "missing-doc"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("did you mean `missing-docs`"), "{}", stderr(&output));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn fix_takes_redundant_tags_only_when_the_rule_is_on() {
    let dir = project("fix-redundant", &[("src/init.luau", SLIM_SOURCE)]);
    assert_eq!(stderr(&gloss(&dir, &["fix", "--rule", "redundant-tag"])), "nothing to change\n", "allowed by default");
    fs::write(dir.join("gloss.toml"), "[check]\nredundant-tag = \"warn\"\n").unwrap();
    let output = gloss(&dir, &["fix", "--rule", "redundant-tag", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    // The rule's own fixes only (9 tags, 1 type); tidying blank lines is `slim`'s job.
    assert!(stderr(&output).contains("applied 10 fixes in 1 file"), "{}", stderr(&output));
    let text = read(&dir, "src/init.luau");
    assert!(!text.contains("@within"), "{text}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn init_chooses_the_docs_mode() {
    let documented = project("init-inline", &[("src/init.luau", FIX_SOURCE)]);
    let output = gloss(&documented, &["init"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let config = read(&documented, "gloss.toml");
    assert!(config.contains("\n[docs]\n"), "{config}");
    assert!(config.contains("\nmode = \"inline\"\n"), "{config}");
    assert!(config.contains("\n# api = \"docs/api\"\n"), "{config}");
    let check = gloss(&documented, &["check"]);
    assert_ne!(check.status.code(), Some(2), "{}", stderr(&check));
    assert!(!stderr(&check).contains("warning: gloss.toml"), "{}", stderr(&check));

    let bare = project("init-split", &[("src/init.luau", "local Lib = {}\nfunction Lib.Start() end\nreturn Lib\n")]);
    let output = gloss(&bare, &["init"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let config = read(&bare, "gloss.toml");
    assert!(config.contains("\nmode = \"split\"\n"), "{config}");
    let _ = fs::remove_dir_all(&documented);
    let _ = fs::remove_dir_all(&bare);
}
