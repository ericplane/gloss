use std::path::{Path, PathBuf};

use super::*;

/// A fresh, empty directory under the system temp dir.
fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gloss-edit-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().unwrap().is_dir() {
            names.extend(files_in(&entry.path()).into_iter().map(|inner| format!("{name}/{inner}")));
        } else {
            names.push(name);
        }
    }
    names.sort();
    names
}

#[test]
fn applies_edits_in_any_order() {
    let text = "one two three";
    let edits = [
        TextEdit::replace(8..13, "3"),
        TextEdit::delete(3..4),
        TextEdit::insert(0, ">"),
        TextEdit::replace(4..7, "2"),
    ];
    assert_eq!(apply(text, &edits).unwrap(), ">one2 3");
    assert_eq!(apply(text, &[]).unwrap(), text);
}

#[test]
fn inserts_at_one_offset_keep_their_order() {
    let text = "ab";
    let edits = [TextEdit::insert(1, "1"), TextEdit::insert(1, "2"), TextEdit::insert(1, "3")];
    assert_eq!(apply(text, &edits).unwrap(), "a123b");
    let edits = [TextEdit::insert(2, "x"), TextEdit::insert(0, "y"), TextEdit::insert(2, "z")];
    assert_eq!(apply(text, &edits).unwrap(), "yabxz", "appending at the end");
}

#[test]
fn inserts_beside_a_replacement_keep_the_given_order() {
    let text = "abcd";
    let before = [TextEdit::insert(1, "<"), TextEdit::replace(1..3, "X"), TextEdit::insert(1, ">")];
    assert_eq!(apply(text, &before).unwrap(), "a<X>d");
    let after = [TextEdit::replace(1..3, "X"), TextEdit::insert(1, "<")];
    assert_eq!(apply(text, &after).unwrap(), "aX<d");
    let at_end = [TextEdit::insert(3, "!"), TextEdit::delete(1..3)];
    assert_eq!(apply(text, &at_end).unwrap(), "a!d", "an insert at the end of a deletion");
    let adjacent = [TextEdit::delete(2..3), TextEdit::delete(1..2)];
    assert_eq!(apply(text, &adjacent).unwrap(), "ad", "adjacent deletions do not overlap");
}

#[test]
fn overlapping_edits_are_rejected() {
    let text = "abcdef";
    assert_eq!(
        apply(text, &[TextEdit::delete(1..4), TextEdit::delete(3..5)]),
        Err(Overlap { first: 1..4, second: 3..5 })
    );
    assert_eq!(
        apply(text, &[TextEdit::delete(3..5), TextEdit::delete(1..4)]),
        Err(Overlap { first: 1..4, second: 3..5 }),
        "reported in text order"
    );
    assert_eq!(
        apply(text, &[TextEdit::delete(1..2), TextEdit::replace(1..3, "x")]),
        Err(Overlap { first: 1..2, second: 1..3 }),
        "two replacements starting at one offset"
    );
    assert_eq!(
        apply(text, &[TextEdit::delete(1..4), TextEdit::insert(2, "x")]),
        Err(Overlap { first: 1..4, second: 2..2 }),
        "an insert inside a deletion"
    );
    assert_eq!(
        apply(text, &[TextEdit::delete(0..6), TextEdit::delete(2..3)]),
        Err(Overlap { first: 0..6, second: 2..3 }),
        "an edit inside another"
    );
    let error = apply(text, &[TextEdit::delete(1..4), TextEdit::delete(3..5)]).unwrap_err();
    assert_eq!(error.to_string(), "edits at bytes 1..4 and 3..5 overlap");
}

#[test]
#[allow(clippy::reversed_empty_ranges)]
fn ranges_that_do_not_fit_are_rejected() {
    let text = "héllo";
    assert_eq!(apply(text, &[TextEdit::delete(4..9)]), Err(Overlap { first: 4..9, second: 4..9 }));
    assert_eq!(apply(text, &[TextEdit::delete(3..1)]), Err(Overlap { first: 3..1, second: 3..1 }));
    assert_eq!(
        apply(text, &[TextEdit::delete(1..2)]),
        Err(Overlap { first: 1..2, second: 1..2 }),
        "splits the é"
    );
    assert_eq!(apply(text, &[TextEdit::delete(1..3)]).unwrap(), "hllo");
    assert_eq!(
        apply(text, &[TextEdit::delete(4..9)]).unwrap_err().to_string(),
        "edit at bytes 4..9 does not fit the text"
    );
}

