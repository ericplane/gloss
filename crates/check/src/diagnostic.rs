//! [`Diagnostic`]s and machine-applicable [`Fix`]es.

use std::cmp::Ordering;
use std::ops::{Range, RangeInclusive};

use serde::{Deserialize, Serialize};

use crate::baseline::normalize_message;
use crate::{Fingerprint, Level, Rule};

/// One finding from a rule. `message` and `help` are one lowercase line with no trailing
/// period, with code in backticks.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Diagnostic {
    /// The rule that found the problem.
    pub rule: Rule,
    /// How seriously the finding is taken.
    pub level: Level,
    /// The file, relative to the project root, with `/` separators.
    pub file: String,
    /// The 1-based line, or 0 when the finding is about the file as a whole.
    pub line: u32,
    /// The 1-based column, counted in characters, when the rule knows it.
    pub column: Option<u32>,
    /// The symbol, as docs write it: `Signal:Connect` for a method, `Signal.Connect` otherwise.
    pub symbol: Option<String>,
    /// What is wrong.
    pub message: String,
    /// What to do about it, such as ``did you mean `Server.GetMyRank`?``.
    pub help: Option<String>,
    /// An edit that fixes the problem without human judgement, for `gloss fix`.
    pub fix: Option<Fix>,
}

impl Diagnostic {
    /// A finding at the rule's default level; `file` is normalized to `/` with no leading `./`.
    pub fn new(rule: Rule, file: impl Into<String>, line: u32, message: impl Into<String>) -> Self {
        Diagnostic {
            rule,
            level: rule.default_level(),
            file: normalize_path(&file.into()),
            line,
            column: None,
            symbol: None,
            message: message.into(),
            help: None,
            fix: None,
        }
    }

    /// Sets the level.
    #[must_use]
    pub fn with_level(mut self, level: Level) -> Self {
        self.level = level;
        self
    }

    /// Sets the 1-based column.
    #[must_use]
    pub fn with_column(mut self, column: u32) -> Self {
        self.column = Some(column);
        self
    }

    /// Sets the symbol the finding is about.
    #[must_use]
    pub fn with_symbol(mut self, symbol: impl Into<String>) -> Self {
        self.symbol = Some(symbol.into());
        self
    }

    /// Sets the help text.
    #[must_use]
    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// Sets the fix.
    #[must_use]
    pub fn with_fix(mut self, fix: Fix) -> Self {
        self.fix = Some(fix);
        self
    }

    /// `path:line:col`, `path:line` without a column, or `path` for a file-level finding.
    pub fn location(&self) -> String {
        match (self.line, self.column) {
            (0, _) => self.file.clone(),
            (line, None) => format!("{}:{line}", self.file),
            (line, Some(column)) => format!("{}:{line}:{column}", self.file),
        }
    }

    /// The identity a [`Baseline`](crate::Baseline) records: no line, column, level, help or fix.
    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint {
            file: normalize_path(&self.file),
            rule: self.rule.id().to_owned(),
            symbol: self.symbol.clone(),
            message: normalize_message(&self.message),
        }
    }
}

/// A machine-applicable edit of one or more files, applied whole or not at all.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Fix {
    /// The file to edit, relative to the project root, with `/` separators.
    pub file: String,
    /// The part of the file to replace.
    pub range: FixRange,
    /// The new text; empty to delete.
    pub replacement: String,
    /// Further edits, in [`Fix::file`] unless they name another file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<FixEdit>,
    /// Whether `gloss fix` applies it without being asked.
    #[serde(default, skip_serializing_if = "Applicability::is_safe")]
    pub applicability: Applicability,
}

/// One further edit of a [`Fix`]: in the fix's own file, or in the file it names.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FixEdit {
    /// The file to edit when not the fix's own; `None`, and absent from JSON, for the fix's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The part of the file to replace.
    pub range: FixRange,
    /// The new text; empty to delete.
    pub replacement: String,
}

impl FixEdit {
    /// Replaces bytes `bytes` of the fix's own file with `replacement`.
    pub fn replace_bytes(bytes: Range<usize>, replacement: impl Into<String>) -> FixEdit {
        FixEdit {
            file: None,
            range: FixRange::Bytes {
                start: bytes.start,
                end: bytes.end,
            },
            replacement: replacement.into(),
        }
    }

