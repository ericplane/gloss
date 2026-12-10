//! End-to-end tests of the `gloss` binary on a small fixture package.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

/// Copies a fixture to a fresh temporary directory, so tests that write leave the repo alone.
fn scratch(name: &str, test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gloss-cli-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    copy_dir(&fixture(name), &dir);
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

#[test]
fn check_reports_each_problem_once() {
    let output = gloss(&fixture("basic"), &["check", "--color", "never"]);
    let text = stdout(&output);
    assert!(text.contains("param-mismatch"), "{text}");
    assert!(text.contains("documents `who`; the parameter is `name`"), "{text}");
    assert!(text.contains("return-mismatch"), "{text}");
    assert!(text.contains("`Basic.Undocumented` has no description"), "{text}");
    assert!(text.contains("broken-link"), "{text}");
    assert!(text.contains("Basic.Missing"), "{text}");
    assert!(!text.contains("Basic.Greet` does not resolve"), "{text}");
    assert!(text.contains("coverage:"), "{text}");
    // broken-link is an error by default.
    assert_eq!(output.status.code(), Some(1), "{text}");
}

#[test]
fn check_json_and_github_formats() {
    let output = gloss(&fixture("basic"), &["check", "--format", "json"]);
    let json: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(json["version"], 1);
    let rules: Vec<&str> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule"].as_str().unwrap())
        .collect();
    assert!(rules.contains(&"param-mismatch"), "{rules:?}");

    let output = gloss(&fixture("basic"), &["check", "--format", "github"]);
    let text = stdout(&output);
    assert!(text.lines().any(|line| line.starts_with("::error ")), "{text}");
    assert!(text.lines().any(|line| line.starts_with("::warning ")), "{text}");
}

#[test]
fn config_levels_and_baseline() {
    let dir = scratch("basic", "baseline");
    fs::write(dir.join("gloss.toml"), "[check]\nbroken-link = \"warn\"\nmissing-docs = \"allow\"\n").unwrap();
    let output = gloss(&dir, &["check"]);
    let text = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(!text.contains("missing-docs"), "{text}");

    // Record today's findings; the next run reports none of them.
    fs::write(dir.join("gloss.toml"), "[check]\nbaseline = \"gloss-baseline.json\"\n").unwrap();
    let output = gloss(&dir, &["check", "--update-baseline"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(dir.join("gloss-baseline.json").is_file());
    let output = gloss(&dir, &["check"]);
    let text = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(!text.contains("broken-link"), "{text}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn no_probe_skips_probes_the_config_turns_on() {
    let dir = scratch("basic", "noprobe");
    fs::write(
        dir.join("gloss.toml"),
        "[check]\nbroken-link = \"warn\"\nprobe = \"on\"\n[probe]\nfixture = \"missing.luau\"\n",
    )
    .unwrap();
    let output = gloss(&dir, &["check"]);
    let text = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("the type probes could not run"), "{text}");

    let output = gloss(&dir, &["check", "--no-probe", "--no-examples"]);
    let text = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(!text.contains("could not run"), "{text}");
    assert!(text.contains("broken-link"), "{text}");

    let output = gloss(&dir, &["check", "--probe", "--no-probe"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn examples_names_checks_guide_code_without_luau_lsp() {
    let dir = scratch("basic", "examplesnames");
    fs::write(
        dir.join("gloss.toml"),
        "[check]\nbroken-link = \"warn\"\nexample = \"typecheck\"\nunknown-member = \"deny\"\n\
         [example]\nguides = [\"guide.md\"]\nluau-lsp = \"missing/luau-lsp\"\n",
    )
    .unwrap();
    let guide = |code: &str| {
        let text = format!("# Guide\n\n```lua\nlocal Basic = require(script.Basic)\n{code}\n```\n");
        fs::write(dir.join("guide.md"), text).unwrap();
    };
    guide("Basic.Greet(\"you\")\nBasic.Nope()");
    let output = gloss(&dir, &["check"]);
    let text = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("the example check could not run"), "{text}");

    let output = gloss(&dir, &["check", "--examples", "names"]);
    let text = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(!text.contains("could not run"), "{text}");
    assert!(text.contains("`Basic.Nope` is not a member of `Basic`"), "{text}");

    guide("Basic.Greet(\"you\")");
    let output = gloss(&dir, &["check", "--examples", "names"]);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));

    let output = gloss(&dir, &["check", "--examples", "names", "--no-examples"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn page_links_in_doc_comments_are_checked() {
    let dir = scratch("basic", "doclinks");
    fs::create_dir_all(dir.join("docs/guide")).unwrap();
    fs::write(dir.join("docs/guide/intro.md"), "# Intro\n\n## Setup\n").unwrap();
    fs::write(dir.join("gloss.toml"), "[docs]\nguides = \"docs/guide\"\n").unwrap();
    let source = dir.join("src/init.luau");
    let original = fs::read_to_string(&source).unwrap();
    let text = original
        .replace("--- Says hello.", "--- Says hello; see [setup](../intro.md#setup) and [more](../nope.md).")
        .replace("--- Adds two numbers.", "--- Adds two numbers, as [shown](#no-such-part).");
    fs::write(&source, text).unwrap();

    let output = gloss(&dir, &["check", "--format", "json"]);
    let json: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let found: Vec<(String, u64, String)> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["rule"] == "broken-link" && d["file"] == "src/init.luau" && d["line"] != 4)
        .map(|d| (d["file"].as_str().unwrap().to_owned(), d["line"].as_u64().unwrap(), d["message"].as_str().unwrap().to_owned()))
        .collect();
    assert_eq!(
        found,
        [
            ("src/init.luau".to_owned(), 8, "link `../nope.md` names no page of the site".to_owned()),
            ("src/init.luau".to_owned(), 18, "link `#no-such-part`: api/basic.md has no heading `#no-such-part`".to_owned()),
        ],
        "{}",
        stdout(&output)
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn bad_config_is_a_usage_error() {
    let dir = scratch("basic", "badconfig");
    fs::write(dir.join("gloss.toml"), "[check]\nmisisng-docs = \"warn\"\n").unwrap();
    let output = gloss(&dir, &["check"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("did you mean `missing-docs`"), "{}", stderr(&output));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn build_writes_the_json_model() {
    let output = gloss(&fixture("basic"), &["build"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let json: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(json["schema_version"], 1);
    let package = &json["packages"][0];
    assert_eq!(package["root"], "Basic");
    let items = package["items"].as_object().unwrap();
    for id in ["Basic", "Basic.Greet", "Basic.Add", "Basic.Undocumented", "type Basic.Options"] {
        assert!(items.contains_key(id), "missing {id}: {:?}", items.keys().collect::<Vec<_>>());
    }
    assert_eq!(items["Basic.Greet"]["summary"], "Says hello.");
}

#[test]
fn init_writes_a_config_once() {
    let dir = scratch("basic", "init");
    let output = gloss(&dir, &["init"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let config = fs::read_to_string(dir.join("gloss.toml")).unwrap();
    assert!(config.contains("Basic"), "{config}");
    assert!(config.contains("[check]"), "{config}");
    // The written file is valid: check accepts it.
    let output = gloss(&dir, &["check"]);
    assert_ne!(output.status.code(), Some(2), "{}", stderr(&output));
    let output = gloss(&dir, &["init"]);
    assert_eq!(output.status.code(), Some(2));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn unknown_package_is_named() {
    let output = gloss(&fixture("basic"), &["check", "-p", "nope"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("no package named `nope`"), "{}", stderr(&output));
    assert!(!stderr(&output).contains("did you mean"), "{}", stderr(&output));
    // A near miss names the package meant.
    let output = gloss(&fixture("basic"), &["check", "-p", "basc"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("no package named `basc`; found: Basic\n  help: did you mean `Basic`?"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn unknown_config_keys_suggest_known_ones() {
    let dir = scratch("basic", "unknownkeys");
    fs::write(
        dir.join("gloss.toml"),
        "[pakage]\n\n[docs]\nguide = \"docs\"\n\n[pack]\nhover_lines = true\nzzz = 1\n\n[output.starligt]\ndir = \"site\"\n",
    )
    .unwrap();
    let output = gloss(&dir, &["check", "--no-examples", "--no-probe"]);
    let text = stderr(&output);
    assert_ne!(output.status.code(), Some(2), "{text}");
    assert!(text.contains("warning: gloss.toml: unknown table [pakage] is ignored; did you mean [package]?\n"), "{text}");
    assert!(text.contains("warning: gloss.toml: unknown key `guide` in [docs] is ignored; did you mean `guides`?\n"), "{text}");
    assert!(
        text.contains("warning: gloss.toml: unknown key `hover_lines` in [pack] is ignored; did you mean `hover-lines`?\n"),
        "{text}"
    );
    assert!(text.contains("warning: gloss.toml: unknown key `zzz` in [pack] is ignored\n"), "{text}");
    assert!(
        text.contains("warning: gloss.toml: unknown output [output.starligt] is ignored; did you mean [output.starlight]?\n"),
        "{text}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Only text reports with something to fix get the hint.
#[test]
fn check_says_how_many_findings_gloss_fix_can_fix() {
    let output = gloss(&fixture("basic"), &["check"]);
    let text = stderr(&output);
    assert!(
        text.contains("help: 1 of these can be fixed with `gloss fix` (add --write to apply)\nchecked 1 package in "),
        "{text}"
    );
    for format in ["json", "github"] {
        let output = gloss(&fixture("basic"), &["check", "--format", format]);
        assert!(!stderr(&output).contains("gloss fix"), "{}", stderr(&output));
    }
    let dir = scratch("basic", "fixhint");
    fs::write(dir.join("gloss.toml"), "[check]\nparam-mismatch = \"allow\"\n").unwrap();
    let output = gloss(&dir, &["check"]);
    assert!(!stderr(&output).contains("gloss fix"), "{}", stderr(&output));
    let _ = fs::remove_dir_all(&dir);
}
