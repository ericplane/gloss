//! `gloss dts` and the `dts-*` checks on a small package with a roblox-ts declaration file.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const DTS: &str = "types/index.d.ts";

/// Copies the fixture to a fresh temporary directory, so tests that write leave the repo alone.
fn scratch(test: &str) -> PathBuf {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/dts");
    let dir = std::env::temp_dir().join(format!("gloss-dts-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    copy_dir(&from, &dir);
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
    Command::new(env!("CARGO_BIN_EXE_gloss")).args(args).current_dir(dir).env("NO_COLOR", "1").output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n")
}

#[test]
fn check_reports_each_dts_rule() {
    let dir = scratch("check");
    let output = gloss(&dir, &["check", "--color", "never"]);
    let text = stdout(&output);
    assert!(text.contains("src/init.luau:14") && text.contains("`Shop.Refund` has no TypeScript declaration"), "{text}");
    assert!(text.contains("`Shop.Gift` is declared, but `Shop` has no `Gift` in Luau"), "{text}");
    assert!(text.contains("parameter 2 of `Shop.Buy` is `thing` here but `item` in Luau"), "{text}");
    assert!(text.contains("the doc comment of `Shop.Buy` differs from the Luau docs of `Shop.Buy`"), "{text}");
    assert!(text.contains("`Shop.Receipt.Price` has no doc comment"), "{text}");
    assert_eq!(text.matches("dts-docs").count(), 6, "{text}");

    fs::write(dir.join("gloss.toml"), "[check]\ndts-docs = \"allow\"\ndts-unknown = \"deny\"\n\n[[dts.packages]]\nfiles = [\"types/index.d.ts\"]\n").unwrap();
    let output = gloss(&dir, &["check", "--color", "never"]);
    let text = stdout(&output);
    assert!(!text.contains("dts-docs") && text.contains("error    dts-unknown"), "{text}");
    assert_eq!(output.status.code(), Some(1), "{text}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dry_run_prints_the_comment_diff_and_writes_nothing() {
    let dir = scratch("dry-run");
    let before = fs::read_to_string(dir.join(DTS)).unwrap();
    let output = gloss(&dir, &["dts", "--color", "never"]);
    let (out, err) = (stdout(&output), stderr(&output));
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert!(out.contains("-/** Old summary. */\n+/** Sells items to players. */\n"), "{out}");
    assert!(out.contains("+\t/** The shop's version. */\n \tconst Version: string;"), "{out}");
    assert!(err.contains("would write 6 doc comments in 1 file; run with --write to apply"), "{err}");
    assert!(err.contains("3 findings in declaration names and parameters; run `gloss check` to see them"), "{err}");
    assert_eq!(fs::read_to_string(dir.join(DTS)).unwrap(), before);

    let output = gloss(&dir, &["dts", "--check", "-q"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn write_changes_only_comments_and_keeps_crlf() {
    let dir = scratch("write");
    let lf = fs::read_to_string(dir.join(DTS)).unwrap().replace("\r\n", "\n");
    fs::write(dir.join(DTS), lf.replace('\n', "\r\n")).unwrap();
    let output = gloss(&dir, &["dts", "--write"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("wrote 6 doc comments in 1 file"), "{}", stderr(&output));
    let text = fs::read_to_string(dir.join(DTS)).unwrap();
    assert_eq!(text.matches('\n').count(), text.matches("\r\n").count(), "{text}");
    assert_eq!(
        text.replace("\r\n", "\n"),
        "/** Sells items to players. */\ndeclare namespace Shop {\n\t/** Buys an item for a player. */\n\
         \tfunction Buy(player: Player, thing: string): boolean;\n\t/** The shop's version. */\n\
         \tconst Version: string;\n\tfunction Gift(player: Player): void;\n\t/** A finished purchase. */\n\
         \tinterface Receipt {\n\t\t/** The item bought. */\n\t\tItem: string;\n\t\t/** What it cost. */\n\
         \t\tPrice: number;\n\t}\n}\nexport = Shop;\n"
    );
    let output = gloss(&dir, &["dts", "--check"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(stderr(&output).contains("nothing to change"), "{}", stderr(&output));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn write_lays_out_one_line_interfaces() {
    let dir = scratch("layout");
    let text = "declare namespace Shop {\r\n\tfunction Buy(player: Player, item: string): boolean;\r\n\
                \tinterface Receipt { Item: string; Price: number }\r\n}\r\nexport = Shop;\r\n";
    fs::write(dir.join(DTS), text).unwrap();
    let output = gloss(&dir, &["dts", "--write"]);
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert!(err.contains("wrote 5 doc comments in 1 file") && !err.contains("skipped"), "{err}");
    let new = fs::read_to_string(dir.join(DTS)).unwrap();
    assert_eq!(new.matches('\n').count(), new.matches("\r\n").count(), "{new}");
    assert_eq!(
        new.replace("\r\n", "\n"),
        "/** Sells items to players. */\ndeclare namespace Shop {\n\t/** Buys an item for a player. */\n\
         \tfunction Buy(player: Player, item: string): boolean;\n\t/** A finished purchase. */\n\
         \tinterface Receipt {\n\t\t/** The item bought. */\n\t\tItem: string;\n\t\t/** What it cost. */\n\
         \t\tPrice: number\n\t}\n}\nexport = Shop;\n"
    );
    let output = gloss(&dir, &["dts", "--check"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(stderr(&output).contains("nothing to change"), "{}", stderr(&output));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn fill_mode_writes_only_missing_comments() {
    let dir = scratch("fill");
    fs::write(dir.join("gloss.toml"), "[dts]\ndocs = \"fill\"\n\n[[dts.packages]]\nfiles = [\"types/index.d.ts\"]\n").unwrap();
    let output = gloss(&dir, &["dts", "--color", "never"]);
    let (out, err) = (stdout(&output), stderr(&output));
    assert!(err.contains("would write 4 doc comments in 1 file"), "{err}");
    assert!(!out.contains("-/** Old summary") && !out.contains("-\t/** Buys things"), "{out}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn without_a_dts_table_it_says_how_to_add_one() {
    let dir = scratch("no-config");
    fs::remove_file(dir.join("gloss.toml")).unwrap();
    let output = gloss(&dir, &["dts"]);
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(2), "{err}");
    assert!(err.contains("gloss.toml has no [dts] table") && err.contains("[[dts.packages]]"), "{err}");
    let text = stdout(&gloss(&dir, &["check", "--color", "never"]));
    assert!(!text.contains("dts-"), "{text}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_file_that_does_not_parse_is_an_error() {
    let dir = scratch("parse-error");
    fs::write(dir.join(DTS), "declare namespace Shop {\n\tfunction Buy(: void;\n}\n").unwrap();
    let output = gloss(&dir, &["dts"]);
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(2), "{err}");
    assert!(err.contains("error: types/index.d.ts:2:"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}
