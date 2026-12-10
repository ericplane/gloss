//! End-to-end tests of `gloss eject` and `gloss inline`.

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
    let dir = std::env::temp_dir().join(format!("gloss-eject-cli-{test}-{}", std::process::id()));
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

/// The `gloss build` model's items without provenance, as `eject` compares them.
fn items(dir: &Path) -> serde_json::Map<String, serde_json::Value> {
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
    let items = json["packages"][0]["items"].as_object_mut().unwrap();
    items.values_mut().for_each(strip);
    items.clone()
}

/// A `Server` class with `@within` members the entry module doesn't reach, plus edge cases.
const SERVER: &str = "\
--[=[
	@class Server

	The server API.

	It has two paragraphs.
]=]
local Server = {}

--- Counts the players.
function Server.Count(): number
	return 0
end

function Server.Undocumented() end

local function build()
	local Data = {}

	--[=[
		@within Server
		@tag Lifecycle
		@yields
		@param player Player
		@param timeout number?
		@return boolean -- Whether the data loaded.

		Waits until the player's data is ready.

		More detail about waiting.
	]=]
	-- Waits for the player's data.
	function Data.WaitForData(player: Player, timeout: number?): boolean
		return true
	end

	--[=[
		@within Server
		@function Ping
		@param player Player -- Who to ping.

		Sends a ping.

		A second paragraph.
	]=]
	function Data.Ping(player: Player)
	end

	return Data
end

--[=[
	Long public function.

	With a second paragraph and a link to [Server.Count].

	@param x number -- The x.
	@return number
]=]
function Server.Long(x: number): number
	return x
end

return Server
";

/// `SERVER` after `gloss eject Server`.
const SERVER_EJECTED: &str = "\
--- The server API.
--- @class Server
local Server = {}

--- Counts the players.
function Server.Count(): number
	return 0
end

function Server.Undocumented() end

local function build()
	local Data = {}

	--- Waits for the player's data.
	--- @within Server
	function Data.WaitForData(player: Player, timeout: number?): boolean
		return true
	end

	--- Sends a ping.
	--- @within Server
	--- @function Ping
	function Data.Ping(player: Player)
	end

	return Data
end

--- Long public function.
function Server.Long(x: number): number
	return x
end

return Server
";

/// The entries `gloss eject Server` writes, group by group, minus tags that restate the code.
const SERVER_MD: &str = "\
# `Server`

The server API.

It has two paragraphs.

### `Server.Long`
```luau signature
function Server.Long(x: number): number
```
Long public function.

With a second paragraph and a link to [Server.Count].

@param x -- The x.

### `Server.Ping`
```luau signature
function Data.Ping(player: Player)
```
@param player -- Who to ping.

Sends a ping.

A second paragraph.

## Lifecycle

### `Server.WaitForData`
```luau signature
function Data.WaitForData(player: Player, timeout: number?): boolean
```
@yields
@return boolean -- Whether the data loaded.

Waits until the player's data is ready.

More detail about waiting.
";

