//! The shared ending of every command that edits files: print the diff and a summary, and
//! write only with `--write`.

use std::io::Write as _;
use std::path::Path;

use anyhow::Context as _;
use gloss_edit::{Changes, FileChange};

use crate::WriteArgs;

/// Shows `changes` and applies them as `args` asks, returning the exit code (1 with `--check`
/// when anything would change). `what` is a present-tense verb phrase like "delete 3 lines".
pub fn finish(changes: &Changes, args: &WriteArgs, what: &str) -> anyhow::Result<u8> {
    let files = changes.resolve()?;
    finish_resolved(changes.root(), &files, args, what)
}

/// [`finish`] for changes already resolved with [`Changes::resolve`].
pub fn finish_resolved(root: &Path, files: &[FileChange], args: &WriteArgs, what: &str) -> anyhow::Result<u8> {
    if files.is_empty() {
        eprintln!("nothing to change");
        return Ok(0);
    }
    let count = plural(files.len(), "file");
    if args.write {
        gloss_edit::write_all(root, files).context("writing the changes")?;
        eprintln!("{} in {count}", past_tense(what));
        return Ok(0);
    }
    if !args.quiet {
        let color = args.color.enabled();
        let mut stdout = std::io::stdout().lock();
        for file in files {
            stdout.write_all(file.diff(color).as_bytes())?;
        }
        stdout.flush()?;
    }
    eprintln!("would {what} in {count}; run with --write to apply");
    Ok(u8::from(args.check))
}

/// `1 file`, `41 files`, `1,138 lines`, `2 fixes`, `3 entries`.
pub fn plural(count: usize, noun: &str) -> String {
    let consonant_y = noun.ends_with('y') && !noun[..noun.len() - 1].ends_with(['a', 'e', 'i', 'o', 'u']);
    let noun = match count {
        1 => noun.to_owned(),
        _ if noun.ends_with(['s', 'x', 'z']) || noun.ends_with("ch") || noun.ends_with("sh") => format!("{noun}es"),
        _ if consonant_y => format!("{}ies", &noun[..noun.len() - 1]),
        _ => format!("{noun}s"),
    };
    format!("{} {noun}", thousands(count))
}

/// `1138` as `1,138`.
pub fn thousands(count: usize) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `what` with its first word in the past tense: "delete 3 lines" is "deleted 3 lines".
fn past_tense(what: &str) -> String {
    let (verb, rest) = match what.split_once(' ') {
        Some((verb, rest)) => (verb, Some(rest)),
        None => (what, None),
    };
    let past = match verb {
        "write" => "wrote".to_owned(),
        "rewrite" => "rewrote".to_owned(),
        "make" => "made".to_owned(),
        "put" | "set" | "cut" => verb.to_owned(),
        _ if verb.ends_with('e') => format!("{verb}d"),
        _ if verb.len() > 1 && verb.ends_with('y') && !verb[..verb.len() - 1].ends_with(['a', 'e', 'o', 'u']) => {
            format!("{}ied", &verb[..verb.len() - 1])
        }
        _ => format!("{verb}ed"),
    };
    match rest {
        Some(rest) => format!("{past} {rest}"),
        None => past,
    }
}

#[cfg(test)]
mod tests {
    use super::{past_tense, plural, thousands};

    #[test]
    fn summaries_read_well() {
        assert_eq!(past_tense("delete 1,138 lines (1,138 tags)"), "deleted 1,138 lines (1,138 tags)");
        assert_eq!(past_tense("apply 12 fixes"), "applied 12 fixes");
        assert_eq!(past_tense("eject 3 entries"), "ejected 3 entries");
        assert_eq!(past_tense("inline 3 entries"), "inlined 3 entries");
        assert_eq!(past_tense("update 2 signature blocks"), "updated 2 signature blocks");
        assert_eq!(past_tense("add 4 stubs"), "added 4 stubs");
        assert_eq!(past_tense("sync"), "synced");
        assert_eq!(past_tense("write 2 files"), "wrote 2 files");
        assert_eq!(past_tense("move"), "moved");
        assert_eq!(past_tense("destroy"), "destroyed");
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1138), "1,138");
        assert_eq!(thousands(1234567), "1,234,567");
        assert_eq!(plural(1, "file"), "1 file");
        assert_eq!(plural(41, "file"), "41 files");
        assert_eq!(plural(1138, "line"), "1,138 lines");
        assert_eq!(plural(2, "fix"), "2 fixes");
        assert_eq!(plural(1, "fix"), "1 fix");
        assert_eq!(plural(0, "fix"), "0 fixes");
        assert_eq!(plural(3, "entry"), "3 entries");
        assert_eq!(plural(2, "summary"), "2 summaries");
        assert_eq!(plural(2, "key"), "2 keys");
        assert_eq!(plural(1, "entry"), "1 entry");
    }
}