#[test]
fn line_endings_and_bom_survive_edits() {
    let text = "\u{feff}--- @param a A\r\n--- Hi\r\nlocal x = 1\r\n";
    let index = LineIndex::new(text);
    let edit = TextEdit::delete(index.lines(1, 1).unwrap());
    let out = apply(text, &[edit]).unwrap();
    assert_eq!(out, "\u{feff}--- Hi\r\nlocal x = 1\r\n");
    let insert = TextEdit::insert(index.line_start(3).unwrap(), format!("-- note{}", index.newline()));
    let out = apply(text, &[insert]).unwrap();
    assert_eq!(out, "\u{feff}--- @param a A\r\n--- Hi\r\n-- note\r\nlocal x = 1\r\n");
}

#[test]
fn line_index_with_lf() {
    let text = "a\nbc\n\nd\n";
    let index = LineIndex::new(text);
    assert_eq!(index.line_count(), 4);
    assert_eq!(index.line_start(1), Some(0));
    assert_eq!(index.line_start(2), Some(2));
    assert_eq!(index.line_start(4), Some(6));
    assert_eq!(index.line_start(5), Some(text.len()), "one past the last line is the end");
    assert_eq!(index.line_start(6), None);
    assert_eq!(index.line_start(0), None);
    assert_eq!(index.lines(2, 3), Some(2..6));
    assert_eq!(index.lines(4, 4), Some(6..8));
    assert_eq!(index.lines(1, 4), Some(0..text.len()));
    assert_eq!(index.lines(0, 1), None);
    assert_eq!(index.lines(3, 2), None);
    assert_eq!(index.lines(4, 5), None);
    assert_eq!(index.line_text(text, 2), Some("bc"));
    assert_eq!(index.line_text(text, 3), Some(""));
    assert_eq!(index.line_text(text, 5), None);
    assert_eq!(index.newline(), "\n");
    assert!(index.ends_with_newline());
}

#[test]
fn line_index_with_crlf() {
    let text = "local a\r\n  b\r\n";
    let index = LineIndex::new(text);
    assert_eq!(index.line_count(), 2);
    assert_eq!(index.newline(), "\r\n");
    assert_eq!(index.line_start(2), Some(9));
    assert_eq!(index.lines(1, 1), Some(0..9), "includes the CRLF");
    assert_eq!(index.line_text(text, 1), Some("local a"));
    assert_eq!(index.line_text(text, 2), Some("  b"));
    assert_eq!(indent_of(index.line_text(text, 2).unwrap()), "  ");
}

#[test]
fn line_index_without_a_final_line_break() {
    let text = "a\r\nlast";
    let index = LineIndex::new(text);
    assert_eq!(index.line_count(), 2);
    assert_eq!(index.lines(2, 2), Some(3..7));
    assert_eq!(index.line_text(text, 2), Some("last"));
    assert_eq!(index.line_start(3), Some(7));
    assert!(!index.ends_with_newline());

    let one = LineIndex::new("x");
    assert_eq!(one.line_count(), 1);
    assert_eq!(one.newline(), "\n", "no line break at all");
    assert_eq!(one.lines(1, 1), Some(0..1));
}

#[test]
fn line_index_of_empty_texts() {
    for text in ["", "\u{feff}"] {
        let index = LineIndex::new(text);
        assert_eq!(index.line_count(), 0, "{text:?}");
        assert_eq!(index.line_start(1), Some(text.len()), "{text:?}");
        assert_eq!(index.lines(1, 1), None, "{text:?}");
        assert_eq!(index.line_of(0), 1);
    }
    let blank = LineIndex::new("\n\n");
    assert_eq!(blank.line_count(), 2);
    assert_eq!(blank.line_text("\n\n", 2), Some(""));
}

#[test]
fn line_index_skips_the_bom() {
    let text = "\u{feff}first\nsecond";
    let index = LineIndex::new(text);
    assert_eq!(index.line_count(), 2);
    assert_eq!(index.line_start(1), Some(3));
    assert_eq!(index.line_text(text, 1), Some("first"));
    assert_eq!(index.lines(1, 2), Some(3..text.len()));
}

