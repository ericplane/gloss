//! End-to-end tests of `gloss pack`.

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

/// A Rojo project for `Lib` in `<temp>/gloss-pack-cli-<test>/project`, with `files` (path, text).
/// The `Scratch` is the folder above, so a test can pack into a sibling folder.
fn project(test: &str, files: &[(&str, &str)]) -> (Scratch, PathBuf) {
    let scratch = std::env::temp_dir().join(format!("gloss-pack-cli-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let dir = scratch.join("project");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("default.project.json"), "{\"name\": \"Lib\", \"tree\": {\"$path\": \"src\"}}\n").unwrap();
    for (path, text) in files {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    (Scratch(scratch), dir)
}

fn gloss(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gloss"))
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .output()
        .unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n")
}

fn read(dir: &Path, path: &str) -> String {
    fs::read_to_string(dir.join(path)).unwrap()
}

/// Every file under `dir`, by path relative to it, with its bytes.
fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, found: &mut Vec<(String, Vec<u8>)>) {
        let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                walk(root, &path, found);
            } else {
                let rel = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                found.push((rel, fs::read(&path).unwrap()));
            }
        }
    }
    let mut found = Vec::new();
    walk(dir, dir, &mut found);
    found
}

/// A module with each kind of doc comment, a directive, a license note and comment-like strings.
const LIB: &str = "\
--!strict
-- Lib: a small library. MIT license.

--[=[
\t@class Lib

\tA small library for tests.

\tA longer description that only the docs site shows.
]=]
local Lib = {}

--[=[
\tGreets someone.

\tThe greeting is built from a template.

\t@param name string -- Who to greet.
\t@return string
]=]
function Lib.Greet(name: string): string
\treturn \"hello --[=[ not a comment ]=] \" .. name
end

--- Adds two numbers.
---
--- Longer text.
function Lib.Add(a: number, b: number): number
\treturn a + b
end

--[=[
\tSubtracts b from a.

\t@param a number
]=]
-- Subtracts b from a.
function Lib.Sub(a: number, b: number): number
\treturn a - b
end

--[=[
\tMultiplies two numbers.
]=]
-- Fast path for integers.
function Lib.Mul(a: number, b: number): number
\treturn a * b
end

return Lib
";

/// A helper module with CRLF line endings, and a data file that is copied as it is.
const UTIL: &str = "--[=[\r\n\tA helper.\r\n]=]\r\nlocal function helper()\r\nend\r\n\r\nreturn helper\r\n";
const DATA: &str = "{\"note\": \"--[=[ kept ]=]\"}\r\n";

fn lib(test: &str) -> (Scratch, PathBuf) {
    project(test, &[("src/init.luau", LIB), ("src/Util.luau", UTIL), ("src/data.json", DATA)])
}