#[test]
fn eject_inline_eject_round_trips() {
    let dir = project("round-trip", &[("src/init.luau", SERVER)]);
    let original = items(&dir);

    // 1. eject
    let output = gloss(&dir, &["eject", "Server", "--write"]);
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert!(err.contains("ejected 4 items in 2 files"), "{err}");
    assert!(
        err.contains("wrote the members of 1 container group by group, the order their pages show; the model now lists them so: `Server`"),
        "{err}"
    );
    assert!(err.contains("used the hover line under the doc comment as the summary of 1 item:"), "{err}");
    assert!(err.contains("  Server.WaitForData: Waits for the player's data."), "{err}");
    assert_eq!(read(&dir, "docs/api/Server.md"), SERVER_MD);
    assert_eq!(read(&dir, "src/init.luau"), SERVER_EJECTED);
    let ejected = items(&dir);
    let code_order = serde_json::json!(["Server.Count", "Server.Undocumented", "Server.Long", "Server.WaitForData", "Server.Ping"]);
    for (id, item) in &original {
        let mut expected = item.clone();
        if id == "Server.WaitForData" {
            assert_eq!(item["summary"], "Waits until the player's data is ready.");
            expected["summary"] = "Waits for the player's data.".into();
        }
        if id == "Server" {
            // Group by group, as the page shows them: `Ping` before the `Lifecycle` group.
            assert_eq!(item["members"], code_order);
            expected["members"] =
                serde_json::json!(["Server.Count", "Server.Undocumented", "Server.Long", "Server.Ping", "Server.WaitForData"]);
        }
        assert_eq!(ejected[id], expected, "{id}");
    }
    assert_eq!(ejected.len(), original.len());

    // 2. inline: back as blocks, minus restated tags, with the hover line as a `---` summary.
    let output = gloss(&dir, &["inline", "Server", "--write"]);
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert!(err.contains("inlined 4 items in 2 files"), "{err}");
    assert!(
        err.contains("the model lists the members of 1 container in code order again, which their pages group as before: `Server`"),
        "{err}"
    );
    assert!(!dir.join("docs/api/Server.md").exists(), "a file with nothing left is deleted");
    assert!(!dir.join("docs").exists(), "and so are the folders that leaves empty");
    let restated = SERVER
        .replace("\t\t@param player Player\n\t\t@param timeout number?\n", "")
        .replace("@param player Player -- Who to ping.", "@param player -- Who to ping.")
        .replace("\t@param x number -- The x.\n\t@return number\n", "\t@param x -- The x.\n")
        .replace("\t-- Waits for the player's data.", "\t--- Waits for the player's data.");
    assert_eq!(read(&dir, "src/init.luau"), restated);
    let inlined = items(&dir);
    assert_eq!(inlined["Server"]["members"], code_order);
    for (id, item) in &ejected {
        if id != "Server" {
            assert_eq!(inlined[id], *item, "{id}");
        }
    }

    // 3. eject again: the same text as the first time.
    let output = gloss(&dir, &["eject", "Server", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(read(&dir, "docs/api/Server.md"), SERVER_MD);
    assert_eq!(read(&dir, "src/init.luau"), SERVER_EJECTED);
    assert_eq!(items(&dir), ejected);
}

#[test]
fn dry_runs_and_check_write_nothing() {
    let dir = project("dry-run", &[("src/init.luau", SERVER)]);
    let output = gloss(&dir, &["eject", "Server.Ping"]);
    let (out, err) = (stdout(&output), stderr(&output));
    assert_eq!(output.status.code(), Some(0), "{err}");
    // `Ping` is the last member, and stays last without stubs for the members before it.
    assert!(err.contains("would eject 1 item in 2 files; run with --write to apply"), "{err}");
    assert!(!out.contains("+### `Server.Long`"), "{out}");
    assert!(out.contains("+++ b/docs/api/Server.md"), "{out}");
    assert!(out.contains("+### `Server.Ping`"), "{out}");
    assert!(out.contains("+\t--- @within Server"), "{out}");
    assert!(!dir.join("docs").exists());
    assert_eq!(read(&dir, "src/init.luau"), SERVER);

    let output = gloss(&dir, &["eject", "--all", "--check", "-q"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stdout(&output).is_empty());
    assert!(!dir.join("docs").exists());

    let output = gloss(&dir, &["inline", "--all"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("nothing to change"), "{}", stderr(&output));
}

#[test]
fn crlf_files_stay_crlf() {
    let source = SERVER.replace('\n', "\r\n");
    let dir = project("crlf", &[("src/init.luau", &source)]);
    let output = gloss(&dir, &["eject", "Server", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let docs = read(&dir, "docs/api/Server.md");
    let source = read(&dir, "src/init.luau");
    for text in [&docs, &source] {
        assert_eq!(text.matches('\n').count(), text.matches("\r\n").count(), "{text:?}");
    }
    assert_eq!(docs.replace("\r\n", "\n"), SERVER_MD);
    assert_eq!(source.replace("\r\n", "\n"), SERVER_EJECTED);

    let output = gloss(&dir, &["inline", "--all", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let source = read(&dir, "src/init.luau");
    assert_eq!(source.matches('\n').count(), source.matches("\r\n").count(), "{source:?}");
}

#[test]
fn selection_errors() {
    let dir = project("selection", &[("src/init.luau", SERVER)]);
    let output = gloss(&dir, &["eject"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("say what to eject: one or more symbols, --file <path> or --all"), "{}", stderr(&output));

    let output = gloss(&dir, &["eject", "Server.Pnig"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("no symbol `Server.Pnig` in `Lib`; did you mean `Server.Ping`?"), "{}", stderr(&output));

    let output = gloss(&dir, &["inline", "--file", "docs/api/Nope.md"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("docs/api/Nope.md is not a file of the docs folder"), "{}", stderr(&output));

    // `--file` takes the items documented in a source file.
    let output = gloss(&dir, &["eject", "--file", "src/init.luau", "-q"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("would eject 4 items"), "{}", stderr(&output));
}

/// A stale build next to the library is a second `Lib` package reading the same docs folder.
#[test]
fn packages_sharing_a_docs_folder_are_refused() {
    let dist_manifest = "{\"name\": \"Lib\", \"tree\": {\"$path\": \"src\"}}\n";
    let dir = project(
        "shared",
        &[("src/init.luau", SERVER), ("dist/default.project.json", dist_manifest), ("dist/src/init.luau", SERVER)],
    );
    for verb in ["eject", "inline"] {
        let output = gloss(&dir, &[verb, "--all"]);
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        let err = stderr(&output);
        assert!(err.contains("and `Lib` (src/init.luau) share the docs folder docs/api/Lib"), "{err}");
        assert!(err.contains("set `entry` under [package] in gloss.toml to pick one"), "{err}");
    }

    // Once the folder has a file, `check` warns and `sync`, which would edit it twice, refuses.
    fs::create_dir_all(dir.join("docs/api/Lib")).unwrap();
    fs::write(dir.join("docs/api/Lib/Server.md"), "# `Server`\n\n### `Server.Undocumented`\n\nDoes nothing.\n").unwrap();
    let shared = "packages `Lib` (dist/src/init.luau) and `Lib` (src/init.luau) share the docs folder docs/api/Lib";
    let output = gloss(&dir, &["check"]);
    assert!(stderr(&output).contains(&format!("warning: {shared}")), "{}", stderr(&output));
    let output = gloss(&dir, &["sync"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains(shared), "{}", stderr(&output));
    fs::remove_dir_all(dir.join("docs")).unwrap();

    fs::write(dir.join("gloss.toml"), "[package]\nentry = \"src/init.luau\"\n").unwrap();
    let output = gloss(&dir, &["eject", "Server", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(read(&dir, "docs/api/Lib/Server.md").contains("### `Server.Long`"));
    assert!(!read(&dir, "dist/src/init.luau").is_empty());
    assert_eq!(read(&dir, "dist/src/init.luau"), SERVER);
}

#[test]
fn eject_skips_an_item_documented_twice() {
    let docs = "\
# `Server`

### `Server.Long`

Written here too.
";
    let dir = project("twice", &[("src/init.luau", SERVER), ("docs/api/Server.md", docs)]);
    let output = gloss(&dir, &["eject", "Server.Long", "Server.Ping"]);
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert!(
        err.contains("skipped Server.Long: it is also documented in docs/api/Server.md:3; keep one of the two"),
        "{err}"
    );
    // `Ping` goes after `Long`'s entry, the member before it that has one.
    assert!(err.contains("would eject 1 item in 2 files"), "{err}");
}

#[test]
fn inline_leaves_entries_without_code() {
    let source = "\
local M = {}

function M.A() end

return M
";
    let docs = "\
# `M`

### `M.A`

Does A.

More about A.

### `M.Ghost`

A function built at runtime.

@function
";
    let dir = project("unattached", &[("src/init.luau", source), ("docs/api/M.md", docs)]);
    let before = items(&dir);
    assert!(before.contains_key("M.Ghost"), "{before:?}");
    let output = gloss(&dir, &["inline", "--all", "--write"]);
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert!(err.contains("inlined 1 item in 2 files"), "{err}");
    assert!(
        err.contains("kept 1 entry in the docs folder: their items are declared there, with no code for a comment to go on:\n  `M.Ghost`\n"),
        "{err}"
    );
    // `A` needs no stub: without an entry it stays before `Ghost`, which keeps its own.
    assert!(!err.contains("kept 1 stub"), "{err}");
    assert_eq!(
        read(&dir, "src/init.luau"),
        "\
local M = {}

--[=[
\tDoes A.

\tMore about A.
]=]
function M.A() end

return M
"
    );
    assert_eq!(
        read(&dir, "docs/api/M.md"),
        "\
# `M`

### `M.Ghost`

A function built at runtime.

@function
"
    );
    assert_eq!(items(&dir), before);
}

#[test]
fn inline_names_a_docs_only_container_once() {
    let source = "\
local M = {}

function M.A() end

return M
";
    let docs = "\
# `Value`

@class

A value made at runtime.

### `Value.Get`

Reads it.

@method

### `Value.Set`

Writes it.

@method
";
    let dir = project("docs-only", &[("src/init.luau", source), ("docs/api/Value.md", docs)]);
    let output = gloss(&dir, &["inline", "--all", "--write"]);
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert!(
        err.contains("kept 3 entries in the docs folder: their items are declared there, with no code for a comment to go on:\n  `Value` and its 2 members\n"),
        "{err}"
    );
    assert_eq!(read(&dir, "docs/api/Value.md"), docs);
}

#[test]
fn inline_holds_the_docs_folder_order_with_stubs() {
    let source = "\
local M = {}

function M.A() end

function M.B() end

return M
";
    // The docs folder lists `B` first, which the code cannot say.
    let docs = "\
# `M`

### `M.B`

Does B.

### `M.A`

Does A.
";
    let dir = project("order", &[("src/init.luau", source), ("docs/api/M.md", docs)]);
    let before = items(&dir);
    assert_eq!(before["M"]["members"], serde_json::json!(["M.B", "M.A"]));
    let output = gloss(&dir, &["inline", "M", "--write"]);
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert!(err.contains("kept 2 stubs where removing the entries would reorder the members of `M`"), "{err}");
    assert_eq!(read(&dir, "docs/api/M.md"), "# `M`\n\n### `M.B`\n\n### `M.A`\n");
    assert!(read(&dir, "src/init.luau").contains("--[=[\n\tDoes B.\n]=]\nfunction M.B() end"));
    assert_eq!(items(&dir), before);
}

#[test]
fn inline_keeps_entries_that_need_rereading() {
    let source = "\
local M = {}

function M.A(x: number) end

function M.B(y: string) end

return M
";
    let docs = "\
# `M`

### `M.A`
```luau signature
function M.A(x: number)
```
<!-- gloss: signature changed, was: function M.A() -->
Does A.

### `M.B`
```luau signature
function M.B()
```
Does B.
";
    let dir = project("reread", &[("src/init.luau", source), ("docs/api/M.md", docs)]);
    let output = gloss(&dir, &["inline", "--all"]);
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert!(err.contains("nothing to change"), "{err}");
    assert!(err.contains("skipped M.A: its signature changed since the text was reviewed"), "{err}");
    assert!(err.contains("skipped M.B: its signature block is out of date; run `gloss sync`"), "{err}");
}

#[test]
fn a_doc_that_is_a_summary_once_its_restated_tags_go_stays() {
    // Without its restated tags, `Start`'s doc is just a summary line, so it stays in source.
    let source = "\
local M = {}

--[=[
\tStarts it.

\t@param port number
\t@return boolean
]=]
function M.Start(port: number): boolean
\treturn true
end

--[=[
\tStops it.

\tWith a second paragraph.

\t@param force boolean
]=]
function M.Stop(force: boolean)
end

return M
";
    let dir = project("summary-once-restated", &[("src/init.luau", source)]);
    let output = gloss(&dir, &["eject", "--all", "--write"]);
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert!(err.contains("ejected 1 item in 2 files"), "{err}");
    let ejected = read(&dir, "src/init.luau");
    assert!(ejected.contains("--[=[\n\tStarts it.\n\n\t@param port number\n\t@return boolean\n]=]\n"), "{ejected}");
    assert!(ejected.contains("--- Stops it.\nfunction M.Stop(force: boolean)"), "{ejected}");
    let docs = read(&dir, "docs/api/M.md");
    assert!(docs.contains("### `M.Stop`") && !docs.contains("M.Start"), "{docs}");

    let output = gloss(&dir, &["inline", "--all", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let output = gloss(&dir, &["eject", "--all", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(read(&dir, "src/init.luau"), ejected);
    assert_eq!(read(&dir, "docs/api/M.md"), docs);
}

#[test]
fn a_doc_with_only_a_group_tag_keeps_the_tag() {
    // An entry with only the `@tag` would be a stub, which takes no group: the tag must stay.
    let source = "\
local M = {}

--[=[
\t@tag Persistence
]=]
function M.Wait()
end

return M
";
    let dir = project("only-a-group-tag", &[("src/init.luau", source)]);
    let output = gloss(&dir, &["eject", "--all", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let docs = read(&dir, "docs/api/M.md");
    assert!(docs.contains("### `M.Wait`") && docs.contains("@tag Persistence"), "{docs}");

    let output = gloss(&dir, &["inline", "--all", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(read(&dir, "src/init.luau"), source);
}

#[test]
fn inline_keeps_the_type_a_summary_comment_gives() {
    // `M.Size`'s type comes from the `---` group's `@prop`; the block's header must keep it.
    let source = "\
local M = {}

--- @prop Size number
---
--- The size.
M.Size = 64

return M
";
    let docs = "\
# `M`

### `M.Size`

How big it is, in studs.
";
    let dir = project("summary-comment-type", &[("src/init.luau", source), ("docs/api/M.md", docs)]);
    let before = items(&dir);
    assert_eq!(before["M.Size"]["ty"], "number");
    let output = gloss(&dir, &["inline", "--all", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(items(&dir), before);
}