#[test]
fn line_of_an_offset() {
    let text = "ab\ncd\n";
    let index = LineIndex::new(text);
    assert_eq!(index.line_of(0), 1);
    assert_eq!(index.line_of(2), 1, "the line break belongs to its line");
    assert_eq!(index.line_of(3), 2);
    assert_eq!(index.line_of(6), 2, "the end is on the last line");
    assert_eq!(index.line_of(99), 2);
    assert_eq!(LineIndex::new("\u{feff}x").line_of(1), 1, "inside the BOM");
}

#[test]
fn newline_follows_the_first_line_break() {
    assert_eq!(LineIndex::new("a\nb\r\n").newline(), "\n");
    assert_eq!(LineIndex::new("a\r\nb\n").newline(), "\r\n");
    assert_eq!(LineIndex::new("\r\n").newline(), "\r\n");
}

#[test]
fn resolve_sorts_files_and_skips_no_ops() {
    let dir = scratch("resolve");
    std::fs::write(dir.join("b.luau"), "local b = 1\n").unwrap();
    std::fs::write(dir.join("a.luau"), "local a = 1\n").unwrap();
    std::fs::write(dir.join("same.luau"), "keep\n").unwrap();
    let mut changes = Changes::new(&dir);
    assert!(changes.is_empty());
    changes.edit("b.luau", TextEdit::replace(10..11, "2"));
    changes.edit(".\\a.luau", TextEdit::replace(10..11, "3"));
    changes.edit("same.luau", TextEdit::replace(0..4, "keep"));
    changes.create("sub/new.md", "# New\n");
    assert!(!changes.is_empty());
    assert_eq!(changes.edit_count(), 3);
    let resolved = changes.resolve().unwrap();
    let paths: Vec<&str> = resolved.iter().map(|change| change.path.as_str()).collect();
    assert_eq!(paths, ["a.luau", "b.luau", "sub/new.md"]);
    assert_eq!(resolved[0].before.as_deref(), Some("local a = 1\n"));
    assert_eq!(resolved[0].after, "local a = 3\n");
    assert_eq!(resolved[2].before, None);
    assert_eq!(resolved[2].after, "# New\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn resolve_keeps_crlf_and_bom() {
    let dir = scratch("resolve-crlf");
    let text = "\u{feff}--[=[\r\n\t@within Server\r\n\tHi.\r\n]=]\r\nfunction Server.A() end\r\n";
    std::fs::write(dir.join("init.luau"), text).unwrap();
    let index = LineIndex::new(text);
    let mut changes = Changes::new(&dir);
    changes.edit("init.luau", TextEdit::delete(index.lines(2, 2).unwrap()));
    let resolved = changes.resolve().unwrap();
    assert_eq!(resolved[0].after, "\u{feff}--[=[\r\n\tHi.\r\n]=]\r\nfunction Server.A() end\r\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn resolve_errors() {
    let dir = scratch("resolve-errors");
    std::fs::write(dir.join("a.luau"), "abcdef").unwrap();

    let mut changes = Changes::new(&dir);
    changes.edit("missing.luau", TextEdit::insert(0, "x"));
    assert!(matches!(changes.resolve(), Err(ChangeError::Read { path, .. }) if path == "missing.luau"));

    let mut changes = Changes::new(&dir);
    changes.edit("a.luau", TextEdit::delete(0..3));
    changes.edit("a.luau", TextEdit::delete(2..4));
    let error = changes.resolve().unwrap_err();
    assert!(matches!(&error, ChangeError::Overlap { path, .. } if path == "a.luau"), "{error}");
    assert_eq!(error.to_string(), "a.luau: edits at bytes 0..3 and 2..4 overlap");

    let mut changes = Changes::new(&dir);
    changes.create("a.luau", "new");
    assert!(matches!(changes.resolve(), Err(ChangeError::Exists { path }) if path == "a.luau"));

    let mut changes = Changes::new(&dir);
    changes.create("b.luau", "one");
    changes.create("./b.luau", "two");
    assert!(matches!(changes.resolve(), Err(ChangeError::Exists { path }) if path == "b.luau"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn edits_to_a_created_file_apply_to_its_text() {
    let mut changes = Changes::new(scratch("resolve-created"));
    changes.create("docs/api/Server.md", "# `Server`\n");
    changes.edit("docs/api/Server.md", TextEdit::insert(11, "\n### `Server.Start`\n"));
    let resolved = changes.resolve().unwrap();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].before, None);
    assert_eq!(resolved[0].after, "# `Server`\n\n### `Server.Start`\n");
    let _ = std::fs::remove_dir_all(changes.root());
}

fn change(before: Option<&str>, after: &str) -> FileChange {
    FileChange {
        path: "src/init.luau".into(),
        before: before.map(str::to_owned),
        after: after.into(),
        removed: false,
    }
}

#[test]
fn diff_of_a_removed_file() {
    let removed = FileChange { removed: true, ..change(Some("# `Server`\n\nIntro.\n"), "") };
    assert_eq!(
        removed.diff(false),
        "--- a/src/init.luau\n+++ /dev/null\n@@ -1,3 +0,0 @@\n-# `Server`\n-\n-Intro.\n"
    );
    assert_eq!(removed.stats(), (0, 3));
    let empty = FileChange { removed: true, ..change(Some(""), "") };
    assert_eq!(empty.diff(false), "--- a/src/init.luau\n+++ /dev/null\n", "an empty file still shows");
}

#[test]
fn diff_is_unified_with_three_lines_of_context() {
    let lines: Vec<String> = (1..=20).map(|n| format!("{n}\n")).collect();
    let before = lines.concat();
    let after = format!("{}{}new\n", lines[..8].concat(), lines[9..].concat());
    let diff = change(Some(&before), &after).diff(false);
    assert_eq!(
        diff,
        "--- a/src/init.luau\n+++ b/src/init.luau\n\
         @@ -6,7 +6,6 @@\n 6\n 7\n 8\n-9\n 10\n 11\n 12\n\
         @@ -18,3 +17,4 @@\n 18\n 19\n 20\n+new\n"
    );
    assert_eq!(change(Some(&before), &after).stats(), (1, 1));

    // Changes six lines apart share a hunk, as in git.
    let after = format!("{}{}new\n", lines[..8].concat(), lines[9..15].concat());
    let diff = change(Some(&lines[..15].concat()), &after).diff(false);
    assert_eq!(diff.matches("@@ -").count(), 1, "{diff}");
}

#[test]
fn diff_of_crlf_text_hides_the_carriage_returns() {
    let diff = change(Some("a\r\nb\r\nc\r\n"), "a\r\nc\r\n").diff(false);
    assert_eq!(diff, "--- a/src/init.luau\n+++ b/src/init.luau\n@@ -1,3 +1,2 @@\n a\n-b\n c\n");
}

#[test]
fn diff_marks_a_missing_final_line_break() {
    let diff = change(Some("a\nb"), "a\nb\n").diff(false);
    assert_eq!(
        diff,
        "--- a/src/init.luau\n+++ b/src/init.luau\n@@ -1,2 +1,2 @@\n a\n-b\n\\ No newline at end of file\n+b\n"
    );
}

#[test]
fn diff_of_a_new_file() {
    let diff = change(None, "# `Server`\n\nIntro.\n").diff(false);
    assert_eq!(diff, "--- /dev/null\n+++ b/src/init.luau\n@@ -0,0 +1,3 @@\n+# `Server`\n+\n+Intro.\n");
    assert_eq!(change(None, "x\ny\n").stats(), (2, 0));
    assert_eq!(change(None, "").diff(false), "--- /dev/null\n+++ b/src/init.luau\n", "an empty new file");
    assert_eq!(change(Some("same\n"), "same\n").diff(false), "", "no change, no diff");
}

#[test]
fn diff_in_color() {
    let diff = change(Some("a\nb\n"), "a\nc\n").diff(true);
    assert_eq!(
        diff,
        "\x1b[1m--- a/src/init.luau\x1b[0m\n\x1b[1m+++ b/src/init.luau\x1b[0m\n\
         \x1b[36m@@ -1,2 +1,2 @@\x1b[0m\n a\n\x1b[31m-b\x1b[0m\n\x1b[32m+c\x1b[0m\n"
    );
}

#[test]
fn write_all_replaces_and_creates_files() {
    let dir = scratch("write");
    std::fs::write(dir.join("init.luau"), "--- @param a A\r\nlocal a = 1\r\n").unwrap();
    let mut changes = Changes::new(&dir);
    changes.edit("init.luau", TextEdit::delete(0..16));
    changes.create("docs/api/deep/Server.md", "# `Server`\r\n");
    let resolved = changes.resolve().unwrap();
    write_all(&dir, &resolved).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("init.luau")).unwrap(), "local a = 1\r\n");
    assert_eq!(std::fs::read_to_string(dir.join("docs/api/deep/Server.md")).unwrap(), "# `Server`\r\n");
    assert_eq!(files_in(&dir), ["docs/api/deep/Server.md", "init.luau"], "no temporary files left");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn write_all_refuses_files_changed_since_they_were_read() {
    let dir = scratch("write-stale");
    std::fs::write(dir.join("a.luau"), "one\n").unwrap();
    std::fs::write(dir.join("b.luau"), "two\n").unwrap();
    let mut changes = Changes::new(&dir);
    changes.edit("a.luau", TextEdit::replace(0..3, "ONE"));
    changes.edit("b.luau", TextEdit::replace(0..3, "TWO"));
    let resolved = changes.resolve().unwrap();
    std::fs::write(dir.join("b.luau"), "changed\n").unwrap();
    let error = write_all(&dir, &resolved).unwrap_err();
    assert!(error.to_string().contains("b.luau changed on disk"), "{error}");
    assert_eq!(std::fs::read_to_string(dir.join("a.luau")).unwrap(), "one\n", "nothing written");

    let mut changes = Changes::new(&dir);
    changes.create("c.md", "new\n");
    let resolved = changes.resolve().unwrap();
    std::fs::write(dir.join("c.md"), "someone else\n").unwrap();
    let error = write_all(&dir, &resolved).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists, "{error}");
    assert_eq!(std::fs::read_to_string(dir.join("c.md")).unwrap(), "someone else\n");

    let mut changes = Changes::new(&dir);
    changes.create("d.md", "new\n");
    let resolved = changes.resolve().unwrap();
    let twice = [resolved[0].clone(), resolved[0].clone()];
    assert_eq!(write_all(&dir, &twice).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn removed_files() {
    let dir = scratch("remove");
    std::fs::create_dir_all(dir.join("docs/api")).unwrap();
    std::fs::write(dir.join("docs/api/Server.md"), "# `Server`\n").unwrap();
    std::fs::write(dir.join("docs/api/Client.md"), "# `Client`\n").unwrap();

    let mut changes = Changes::new(&dir);
    changes.remove("docs/api/missing.md");
    assert!(matches!(changes.resolve(), Err(ChangeError::Read { path, .. }) if path == "docs/api/missing.md"));

    let mut changes = Changes::new(&dir);
    changes.remove("docs\\api\\Server.md");
    changes.edit("docs/api/Server.md", TextEdit::insert(0, "edits still have to fit"));
    changes.create("docs/api/Scratch.md", "created, then removed");
    changes.remove("docs/api/Scratch.md");
    assert!(!changes.is_empty());
    let resolved = changes.resolve().unwrap();
    assert_eq!(resolved.len(), 1, "{resolved:?}");
    assert_eq!(resolved[0].path, "docs/api/Server.md");
    assert!(resolved[0].removed);
    assert_eq!(resolved[0].before.as_deref(), Some("# `Server`\n"));
    assert_eq!(resolved[0].after, "");

    let mut bad = Changes::new(&dir);
    bad.remove("docs/api/Client.md");
    bad.edit("docs/api/Client.md", TextEdit::delete(0..99));
    assert!(matches!(bad.resolve(), Err(ChangeError::Overlap { .. })));

    write_all(&dir, &resolved).unwrap();
    assert_eq!(files_in(&dir), ["docs/api/Client.md"]);
    let error = write_all(&dir, &resolved).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "already gone: {error}");

    // Removing the last file removes the directories it leaves empty, but never the root.
    std::fs::write(dir.join("keep.txt"), "").unwrap();
    let mut last = Changes::new(&dir);
    last.remove("docs/api/Client.md");
    write_all(&dir, &last.resolve().unwrap()).unwrap();
    assert!(!dir.join("docs").exists(), "empty directories are removed");
    assert_eq!(files_in(&dir), ["keep.txt"]);
    std::fs::create_dir_all(dir.join("docs/api")).unwrap();
    std::fs::write(dir.join("docs/api/Server.md"), "").unwrap();
    std::fs::write(dir.join("docs/intro.md"), "").unwrap();
    let mut one = Changes::new(&dir);
    one.remove("docs/api/Server.md");
    write_all(&dir, &one.resolve().unwrap()).unwrap();
    assert_eq!(files_in(&dir), ["docs/intro.md", "keep.txt"], "`docs` still holds a file");
    assert!(!dir.join("docs/api").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