#[test]
fn summary_keeps_one_line_per_declaration() {
    let (_scratch, dir) = lib("summary");
    let output = gloss(&dir, &["pack", "--out", "../out"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let out = dir.parent().unwrap().join("out");
    assert_eq!(
        read(&out, "src/init.luau"),
        "\
--!strict
-- Lib: a small library. MIT license.

--- A small library for tests.
local Lib = {}

--- Greets someone.
function Lib.Greet(name: string): string
\treturn \"hello --[=[ not a comment ]=] \" .. name
end

--- Adds two numbers.
function Lib.Add(a: number, b: number): number
\treturn a + b
end

--- Subtracts b from a.
function Lib.Sub(a: number, b: number): number
\treturn a - b
end

-- Fast path for integers.
--- Multiplies two numbers.
function Lib.Mul(a: number, b: number): number
\treturn a * b
end

return Lib
"
    );
    // CRLF stays CRLF; a file that is not Luau is copied byte for byte.
    assert_eq!(read(&out, "src/Util.luau"), "local function helper()\r\nend\r\n\r\nreturn helper\r\n");
    assert_eq!(read(&out, "src/data.json"), DATA);
    let err = stderr(&output);
    assert!(err.contains("Lib (src): 3 files; removed 6 doc comments ("), "{err}");
    assert!(err.contains("; 5 summary lines (1 from `--` hover lines)"), "{err}");
    assert!(err.contains("wrote 3 files to "), "{err}");
    // The project is only read.
    assert_eq!(read(&dir, "src/init.luau"), LIB);
}

#[test]
fn hover_lines_become_the_summary_lines() {
    let (_scratch, dir) = lib("hover");
    let output = gloss(&dir, &["pack", "--out", "../out", "--hover-lines"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let packed = read(&dir.parent().unwrap().join("out"), "src/init.luau");
    // The note below `Mul`'s block is taken for its hover line, in its own words.
    assert!(packed.contains("\n--- Fast path for integers.\nfunction Lib.Mul("), "{packed}");
    assert!(!packed.contains("Multiplies"), "{packed}");
    assert!(stderr(&output).contains("; 5 summary lines (2 from `--` hover lines)"), "{}", stderr(&output));

    // `hover-lines` under [pack] does the same.
    fs::write(dir.join("gloss.toml"), "[pack]\nhover-lines = true\n").unwrap();
    let output = gloss(&dir, &["pack", "--out", "../out2"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(read(&dir.parent().unwrap().join("out2"), "src/init.luau"), packed);

    // Only summaries come from hover lines.
    let output = gloss(&dir, &["pack", "--out", "../out3", "--docs", "strip", "--hover-lines"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains("--hover-lines works with --docs summary"), "{}", stderr(&output));
}

#[test]
fn summary_links_go_to_the_site_or_become_plain_text() {
    let source = "\
--[=[
\t@class Lib

\tA small library: start with [Lib.Add] or [the guide](../guide.md).
]=]
local Lib = {}

--- Adds two numbers, as [Luau](https://luau.org) does.
function Lib.Add(a: number, b: number): number
\treturn a + b
end

return Lib
";
    let config = "[docs]\nguides = \"guides\"\n\n[output.starlight]\ndir = \"site\"\nsite = \"https://lib.example.dev/\"\n";
    let (_scratch, dir) =
        project("links", &[("src/init.luau", source), ("guides/guide.md", "# The guide\n"), ("gloss.toml", config)]);
    let output = gloss(&dir, &["pack", "--out", "../out"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let packed = read(&dir.parent().unwrap().join("out"), "src/init.luau");
    assert!(
        packed.starts_with(
            "--- A small library: start with [`Lib.Add`](https://lib.example.dev/api/lib/#add) or \
             [the guide](https://lib.example.dev/guide/).\nlocal Lib = {}\n"
        ),
        "{packed}"
    );
    assert!(packed.contains("\n--- Adds two numbers, as [Luau](https://luau.org) does.\nfunction Lib.Add("), "{packed}");
    assert!(stderr(&output).contains("links in summary lines go to https://lib.example.dev\n"), "{}", stderr(&output));

    // Without the site's address, plain text.
    fs::write(dir.join("gloss.toml"), "[docs]\nguides = \"guides\"\n").unwrap();
    let output = gloss(&dir, &["pack", "--out", "../out2"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let packed = read(&dir.parent().unwrap().join("out2"), "src/init.luau");
    assert!(packed.starts_with("--- A small library: start with `Lib.Add` or the guide.\nlocal Lib = {}\n"), "{packed}");
    assert!(!stderr(&output).contains("links in summary lines"), "{}", stderr(&output));
}

#[test]
fn a_summary_with_no_free_line_says_where() {
    // `Greet`'s block is not above it, and with --keep-lines no line above it is free.
    let source = "\
--[=[
\t@class Lib

\tA small library.
]=]
local Lib = {}
function Lib.Greet(name: string): string
\treturn \"hello \" .. name
end

--[=[
\t@function Greet
\t@within Lib

\tGreets someone.
]=]

return Lib
";
    let (_scratch, dir) = project("no-room", &[("src/init.luau", source)]);
    let output = gloss(&dir, &["pack", "--out", "../out", "--keep-lines"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(err.contains("; 1 summary line; 1 summary found no free line\n  at src/init.luau:7\n"), "{err}");
    let packed = read(&dir.parent().unwrap().join("out"), "src/init.luau");
    assert!(packed.contains("\n--- A small library.\nlocal Lib = {}\nfunction Lib.Greet("), "{packed}");
}

#[test]
fn strip_with_keep_lines_keeps_every_line_number() {
    let (_scratch, dir) = lib("strip-keep");
    let output = gloss(&dir, &["pack", "--out", "../out", "--docs", "strip", "--keep-lines"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let out = dir.parent().unwrap().join("out");
    for file in ["src/init.luau", "src/Util.luau"] {
        let (source, packed) = (read(&dir, file), read(&out, file));
        assert_eq!(packed.split('\n').count(), source.split('\n').count(), "{file}:\n{packed}");
        assert!(!packed.contains("---") && !packed.contains("\tGreets"), "{file}:\n{packed}");
        // Code lines are where they were.
        for (a, b) in source.lines().zip(packed.lines()) {
            if a.starts_with("function") || a.starts_with("local") || a.starts_with("return") {
                assert_eq!(a, b);
            }
        }
    }
    let packed = read(&out, "src/init.luau");
    assert!(packed.starts_with("--!strict\n-- Lib: a small library. MIT license.\n"), "{packed}");
    assert!(packed.contains("-- Fast path for integers.\n") && packed.contains("\"hello --[=[ not a comment ]=] \""));
    assert!(stderr(&output).contains("Lib (src): 3 files; removed 6 doc comments ("));
}

#[test]
fn full_in_split_mode_writes_what_inline_writes() {
    let (scratch, dir) = lib("full");
    let ejected = gloss(&dir, &["eject", "--all", "--write"]);
    assert_eq!(ejected.status.code(), Some(0), "{}", stderr(&ejected));
    assert!(dir.join("docs/api").is_dir());
    let before = files(&dir);

    let output = gloss(&dir, &["pack", "--out", "../out", "--docs", "full"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(files(&dir), before, "gloss pack wrote into the project");
    let err = stderr(&output);
    assert!(err.contains(" from the docs folder into the comments"), "{err}");

    // The copy is what `gloss inline --all --write` makes of the project's sources.
    let inlined = gloss(&dir, &["inline", "--all", "--write"]);
    assert_eq!(inlined.status.code(), Some(0), "{}", stderr(&inlined));
    let out = scratch.join("out");
    for file in ["src/init.luau", "src/Util.luau", "src/data.json"] {
        assert_eq!(fs::read(out.join(file)).unwrap(), fs::read(dir.join(file)).unwrap(), "{file}");
    }
}

#[test]
fn out_must_be_a_folder_of_its_own() {
    let (scratch, dir) = lib("out");
    fs::write(dir.join("gloss.toml"), "[docs]\nguides = \"docs/guide\"\n").unwrap();
    fs::create_dir_all(dir.join("docs/guide")).unwrap();
    let refused = [
        (".", "is the project folder"),
        ("..", "holds the project"),
        ("src", "is the source folder of `Lib` (src)"),
        ("src/packed", "is inside the source folder of `Lib` (src)"),
        ("docs/api", "is the docs folder (docs/api)"),
        ("docs", "holds the docs folder (docs/api)"),
        ("docs/guide/copy", "is inside the guides folder (docs/guide)"),
        ("default.project.json", "is a file"),
    ];
    for (out, why) in refused {
        let output = gloss(&dir, &["pack", "--out", out, "--clean"]);
        assert_eq!(output.status.code(), Some(2), "--out {out}: {}", stderr(&output));
        assert!(stderr(&output).contains(why), "--out {out}: {}", stderr(&output));
    }
    assert!(!dir.join("src/packed").exists() && !dir.join("docs/api").exists());
    assert_eq!(read(&dir, "src/init.luau"), LIB);

    // A folder that is not empty needs --clean, which empties it first.
    fs::create_dir_all(dir.join("dist/pack")).unwrap();
    fs::write(dir.join("dist/pack/old.txt"), "old").unwrap();
    let output = gloss(&dir, &["pack", "--out", "dist/pack"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("is not empty; add --clean to empty it first"), "{}", stderr(&output));
    assert!(dir.join("dist/pack/old.txt").exists());
    let output = gloss(&dir, &["pack", "--out", "dist/pack", "--clean"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(!dir.join("dist/pack/old.txt").exists() && dir.join("dist/pack/src/init.luau").exists());

    // --clean never empties a repository.
    fs::create_dir_all(scratch.join("repo/.git")).unwrap();
    fs::write(scratch.join("repo/.git/HEAD"), "ref").unwrap();
    let output = gloss(&dir, &["pack", "--out", "../repo", "--clean"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("holds a .git folder"), "{}", stderr(&output));
    assert!(scratch.join("repo/.git/HEAD").exists());
}

#[test]
fn pack_table_gives_the_defaults() {
    let (_scratch, dir) = lib("config");
    fs::write(dir.join("gloss.toml"), "[pack]\nout = \"dist/pack\"\ndocs = \"strip\"\n").unwrap();
    let output = gloss(&dir, &["pack"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let packed = read(&dir, "dist/pack/src/init.luau");
    assert!(!packed.contains("---") && !packed.contains("@class"), "{packed}");

    // The command line wins over the table.
    let output = gloss(&dir, &["pack", "--docs", "summary", "--clean"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(read(&dir, "dist/pack/src/init.luau").contains("--- Greets someone.\nfunction Lib.Greet"));

    fs::write(dir.join("gloss.toml"), "[pack]\ndocs = \"none\"\n").unwrap();
    let output = gloss(&dir, &["pack", "--out", "../out"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("[pack] docs must be \"summary\", \"strip\" or \"full\""), "{}", stderr(&output));
}

#[test]
fn missing_or_conflicting_options_are_errors() {
    let (_scratch, dir) = lib("options");
    let output = gloss(&dir, &["pack"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("say where to write the copy: --out DIR"), "{}", stderr(&output));
    let output = gloss(&dir, &["pack", "--out", "../out", "--docs", "full", "--keep-lines"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("--keep-lines works with --docs summary or strip"), "{}", stderr(&output));
    assert!(!dir.parent().unwrap().join("out").exists());
}

#[test]
fn a_file_that_does_not_parse_stops_the_run() {
    let (_scratch, dir) = project("broken", &[("src/init.luau", LIB), ("src/Broken.luau", "local = 1\n")]);
    let output = gloss(&dir, &["pack", "--out", "../out"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(err.contains("1 file could not be packed, so nothing was written"), "{err}");
    assert!(err.contains("src/Broken.luau: does not parse"), "{err}");
    assert!(!dir.parent().unwrap().join("out").exists());
}

#[test]
fn an_entry_module_in_the_project_folder_is_refused() {
    let (_scratch, dir) = project("root-entry", &[("init.luau", "--- A value.\nreturn 1\n")]);
    fs::write(dir.join("default.project.json"), "{\"name\": \"Lib\", \"tree\": {\"$path\": \"init.luau\"}}\n").unwrap();
    let output = gloss(&dir, &["pack", "--out", "../out"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains("is in the project folder"), "{}", stderr(&output));
}
