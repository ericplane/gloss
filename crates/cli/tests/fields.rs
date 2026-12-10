//! End-to-end tests of `field-line`, whose fix moves `.field` descriptions onto the fields.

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

/// A Rojo project for the package `Lib` in a fresh temporary directory, with `files` (path, text).
fn project(test: &str, files: &[(&str, &str)]) -> Scratch {
    let dir = std::env::temp_dir().join(format!("gloss-fields-cli-{test}-{}", std::process::id()));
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
    Command::new(env!("CARGO_BIN_EXE_gloss")).args(args).current_dir(dir).env("NO_COLOR", "1").output().unwrap()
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

/// The lines of the output that report `field-line`.
fn field_lines(output: &Output) -> Vec<String> {
    let (out, err) = (stdout(output), stderr(output));
    let lines = out.lines().chain(err.lines());
    lines.filter(|line| line.contains("field-line")).map(str::to_owned).collect()
}

/// `.field` lines for a type in `Types.luau`, a one-line type and an intersection.
const INIT: &str = "\
local Types = require(script.Types)

--[=[
\t@class Lib
\tFinds things.
]=]
local Lib = {}

export type Filter = Types.Filter

--[=[
\t@interface Filter
\t.Limit number? -- The most matches to return.
\t.Kind \"A\" | \"B\" -- Which kind of thing.
\t.Conn Connection -- The connection to watch.
\tWhat [Lib.Find] takes.
]=]

--[=[
\t@interface Lanes
\t.H number -- Heartbeats.
\t.R number -- Resends.
\t.Total number -- Every lane, as [Lib.Find] counts them.
]=]
export type Lanes = { read H: number, read R: number, Total: number }

--[=[
\t@interface Both
\t.Extra number -- One more.
]=]
export type Both = Types.Filter & { Extra: number }

--[=[
\tFinds things.
]=]
function Lib.Find(filter: Filter): (Lanes, Both)
\treturn nil :: any, nil :: any
end

return Lib
";

/// `Filter`, with Windows line breaks and four-space indentation.
const TYPES: &str = "\
export type Filter = {\r
    Limit: number?,\r
    -- Not a doc comment: a note, so `Kind` cannot take the description.\r
    Kind: \"A\" | \"B\",\r
    Conn: any,\r
}\r
\r
return {}\r
";

const CONFIG: &str = "[check]\nfield-line = \"warn\"\n";

#[test]
fn field_line_is_allowed_by_default() {
    let dir = project("allowed", &[("src/init.luau", INIT), ("src/Types.luau", TYPES)]);
    assert_eq!(stderr(&gloss(&dir, &["fix", "--rule", "field-line"])), "nothing to change\n");
    let check = stdout(&gloss(&dir, &["check", "--no-examples"]));
    assert!(!check.contains("field-line"), "{check}");
}