    /// Replaces lines `lines` (1-based, inclusive) of the fix's own file with `replacement`.
    pub fn replace_lines(lines: RangeInclusive<u32>, replacement: impl Into<String>) -> FixEdit {
        FixEdit {
            file: None,
            range: FixRange::Lines {
                start: *lines.start(),
                end: *lines.end(),
            },
            replacement: replacement.into(),
        }
    }

    /// Replaces the first `find` on line `line` (1-based) of the fix's own file.
    pub fn replace_text(
        line: u32,
        find: impl Into<String>,
        replacement: impl Into<String>,
    ) -> FixEdit {
        FixEdit {
            file: None,
            range: FixRange::Text {
                line,
                find: find.into(),
            },
            replacement: replacement.into(),
        }
    }

    /// The same edit in `file` (relative to the project root) instead of the fix's own file.
    #[must_use]
    pub fn in_file(mut self, file: impl Into<String>) -> FixEdit {
        self.file = Some(normalize_path(&file.into()));
        self
    }
}

/// Whether a [`Fix`] needs a person to confirm it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Applicability {
    /// Changes nothing the author meant: `gloss fix` applies it.
    #[default]
    Safe,
    /// Guesses at intent: `gloss fix` applies it only when asked for suggested fixes.
    Suggested,
}

impl Applicability {
    /// True for [`Applicability::Safe`].
    pub fn is_safe(&self) -> bool {
        *self == Applicability::Safe
    }
}

/// The part of a file that a [`Fix`] replaces.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum FixRange {
    /// Bytes `start..end` of the file's UTF-8 text. `start == end` inserts at `start`.
    Bytes {
        /// Byte offset of the first replaced byte.
        start: usize,
        /// Byte offset just past the last replaced byte.
        end: usize,
    },
    /// Whole lines `start..=end`, including the line break that ends line `end`.
    /// The replacement should end with a line break unless it is empty.
    Lines {
        /// The first replaced line, 1-based.
        start: u32,
        /// The last replaced line, 1-based and inclusive.
        end: u32,
    },
    /// The first occurrence of `find` on line `line`, not counting the line break.
    Text {
        /// The line to search, 1-based.
        line: u32,
        /// The exact text to replace. Never empty.
        find: String,
    },
}

impl Fix {
    /// Replaces bytes `bytes` of `file` with `replacement`.
    pub fn replace_bytes(
        file: impl Into<String>,
        bytes: Range<usize>,
        replacement: impl Into<String>,
    ) -> Fix {
        Fix {
            file: normalize_path(&file.into()),
            range: FixRange::Bytes {
                start: bytes.start,
                end: bytes.end,
            },
            replacement: replacement.into(),
            more: Vec::new(),
            applicability: Applicability::Safe,
        }
    }

    /// Replaces the whole lines `lines` (1-based, inclusive) of `file` with `replacement`.
    pub fn replace_lines(
        file: impl Into<String>,
        lines: RangeInclusive<u32>,
        replacement: impl Into<String>,
    ) -> Fix {
        Fix {
            file: normalize_path(&file.into()),
            range: FixRange::Lines {
                start: *lines.start(),
                end: *lines.end(),
            },
            replacement: replacement.into(),
            more: Vec::new(),
            applicability: Applicability::Safe,
        }
    }

    /// Replaces the first `find` on line `line` (1-based) of `file` with `replacement`.
    pub fn replace_text(
        file: impl Into<String>,
        line: u32,
        find: impl Into<String>,
        replacement: impl Into<String>,
    ) -> Fix {
        Fix {
            file: normalize_path(&file.into()),
            range: FixRange::Text {
                line,
                find: find.into(),
            },
            replacement: replacement.into(),
            more: Vec::new(),
            applicability: Applicability::Safe,
        }
    }

    /// Marks the fix as [`Applicability::Suggested`].
    #[must_use]
    pub fn suggested(mut self) -> Self {
        self.applicability = Applicability::Suggested;
        self
    }

    /// Adds a [`FixEdit::replace_text`] in this fix's file.
    #[must_use]
    pub fn and_replace_text(
        self,
        line: u32,
        find: impl Into<String>,
        replacement: impl Into<String>,
    ) -> Self {
        self.and(FixEdit::replace_text(line, find, replacement))
    }

    /// Adds a further edit, in this fix's file or one named with [`FixEdit::in_file`].
    #[must_use]
    pub fn and(mut self, mut edit: FixEdit) -> Self {
        if edit.file.as_deref() == Some(self.file.as_str()) {
            edit.file = None;
        }
        self.more.push(edit);
        self
    }

