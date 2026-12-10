//! Text edits, diffs and safe writes for the commands that rewrite files.
//!
//! Edits are byte ranges of the text as read, so files keep their line endings and byte-order mark.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::ops::Range;
use std::path::{Path, PathBuf};

use similar::udiff::UnifiedHunkHeader;
use similar::{ChangeTag, TextDiff};

const BOM: &str = "\u{feff}";

/// The length in bytes of `text`'s leading byte-order mark: 3 or 0.
pub fn bom_len(text: &str) -> usize {
    if text.starts_with(BOM) { BOM.len() } else { 0 }
}

/// One replacement in a file's text: bytes `range` become `text`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TextEdit {
    pub range: Range<usize>,
    pub text: String,
}

impl TextEdit {
    pub fn replace(range: Range<usize>, text: impl Into<String>) -> Self {
        TextEdit { range, text: text.into() }
    }

    pub fn insert(at: usize, text: impl Into<String>) -> Self {
        TextEdit { range: at..at, text: text.into() }
    }

    pub fn delete(range: Range<usize>) -> Self {
        TextEdit { range, text: String::new() }
    }
}

/// Two edits that touch the same bytes, or one range twice when it does not fit the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlap {
    pub first: Range<usize>,
    pub second: Range<usize>,
}

impl std::fmt::Display for Overlap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.first == self.second {
            return write!(
                f,
                "edit at bytes {}..{} does not fit the text",
                self.first.start, self.first.end
            );
        }
        write!(
            f,
            "edits at bytes {}..{} and {}..{} overlap",
            self.first.start, self.first.end, self.second.start, self.second.end
        )
    }
}

impl std::error::Error for Overlap {}

/// Applies `edits`, in any order, all at once against the original `text`; edits that start
/// at one offset keep their order. Fails when two overlap or a range does not fit.
pub fn apply(text: &str, edits: &[TextEdit]) -> Result<String, Overlap> {
    for edit in edits {
        let range = &edit.range;
        if range.start > range.end
            || range.end > text.len()
            || !text.is_char_boundary(range.start)
            || !text.is_char_boundary(range.end)
        {
            return Err(Overlap { first: range.clone(), second: range.clone() });
        }
    }
    // Stable, so edits at one offset keep their order.
    let mut order: Vec<&TextEdit> = edits.iter().collect();
    order.sort_by_key(|edit| edit.range.start);

    let inserted: usize = edits.iter().map(|edit| edit.text.len()).sum();
    let mut out = String::with_capacity(text.len() + inserted);
    // `removed` is the last replaced range, which no later edit may start inside.
    let mut cursor = 0;
    let mut removed: Option<&Range<usize>> = None;
    let mut rest = order.as_slice();
    while let Some(first) = rest.first() {
        let start = first.range.start;
        let count = rest.iter().take_while(|edit| edit.range.start == start).count();
        let (group, tail) = rest.split_at(count);
        rest = tail;
        if start < cursor {
            let first_range = removed.cloned().unwrap_or(0..cursor);
            return Err(Overlap { first: first_range, second: group[0].range.clone() });
        }
        out.push_str(&text[cursor..start]);
        cursor = start;
        let mut replaced: Option<&Range<usize>> = None;
        for edit in group {
            if !edit.range.is_empty() {
                if let Some(previous) = replaced {
                    return Err(Overlap { first: previous.clone(), second: edit.range.clone() });
                }
                replaced = Some(&edit.range);
            }
            out.push_str(&edit.text);
        }
        if let Some(range) = replaced {
            cursor = range.end;
            removed = Some(range);
        }
    }
    out.push_str(&text[cursor..]);
    Ok(out)
}

/// Turns 1-based line numbers into byte ranges. Line 1 starts after a byte-order mark.
#[derive(Debug, Clone)]
pub struct LineIndex {
    starts: Vec<usize>,
    len: usize,
    crlf: bool,
    final_newline: bool,
}