#[test]
fn descriptions_move_onto_their_fields() {
    let dir = project("move", &[("src/init.luau", INIT), ("src/Types.luau", TYPES), ("gloss.toml", CONFIG)]);
    let found = field_lines(&gloss(&dir, &["check", "--no-examples"])).join("\n");
    for expected in [
        "the description of `.Limit` is not on field `Limit` of `Filter` in the code",
        "the description of `.Conn` is not on field `Conn` of `Filter` in the code",
        "field `Kind` of `Filter` has a `--` note in the code",
        "the description of `.H` is not on field `H` of `Lanes` in the code",
        "the description of `.R` is not on field `R` of `Lanes` in the code",
        "the description of `.Total` has a link, which gloss reads only from doc blocks",
        "`Both` is not a table type, so the description of `.Extra` cannot move onto its field",
    ] {
        assert!(found.contains(expected), "missing `{expected}` in:\n{found}");
    }
    assert_eq!(found.lines().count(), 7, "{found}");

    // `read` fields show no docs in luau-lsp, so splitting `Lanes` is only suggested.
    let output = gloss(&dir, &["fix", "--rule", "field-line", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(err.contains("applied 2 fixes in 2 files"), "{err}");
    assert!(err.contains("1 suggested fix not applied; add --suggested to apply them too"), "{err}");
    assert!(read(&dir, "src/init.luau").contains("{ read H: number, read R: number, Total: number }"));
    let output = gloss(&dir, &["fix", "--rule", "field-line", "--suggested", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("applied 1 fix in 1 file"), "{}", stderr(&output));

    let init = read(&dir, "src/init.luau");
    assert!(
        init.contains(
            "\t@interface Filter\n\t.Kind \"A\" | \"B\" -- Which kind of thing.\n\t.Conn Connection\n\tWhat [Lib.Find] takes.\n"
        ),
        "{init}"
    );
    assert!(
        init.contains(concat!(
            "\t@interface Lanes\n",
            "\t.Total number -- Every lane, as [Lib.Find] counts them.\n",
            "]=]\n",
            "export type Lanes = {\n",
            "\t--- Heartbeats.\n",
            "\tread H: number,\n",
            "\t--- Resends.\n",
            "\tread R: number,\n",
            "\tTotal: number,\n",
            "}\n",
        )),
        "{init}"
    );
    assert!(init.contains("\t.Extra number -- One more.\n"), "reported only: {init}");
    assert!(!init.contains('\r'), "init.luau keeps its LF line breaks");

    assert_eq!(
        read(&dir, "src/Types.luau"),
        "\
export type Filter = {\r
    --- The most matches to return.\r
    Limit: number?,\r
    -- Not a doc comment: a note, so `Kind` cannot take the description.\r
    Kind: \"A\" | \"B\",\r
    --- The connection to watch.\r
    Conn: any,\r
}\r
\r
return {}\r
"
    );

    // What is left is reported without a fix.
    let left = field_lines(&gloss(&dir, &["check", "--no-examples"]));
    assert_eq!(left.len(), 3, "{left:?}");
    assert_eq!(stderr(&gloss(&dir, &["fix", "--rule", "field-line", "--suggested"])), "nothing to change\n");
}

#[test]
fn the_docs_are_the_same_after_the_move() {
    let dir = project("same", &[("src/init.luau", INIT), ("src/Types.luau", TYPES), ("gloss.toml", CONFIG)]);
    let before = gloss(&dir, &["build", "--format", "json"]);
    assert_eq!(before.status.code(), Some(0), "{}", stderr(&before));
    let output = gloss(&dir, &["fix", "--rule", "field-line", "--suggested", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let after = gloss(&dir, &["build", "--format", "json"]);
    let fields = |output: &Output| -> Vec<(String, String, Option<String>, Option<String>)> {
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
        let mut out = Vec::new();
        for package in json["packages"].as_array().into_iter().flatten() {
            for (id, item) in package["items"].as_object().into_iter().flatten() {
                for field in item["fields"].as_array().into_iter().flatten() {
                    out.push((
                        id.clone(),
                        field["name"].as_str().unwrap_or_default().to_owned(),
                        field["ty"].as_str().map(str::to_owned),
                        field["desc"].as_str().map(str::to_owned),
                    ));
                }
            }
        }
        out
    };
    let (old, new) = (fields(&before), fields(&after));
    assert!(old.iter().any(|(_, name, ty, desc)| name == "Conn"
        && ty.as_deref() == Some("Connection")
        && desc.as_deref() == Some("The connection to watch.")));
    assert_eq!(old, new);
}

#[test]
fn json_output_names_the_other_file() {
    let dir = project("json", &[("src/init.luau", INIT), ("src/Types.luau", TYPES), ("gloss.toml", CONFIG)]);
    let output = gloss(&dir, &["check", "--no-examples", "--format", "json"]);
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    let limit = json["diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|d| d["symbol"] == "Filter.Limit")
        .expect("a finding for `.Limit`");
    assert_eq!(
        limit["fix"],
        serde_json::json!({
            "file": "src/Types.luau",
            "range": {"kind": "text", "line": 2, "find": "    Limit: number?,"},
            "replacement": "    --- The most matches to return.\r\n    Limit: number?,",
            "more": [{"file": "src/init.luau", "range": {"kind": "lines", "start": 13, "end": 13}, "replacement": ""}],
        })
    );
}

#[test]
fn a_split_on_the_first_line_keeps_one_byte_order_mark() {
    let init = "\
local Types = require(script.Types)

local Lib = {}

--[=[
\t@interface Options
\t.Enabled boolean -- Whether it runs.
]=]
export type Options = Types.Options

return Lib
";
    let types = "\u{feff}export type Options = { Enabled: boolean, Name: string? }\n\nreturn {}\n";
    let dir = project("bom", &[("src/init.luau", init), ("src/Types.luau", types), ("gloss.toml", CONFIG)]);
    let output = gloss(&dir, &["fix", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        read(&dir, "src/Types.luau"),
        "\u{feff}export type Options = {\n\t--- Whether it runs.\n\tEnabled: boolean,\n\tName: string?,\n}\n\nreturn {}\n"
    );
}