    /// Every file the fix edits, its own ([`Fix::file`]) first, each once.
    pub fn files(&self) -> Vec<&str> {
        let mut files = vec![self.file.as_str()];
        for file in self.more.iter().filter_map(|edit| edit.file.as_deref()) {
            if !files.contains(&file) {
                files.push(file);
            }
        }
        files
    }

    /// Every edit, the first one first, as `(file, range, replacement)`.
    pub fn edits(&self) -> impl Iterator<Item = (&str, &FixRange, &str)> {
        std::iter::once((
            self.file.as_str(),
            &self.range,
            self.replacement.as_str(),
        ))
        .chain(self.more.iter().map(|edit| {
            (
                edit.file.as_deref().unwrap_or(self.file.as_str()),
                &edit.range,
                edit.replacement.as_str(),
            )
        }))
    }

    /// The byte ranges this fix's edits in `file` replace in `source`, sorted, with their
    /// replacements. `None` if an edit does not fit or two overlap.
    pub fn to_bytes_in<'f>(
        &'f self,
        file: &str,
        source: &str,
    ) -> Option<Vec<(Range<usize>, &'f str)>> {
        let file = normalize_path(file);
        let mut edits = self
            .edits()
            .filter(|(edited, ..)| *edited == file)
            .map(|(_, range, replacement)| Some((range.to_bytes(source)?, replacement)))
            .collect::<Option<Vec<_>>>()?;
        edits.sort_by_key(|(bytes, _)| (bytes.start, bytes.end));
        let overlap = edits.windows(2).any(|pair| {
            let (first, second) = (&pair[0].0, &pair[1].0);
            second.start < first.end || (first.is_empty() && second.start == first.start)
        });
        (!overlap).then_some(edits)
    }

    /// [`Fix::to_bytes_in`] for the fix's own file; `None` for a fix that edits other files too.
    pub fn to_bytes<'f>(&'f self, source: &str) -> Option<Vec<(Range<usize>, &'f str)>> {
        if self.files().len() > 1 {
            return None;
        }
        self.to_bytes_in(&self.file, source)
    }

    /// Applies the fix to `source`, the text of [`Fix::file`].
    /// `None` if it does not fit (the file changed) or also edits other files.
    pub fn apply(&self, source: &str) -> Option<String> {
        let edits = self.to_bytes(source)?;
        Some(splice(source, edits))
    }

    /// Applies the fix to every file it edits, reading each through `read`. Returns each file's
    /// new text, or `None` if a file cannot be read or an edit does not fit.
    pub fn apply_all(
        &self,
        mut read: impl FnMut(&str) -> Option<String>,
    ) -> Option<Vec<(String, String)>> {
        self.files()
            .into_iter()
            .map(|file| {
                let source = read(file)?;
                let edits = self.to_bytes_in(file, &source)?;
                Some((file.to_owned(), splice(&source, edits)))
            })
            .collect()
    }
}

/// `source` with each of `edits` (sorted, not overlapping) in place.
fn splice(source: &str, edits: Vec<(Range<usize>, &str)>) -> String {
    let mut fixed = String::with_capacity(source.len());
    let mut cursor = 0;
    for (bytes, replacement) in edits {
        fixed.push_str(&source[cursor..bytes.start]);
        fixed.push_str(replacement);
        cursor = bytes.end;
    }
    fixed.push_str(&source[cursor..]);
    fixed
}

impl FixRange {
    /// The byte range this covers in `source`, or `None` if it is reversed, out of bounds,
    /// splits a character, names line 0, or its text is not on its line.
    pub fn to_bytes(&self, source: &str) -> Option<Range<usize>> {
        match *self {
            FixRange::Text { line, ref find } => {
                if find.is_empty() {
                    return None;
                }
                let whole = FixRange::Lines {
                    start: line,
                    end: line,
                }
                .to_bytes(source)?;
                let text = &source[whole.clone()];
                let text = text.strip_suffix('\n').unwrap_or(text);
                let text = text.strip_suffix('\r').unwrap_or(text);
                let at = whole.start + text.find(find.as_str())?;
                Some(at..at + find.len())
            }
            FixRange::Bytes { start, end } => (start <= end
                && end <= source.len()
                && source.is_char_boundary(start)
                && source.is_char_boundary(end))
            .then_some(start..end),
            FixRange::Lines { start, end } => {
                if start == 0 || start > end {
                    return None;
                }
                let mut line_starts = vec![0];
                line_starts.extend(source.match_indices('\n').map(|(at, _)| at + 1));
                // A trailing line break ends the last line rather than starting a new one.
                let lines = if source.ends_with('\n') || source.is_empty() {
                    line_starts.len() - 1
                } else {
                    line_starts.len()
                };
                let (start, end) = (start as usize, end as usize);
                if end > lines {
                    return None;
                }
                let from = line_starts[start - 1];
                let to = line_starts.get(end).copied().unwrap_or(source.len());
                Some(from..to)
            }
        }
    }
}