impl LineIndex {
    pub fn new(text: &str) -> Self {
        let bom = bom_len(text);
        let mut starts = Vec::new();
        if text.len() > bom {
            starts.push(bom);
            starts.extend(
                text.match_indices('\n')
                    .map(|(at, _)| at + 1)
                    .filter(|&start| start < text.len()),
            );
        }
        let crlf = text.find('\n').is_some_and(|at| text[..at].ends_with('\r'));
        LineIndex { starts, len: text.len(), crlf, final_newline: text.ends_with('\n') }
    }

    /// Number of lines; a trailing line break does not start a new one.
    pub fn line_count(&self) -> u32 {
        self.starts.len() as u32
    }

    /// Byte offset where line `line` starts; `line_count() + 1` gives the end of the text.
    pub fn line_start(&self, line: u32) -> Option<usize> {
        let index = (line as usize).checked_sub(1)?;
        match index.cmp(&self.starts.len()) {
            std::cmp::Ordering::Less => Some(self.starts[index]),
            std::cmp::Ordering::Equal => Some(self.len),
            std::cmp::Ordering::Greater => None,
        }
    }

    /// Bytes of lines `first..=last` (1-based), including the line break that ends `last`.
    pub fn lines(&self, first: u32, last: u32) -> Option<Range<usize>> {
        if first == 0 || first > last || last > self.line_count() {
            return None;
        }
        Some(self.starts[first as usize - 1]..self.line_start(last + 1)?)
    }

    /// The text of line `line` without its line break (`\n` or `\r\n`).
    pub fn line_text<'t>(&self, text: &'t str, line: u32) -> Option<&'t str> {
        let whole = text.get(self.lines(line, line)?)?;
        Some(match whole.strip_suffix('\n') {
            Some(line) => line.strip_suffix('\r').unwrap_or(line),
            None => whole,
        })
    }

    /// The text's line break: `"\r\n"` when its first line break is CRLF, else `"\n"`.
    pub fn newline(&self) -> &'static str {
        if self.crlf { "\r\n" } else { "\n" }
    }

    /// Whether the text ends with a line break; if not, appended text must start with one.
    pub fn ends_with_newline(&self) -> bool {
        self.final_newline
    }

    /// The 1-based line holding byte `offset`; offsets past the end are on the last line.
    pub fn line_of(&self, offset: usize) -> u32 {
        (self.starts.partition_point(|&start| start <= offset) as u32).max(1)
    }
}

/// The leading whitespace of `line`.
pub fn indent_of(line: &str) -> &str {
    let end = line.len() - line.trim_start_matches([' ', '\t']).len();
    &line[..end]
}

/// Edits, new files and removed files under one root, by paths relative to it.
#[derive(Debug, Clone, Default)]
pub struct Changes {
    root: PathBuf,
    edits: Vec<(String, TextEdit)>,
    created: Vec<(String, String)>,
    removed: Vec<String>,
}

impl Changes {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Changes { root: root.into(), edits: Vec::new(), created: Vec::new(), removed: Vec::new() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Adds an edit to the file at `path`: to its text on disk, or the text this creates.
    pub fn edit(&mut self, path: &str, edit: TextEdit) {
        self.edits.push((normalize(path), edit));
    }

    /// Creates the file at `path` with `text`. Resolving fails if it already exists.
    pub fn create(&mut self, path: &str, text: impl Into<String>) {
        self.created.push((normalize(path), text.into()));
    }

    /// Deletes the file at `path`. Resolving fails if it does not exist.
    pub fn remove(&mut self, path: &str) {
        self.removed.push(normalize(path));
    }

    pub fn is_empty(&self) -> bool {
        self.edits.is_empty() && self.created.is_empty() && self.removed.is_empty()
    }

    /// Number of edits added with [`Changes::edit`], counting those that change nothing.
    pub fn edit_count(&self) -> usize {
        self.edits.len()
    }

    /// Adds every edit and new file of `other`, which should have the same root.
    pub fn extend(&mut self, other: Changes) {
        self.edits.extend(other.edits);
        self.created.extend(other.created);
        self.removed.extend(other.removed);
    }

    /// Reads every touched file and computes its new text, sorted by path, skipping no-ops.
    pub fn resolve(&self) -> Result<Vec<FileChange>, ChangeError> {
        let mut created: BTreeMap<&str, &str> = BTreeMap::new();
        for (path, text) in &self.created {
            if created.insert(path, text).is_some() || self.root.join(path).exists() {
                return Err(ChangeError::Exists { path: path.clone() });
            }
        }
        let removed: BTreeSet<&str> = self.removed.iter().map(String::as_str).collect();
        let mut edits: BTreeMap<&str, Vec<TextEdit>> = BTreeMap::new();
        for (path, edit) in &self.edits {
            edits.entry(path).or_default().push(edit.clone());
        }
        let paths: BTreeSet<&str> =
            created.keys().chain(edits.keys()).chain(removed.iter()).copied().collect();

        let mut changes = Vec::new();
        for path in paths {
            let removing = removed.contains(path);
            if removing && created.contains_key(path) {
                continue;
            }
            let before = match created.get(path) {
                Some(_) => None,
                None => Some(std::fs::read_to_string(self.root.join(path)).map_err(|error| {
                    ChangeError::Read { path: path.to_owned(), error }
                })?),
            };
            let base = created.get(path).copied().or(before.as_deref()).unwrap_or_default();
            let after = match edits.get(path) {
                Some(edits) => apply(base, edits)
                    .map_err(|overlap| ChangeError::Overlap { path: path.to_owned(), overlap })?,
                None => base.to_owned(),
            };
            if removing {
                changes.push(FileChange { path: path.to_owned(), before, after: String::new(), removed: true });
                continue;
            }
            if before.as_deref() == Some(after.as_str()) {
                continue;
            }
            changes.push(FileChange { path: path.to_owned(), before, after, removed: false });
        }
        Ok(changes)
    }
}

/// Why [`Changes::resolve`] failed.
#[derive(Debug)]
pub enum ChangeError {
    /// A file could not be read.
    Read { path: String, error: std::io::Error },
    /// Two edits to one file overlap.
    Overlap { path: String, overlap: Overlap },
    /// A file to create already exists, or is created twice.
    Exists { path: String },
}

impl std::fmt::Display for ChangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChangeError::Read { path, error } => write!(f, "reading {path}: {error}"),
            ChangeError::Overlap { path, overlap } => write!(f, "{path}: {overlap}"),
            ChangeError::Exists { path } => write!(f, "{path} already exists"),
        }
    }
}

impl std::error::Error for ChangeError {}

/// One file's old and new text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileChange {
    /// Relative to the root, `/` separators.
    pub path: String,
    /// `None` for a new file.
    pub before: Option<String>,
    /// Empty for a removed file.
    pub after: String,
    /// The file is deleted ([`Changes::remove`]).
    pub removed: bool,
}

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";
const CYAN: &str = "\x1b[36m";

impl FileChange {
    /// A unified diff with three lines of context, in ANSI colors when `color` is set.
    pub fn diff(&self, color: bool) -> String {
        let before = self.before.as_deref().unwrap_or("");
        let diff = TextDiff::from_lines(before, self.after.as_str());
        let groups = diff.grouped_ops(3);
        let mut out = String::new();
        if groups.is_empty() && self.before.is_some() && !self.removed {
            return out;
        }
        let old = match self.before {
            Some(_) => format!("--- a/{}", self.path),
            None => "--- /dev/null".to_owned(),
        };
        let new = match self.removed {
            true => "+++ /dev/null".to_owned(),
            false => format!("+++ b/{}", self.path),
        };
        paint_line(&mut out, &old, BOLD, color);
        paint_line(&mut out, &new, BOLD, color);
        for group in &groups {
            paint_line(&mut out, &UnifiedHunkHeader::new(group).to_string(), CYAN, color);
            for op in group {
                for change in diff.iter_changes(op) {
                    let (sign, style) = match change.tag() {
                        ChangeTag::Equal => (' ', ""),
                        ChangeTag::Delete => ('-', RED),
                        ChangeTag::Insert => ('+', GREEN),
                    };
                    let value = change.value();
                    let text = match value.strip_suffix('\n') {
                        Some(line) => line.strip_suffix('\r').unwrap_or(line),
                        None => value,
                    };
                    paint_line(&mut out, &format!("{sign}{text}"), style, color);
                    if change.missing_newline() {
                        out.push_str("\\ No newline at end of file\n");
                    }
                }
            }
        }
        out
    }