/// Forward slashes and no leading `./`, so paths compare equal across platforms.
pub(crate) fn normalize_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut rest = path.as_str();
    while let Some(stripped) = rest.strip_prefix("./") {
        rest = stripped;
    }
    rest.to_owned()
}

/// Report order: file, line, rule id, then the other fields, so it is fully deterministic.
pub(crate) fn report_order(a: &Diagnostic, b: &Diagnostic) -> Ordering {
    sort_key(a).cmp(&sort_key(b))
}

type SortKey<'a> = (
    &'a str,
    u32,
    &'static str,
    Option<u32>,
    Option<&'a str>,
    &'a str,
    Level,
    Option<&'a str>,
);

fn sort_key(d: &Diagnostic) -> SortKey<'_> {
    (
        &d.file,
        d.line,
        d.rule.id(),
        d.column,
        d.symbol.as_deref(),
        &d.message,
        d.level,
        d.help.as_deref(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Diagnostic {
        Diagnostic::new(
            Rule::ParamMismatch,
            "src/Signal.luau",
            148,
            "`Signal.Connect` documents `handler`; the parameter is `fn`",
        )
    }

    #[test]
    fn new_uses_the_default_level_and_normalises_the_path() {
        let d = Diagnostic::new(Rule::OrphanDoc, ".\\docs\\api\\Server.md", 3, "gone");
        assert_eq!(d.level, Level::Deny);
        assert_eq!(d.file, "docs/api/Server.md");
        assert_eq!(
            (d.column, d.symbol, d.help, d.fix),
            (None, None, None, None)
        );
    }

    #[test]
    fn location_forms() {
        assert_eq!(sample().location(), "src/Signal.luau:148");
        assert_eq!(sample().with_column(9).location(), "src/Signal.luau:148:9");
        let file_level =
            Diagnostic::new(Rule::ParseError, "src/Broken.luau", 0, "x").with_column(3);
        assert_eq!(file_level.location(), "src/Broken.luau");
    }

    #[test]
    fn json_shape() {
        let d = sample().with_column(5).with_fix(Fix::replace_lines(
            "docs/api/Signal.md",
            7..=8,
            "fn\n",
        ));
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(
            json,
            concat!(
                r#"{"rule":"param-mismatch","level":"warn","file":"src/Signal.luau","line":148,"column":5,"#,
                r#""symbol":null,"message":"`Signal.Connect` documents `handler`; the parameter is `fn`","#,
                r#""help":null,"fix":{"file":"docs/api/Signal.md","range":{"kind":"lines","start":7,"end":8},"#,
                r#""replacement":"fn\n"}}"#
            )
        );
        assert_eq!(serde_json::from_str::<Diagnostic>(&json).unwrap(), d);
    }

    #[test]
    fn optional_fields_may_be_missing_in_json() {
        let d: Diagnostic = serde_json::from_str(
            r#"{"rule":"orphan-doc","level":"deny","file":"a.md","line":1,"message":"m"}"#,
        )
        .unwrap();
        assert_eq!(d, Diagnostic::new(Rule::OrphanDoc, "a.md", 1, "m"));
    }

    #[test]
    fn byte_fixes() {
        let source = "local x = handler";
        let replace = Fix::replace_bytes("a.luau", 10..17, "fn");
        assert_eq!(replace.apply(source).as_deref(), Some("local x = fn"));
        let insert = Fix::replace_bytes("a.luau", 6..6, "y, ");
        assert_eq!(
            insert.apply(source).as_deref(),
            Some("local y, x = handler")
        );
        let delete = Fix::replace_bytes("a.luau", 0..6, "");
        assert_eq!(delete.apply(source).as_deref(), Some("x = handler"));
        let whole = Fix::replace_bytes("a.luau", 0..17, "");
        assert_eq!(whole.apply(source).as_deref(), Some(""));
    }

    #[test]
    fn byte_fixes_that_do_not_fit_are_refused() {
        let source = "héllo";
        assert_eq!(Fix::replace_bytes("a", 0..99, "").apply(source), None);
        assert_eq!(
            Fix::replace_bytes("a", 2..3, "").apply(source),
            None,
            "splits `é`"
        );
        let reversed = Fix {
            file: "a".into(),
            range: FixRange::Bytes { start: 3, end: 1 },
            replacement: String::new(),
            more: Vec::new(),
            applicability: Applicability::Safe,
        };
        assert_eq!(reversed.apply(source), None);
        assert_eq!(
            Fix::replace_bytes("a", 1..3, "e").apply(source).as_deref(),
            Some("hello")
        );
    }

    #[test]
    fn line_fixes() {
        let source = "one\ntwo\nthree\n";
        let middle = Fix::replace_lines("a", 2..=2, "TWO\n");
        assert_eq!(middle.apply(source).as_deref(), Some("one\nTWO\nthree\n"));
        let span = Fix::replace_lines("a", 1..=2, "");
        assert_eq!(span.apply(source).as_deref(), Some("three\n"));
        let last = Fix::replace_lines("a", 3..=3, "3\n");
        assert_eq!(last.apply(source).as_deref(), Some("one\ntwo\n3\n"));
    }

    #[test]
    fn line_fixes_without_a_trailing_newline_or_with_crlf() {
        let no_newline = "one\ntwo";
        assert_eq!(
            Fix::replace_lines("a", 2..=2, "2")
                .apply(no_newline)
                .as_deref(),
            Some("one\n2")
        );
        assert_eq!(
            Fix::replace_lines("a", 1..=1, "")
                .apply(no_newline)
                .as_deref(),
            Some("two")
        );
        let crlf = "one\r\ntwo\r\nthree\r\n";
        assert_eq!(
            Fix::replace_lines("a", 2..=2, "2\r\n")
                .apply(crlf)
                .as_deref(),
            Some("one\r\n2\r\nthree\r\n")
        );
    }

    #[test]
    fn line_fixes_that_do_not_fit_are_refused() {
        let source = "one\ntwo\n";
        assert_eq!(
            Fix::replace_lines("a", 0..=1, "").apply(source),
            None,
            "line 0"
        );
        assert_eq!(
            Fix::replace_lines("a", 3..=3, "").apply(source),
            None,
            "past the end"
        );
        assert_eq!(
            FixRange::Lines { start: 2, end: 1 }.to_bytes(source),
            None,
            "reversed"
        );
        assert_eq!(
            Fix::replace_lines("a", 1..=1, "").apply(""),
            None,
            "empty file"
        );
        assert_eq!(
            FixRange::Lines { start: 2, end: 2 }.to_bytes(source),
            Some(4..8)
        );
    }

    #[test]
    fn text_fixes_replace_the_first_match_on_their_line() {
        let source = "@param p Player\n--- @param handler fn -- handler\r\nend\n";
        let rename = Fix::replace_text("a", 2, "handler", "fn");
        assert_eq!(
            rename.apply(source).as_deref(),
            Some("@param p Player\n--- @param fn fn -- handler\r\nend\n"),
            "only the first match, and only on line 2"
        );
        let delete = Fix::replace_text("a", 1, "p Player", "p");
        assert_eq!(
            delete.apply(source).as_deref(),
            Some("@param p\n--- @param handler fn -- handler\r\nend\n")
        );
        assert_eq!(
            FixRange::Text {
                line: 3,
                find: "end".into()
            }
            .to_bytes("a\nb\nend"),
            Some(4..7),
            "the last line needs no line break"
        );
    }

    #[test]
    fn text_fixes_that_do_not_fit_are_refused() {
        let source = "one\ntwo\n";
        let find = |line: u32, find: &str| FixRange::Text {
            line,
            find: find.into(),
        };
        assert_eq!(find(1, "two").to_bytes(source), None, "on another line");
        assert_eq!(find(1, "one\n").to_bytes(source), None, "not past the line");
        assert_eq!(find(3, "x").to_bytes(source), None, "past the end");
        assert_eq!(find(0, "one").to_bytes(source), None, "line 0");
        assert_eq!(find(1, "").to_bytes(source), None, "empty text");
    }

    /// Moves `.Limit`'s description from `src/init.luau` onto its field in `src/Types.luau`.
    fn two_file_fix() -> Fix {
        Fix::replace_text(
            "src/Types.luau",
            2,
            "\tLimit: number?,",
            "\t--- At most.\n\tLimit: number?,",
        )
        .and(FixEdit::replace_lines(3..=3, "").in_file("src\\init.luau"))
    }

    const TYPES: &str = "export type Filter = {\n\tLimit: number?,\n}\n";
    const INIT: &str = "--[=[\n\t@interface Filter\n\t.Limit number? -- At most.\n]=]\n";

    fn read(file: &str) -> Option<String> {
        match file {
            "src/Types.luau" => Some(TYPES.to_owned()),
            "src/init.luau" => Some(INIT.to_owned()),
            _ => None,
        }
    }

    #[test]
    fn a_fix_can_edit_several_files() {
        let fix = two_file_fix();
        assert_eq!(fix.files(), ["src/Types.luau", "src/init.luau"]);
        assert_eq!(
            fix.edits().map(|(file, ..)| file).collect::<Vec<_>>(),
            ["src/Types.luau", "src/init.luau"]
        );
        assert_eq!(
            fix.apply_all(read),
            Some(vec![
                (
                    "src/Types.luau".to_owned(),
                    "export type Filter = {\n\t--- At most.\n\tLimit: number?,\n}\n".to_owned()
                ),
                (
                    "src/init.luau".to_owned(),
                    "--[=[\n\t@interface Filter\n]=]\n".to_owned()
                ),
            ])
        );
        let line = "\t.Limit number? -- At most.\n";
        let start = INIT.find(line).unwrap();
        assert_eq!(
            fix.to_bytes_in("src/init.luau", INIT),
            Some(vec![(start..start + line.len(), "")])
        );
        assert_eq!(
            fix.to_bytes_in("src/other.luau", ""),
            Some(vec![]),
            "edits nothing there"
        );
        // One file's text is not enough to apply the whole fix.
        assert_eq!(fix.apply(TYPES), None);
        assert_eq!(fix.to_bytes(TYPES), None);
    }

    #[test]
    fn a_fix_in_several_files_applies_whole_or_not_at_all() {
        let fix = two_file_fix();
        let stale = |file: &str| match file {
            "src/init.luau" => Some("--[=[\n]=]\n".to_owned()), // no line 3 any more
            file => read(file),
        };
        assert_eq!(fix.apply_all(stale), None);
        let missing = |file: &str| (file == "src/Types.luau").then(|| TYPES.to_owned());
        assert_eq!(fix.apply_all(missing), None);
    }

    #[test]
    fn an_edit_in_the_fix_s_own_file_names_no_file() {
        let fix = Fix::replace_lines("src/a.luau", 1..=1, "")
            .and(FixEdit::replace_lines(3..=3, "").in_file("./src/a.luau"))
            .and(FixEdit::replace_bytes(2..3, "two"));
        assert!(fix.more.iter().all(|edit| edit.file.is_none()), "{fix:?}");
        assert_eq!(fix.files(), ["src/a.luau"]);
        assert_eq!(fix.apply("1\n2\n3\n").as_deref(), Some("two\n"));
    }

    #[test]
    fn several_file_json_shape() {
        let fix = two_file_fix().and_replace_text(2, "Limit", "Limit");
        let json = serde_json::to_string(&fix).unwrap();
        assert_eq!(
            json,
            concat!(
                r#"{"file":"src/Types.luau","range":{"kind":"text","line":2,"find":"\tLimit: number?,"},"#,
                r#""replacement":"\t--- At most.\n\tLimit: number?,","more":["#,
                r#"{"file":"src/init.luau","range":{"kind":"lines","start":3,"end":3},"replacement":""},"#,
                r#"{"range":{"kind":"text","line":2,"find":"Limit"},"replacement":"Limit"}]}"#
            )
        );
        assert_eq!(serde_json::from_str::<Fix>(&json).unwrap(), fix);
        // An edit without a file is in the fix's own file.
        let old: Fix = serde_json::from_str(
            r#"{"file":"a.luau","range":{"kind":"lines","start":1,"end":1},"replacement":"",
                "more":[{"range":{"kind":"lines","start":3,"end":3},"replacement":""}]}"#,
        )
        .unwrap();
        assert_eq!(old.files(), ["a.luau"]);
        assert_eq!(old.apply("1\n2\n3\n").as_deref(), Some("2\n"));
    }

    #[test]
    fn fix_paths_are_normalised() {
        assert_eq!(
            Fix::replace_bytes("docs\\api\\A.md", 0..0, "").file,
            "docs/api/A.md"
        );
        assert_eq!(normalize_path("././src/a.luau"), "src/a.luau");
    }
}