    /// Lines added and removed, as the diff counts them.
    pub fn stats(&self) -> (usize, usize) {
        let before = self.before.as_deref().unwrap_or("");
        let diff = TextDiff::from_lines(before, self.after.as_str());
        let (mut added, mut removed) = (0, 0);
        for change in diff.iter_all_changes() {
            match change.tag() {
                ChangeTag::Insert => added += 1,
                ChangeTag::Delete => removed += 1,
                ChangeTag::Equal => {}
            }
        }
        (added, removed)
    }
}

/// Appends `text` and a line break, wrapped in `style` when `color` is set.
fn paint_line(out: &mut String, text: &str, style: &str, color: bool) {
    if color && !style.is_empty() {
        let _ = writeln!(out, "{style}{text}{RESET}");
    } else {
        let _ = writeln!(out, "{text}");
    }
}

/// Writes every change under `root`, each file atomically, deleting directories left empty.
/// Writes nothing if a file changed since it was read or a new file already exists.
pub fn write_all(root: &Path, changes: &[FileChange]) -> std::io::Result<()> {
    let mut seen = BTreeSet::new();
    for change in changes {
        if !seen.insert(change.path.as_str()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} is changed twice; nothing was written", change.path),
            ));
        }
        let path = root.join(&change.path);
        match &change.before {
            Some(before) => {
                let current = std::fs::read_to_string(&path).map_err(|error| context(&change.path, error))?;
                if current != *before {
                    return Err(io::Error::other(format!(
                        "{} changed on disk since it was read; nothing was written",
                        change.path
                    )));
                }
            }
            None => {
                if path.exists() && !change.removed {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("{} already exists; nothing was written", change.path),
                    ));
                }
            }
        }
    }
    for change in changes {
        let path = root.join(&change.path);
        let done = if change.removed {
            match std::fs::remove_file(&path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound && change.before.is_none() => Ok(()),
                result => result,
            }
            .map(|()| remove_empty_parents(root, &path))
        } else {
            write_file(&path, change.after.as_bytes())
        };
        done.map_err(|error| context(&change.path, error))?;
    }
    Ok(())
}

/// Removes the empty directories above `path`, stopping before `root`.
fn remove_empty_parents(root: &Path, path: &Path) {
    let mut dir = path.parent();
    while let Some(current) = dir {
        if current == root || !current.starts_with(root) || std::fs::remove_dir(current).is_err() {
            break;
        }
        dir = current.parent();
    }
}

fn context(path: &str, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{path}: {error}"))
}

/// Writes `contents` to a new temporary file next to `path`, then renames it over `path`.
fn write_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a file path"))?
        .to_string_lossy();
    #[cfg(unix)]
    let permissions = std::fs::metadata(path).ok().map(|metadata| metadata.permissions());

    let mut attempt = 0u32;
    let (temp, mut file) = loop {
        let temp = dir.join(format!(".{name}.{}-{attempt}.gloss-tmp", std::process::id()));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => break (temp, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && attempt < 100 => attempt += 1,
            Err(error) => return Err(error),
        }
    };
    let written = (|| {
        file.write_all(contents)?;
        #[cfg(unix)]
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        file.sync_all()?;
        drop(file);
        rename(&temp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

/// `std::fs::rename`, retried briefly on Windows, where a scanner holding the file denies access.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 0u64;
    loop {
        match std::fs::rename(from, to) {
            Err(error)
                if cfg!(windows) && error.kind() == io::ErrorKind::PermissionDenied && tries < 10 =>
            {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20 * tries));
            }
            result => return result,
        }
    }
}

fn normalize(path: &str) -> String {
    let path = path.replace('\\', "/");
    path.trim_start_matches("./").to_owned()
}

#[cfg(test)]
mod tests;
