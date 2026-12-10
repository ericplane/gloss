//! Reading docs-folder files line by line, as CommonMark finds blocks: front matter is skipped,
//! fences and HTML comments hide headings, and only ATX headings count. A heading that is one
//! code span starts an [`Entry`]; any other heading is a [`Heading`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gloss_doc::{DocBlock, ProblemKind, Tag, TagKind};

use crate::{DocFile, Entry, FileProblem, Heading, Layout, ReviewMarker, SIGNATURE_INFO, SignatureBlock};

/// Parses one docs-folder file; `path` is relative to the project root. Never fails: problems
/// are listed in [`DocFile::problems`].
pub fn parse(path: &str, text: &str) -> DocFile {
    let lines = split_lines(text);
    let from = front_matter_end(text, &lines);
    let scan = Scan::new(text, &lines, from);
    let mut file = DocFile { path: path.to_owned(), newline: newline_of(text), ..DocFile::default() };
    let mut problems = Vec::new();

    for heading in &scan.headings {
        let line = number(heading.line);
        match &heading.kind {
            HeadingKind::Plain(text) => file.headings.push(Heading {
                level: heading.level,
                text: text.clone(),
                line,
                range: lines[heading.line].start..lines[heading.line].next,
            }),
            HeadingKind::Symbol(_) => {}
            HeadingKind::EmptySymbol => problems.push(problem(
                line,
                "this heading's code span is empty, so it names no symbol and the text under it belongs to nothing",
            )),
        }
    }

    for (index, heading) in scan.headings.iter().enumerate() {
        let HeadingKind::Symbol(symbol) = &heading.kind else { continue };
        let end = scan.headings[index + 1..]
            .iter()
            .find(|next| ends_entry(heading.level, next))
            .map_or(lines.len(), |next| next.line);
        let mut entry = read_entry(text, &lines, &scan, heading, symbol, end, &mut problems);
        entry.group = group_of(&scan.headings[..index], heading.level);
        file.entries.push(entry);
    }

    // An unclosed fence in an entry's body is reported by `gloss_doc::parse_entry` already.
    for &(line, kind) in &scan.unclosed {
        let line = number(line);
        let in_body = file.entries.iter().any(|entry| {
            let lines = entry.body.split('\n').count() as u32;
            !entry.body.is_empty() && entry.body_line <= line && line < entry.body_line + lines
        });
        match kind {
            SpanKind::Fence if !in_body => problems.push(problem(
                line,
                "this code fence is never closed; it is read as text, so the headings after it still count",
            )),
            SpanKind::Fence => {}
            SpanKind::Comment => problems.push(problem(
                line,
                "this HTML comment is never closed with `-->`; it is read as text, so the headings after it still count",
            )),
        }
    }

    problems.sort_by_key(|problem| problem.line);
    file.problems = problems;
    file
}

/// Reads and parses every `.md` file in a package's folder, recursively, sorted by path and
/// skipping hidden ones; a missing folder means no files.
pub fn load_package(project_root: &Path, layout: &Layout, package_short_name: &str) -> std::io::Result<Vec<DocFile>> {
    load_package_with(project_root, layout, package_short_name, &BTreeMap::new())
}

/// [`load_package`], with texts from `overlay` (keyed by path under `project_root`) instead of
/// disk where it has them; `None` stands for a deleted file, and new files are added.
pub fn load_package_with(
    project_root: &Path,
    layout: &Layout,
    package_short_name: &str,
    overlay: &BTreeMap<PathBuf, Option<String>>,
) -> std::io::Result<Vec<DocFile>> {
    let folder = layout.package_dir(package_short_name);
    let dir = project_root.join(&folder);
    let mut found = BTreeMap::new();
    if dir.is_dir() {
        let mut paths = Vec::new();
        collect_markdown(&dir, 0, &mut paths)?;
        for path in paths {
            found.insert(relative(project_root, &path), Source::Disk(path));
        }
    }
    let prefix = format!("{folder}/");
    for (path, text) in overlay {
        let Ok(rest) = path.strip_prefix(project_root) else { continue };
        let path = relative(Path::new(""), rest);
        let markdown = path.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("md"));
        let hidden = path.split('/').any(|part| part.starts_with('.'));
        if !path.starts_with(&prefix) || !markdown || hidden {
            continue;
        }
        match text {
            Some(text) => found.insert(path, Source::Text(text)),
            None => found.remove(&path),
        };
    }

    let mut files = Vec::with_capacity(found.len());
    for (path, source) in found {
        let file = match source {
            Source::Text(text) => parse(&path, text),
            Source::Disk(full) => match String::from_utf8(std::fs::read(&full)?) {
                Ok(text) => parse(&path, &text),
                Err(error) => {
                    let text = String::from_utf8_lossy(error.as_bytes()).into_owned();
                    let mut file = parse(&path, &text);
                    file.problems.insert(
                        0,
                        problem(0, "this file is not valid UTF-8; it was read with replacement characters"),
                    );
                    file
                }
            },
        };
        files.push(file);
    }
    Ok(files)
}

/// Where [`load_package_with`] reads a file from.
enum Source<'o> {
    Disk(PathBuf),
    Text(&'o str),
}

/// How deep [`collect_markdown`] goes, in case of a symlink loop.
const MAX_DEPTH: u32 = 32;

fn collect_markdown(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if depth > MAX_DEPTH {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            collect_markdown(&path, depth + 1, out)?;
        } else if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("md")) && path.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

/// `path` relative to `root`, with `/` separators.
fn relative(root: &Path, path: &Path) -> String {
    let path = path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/");
    path.trim_start_matches("./").to_owned()
}

/// One line of a file, as byte offsets.
#[derive(Debug, Clone, Copy)]
struct Line {
    /// The first byte of the line (after a byte-order mark, on line 1).
    start: usize,
    /// The end of the line's text, before its line break.
    end: usize,
    /// The start of the next line: after the line break, or the end of the file.
    next: usize,
}

/// The lines of `text`. A final line break ends the last line rather than starting a new one.
fn split_lines(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut start = if text.starts_with('\u{feff}') { '\u{feff}'.len_utf8() } else { 0 };
    while start < text.len() {
        let line = match text[start..].find('\n') {
            Some(at) => {
                let at = start + at;
                let end = if text[start..at].ends_with('\r') { at - 1 } else { at };
                Line { start, end, next: at + 1 }
            }
            None => Line { start, end: text.len(), next: text.len() },
        };
        start = line.next;
        lines.push(line);
    }
    lines
}

fn newline_of(text: &str) -> &'static str {
    match text.find('\n') {
        Some(at) if text[..at].ends_with('\r') => "\r\n",
        _ => "\n",
    }
}

/// A 0-based line index as a 1-based line number.
fn number(index: usize) -> u32 {
    u32::try_from(index + 1).unwrap_or(u32::MAX)
}

fn problem(line: u32, message: impl Into<String>) -> FileProblem {
    FileProblem { line, message: message.into() }
}

/// The index of the first line after YAML front matter, or 0 when there is none.
fn front_matter_end(text: &str, lines: &[Line]) -> usize {
    let delimiter = |index: usize, closing: bool| {
        let line = text[lines[index].start..lines[index].end].trim_end();
        line == "---" || (closing && line == "...")
    };
    if lines.is_empty() || !delimiter(0, false) {
        return 0;
    }
    (1..lines.len()).find(|&index| delimiter(index, true)).map_or(0, |close| close + 1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpanKind {
    Fence,
    Comment,
}

/// A fenced code block or an HTML comment: lines in which no heading is found.
#[derive(Debug, Clone)]
struct Span {
    kind: SpanKind,
    /// First and last line, inclusive: the fences, or the lines holding `<!--` and `-->`.
    first: usize,
    last: usize,
    /// A fence's info string, trimmed.
    info: String,
}

#[derive(Debug, Clone)]
enum HeadingKind {
    Plain(String),
    /// The code span's text, trimmed and not empty.
    Symbol(String),
    /// A heading that is one code span with nothing in it.
    EmptySymbol,
}

#[derive(Debug, Clone)]
struct RawHeading {
    line: usize,
    level: u8,
    kind: HeadingKind,
}

impl RawHeading {
    fn is_symbol(&self) -> bool {
        !matches!(self.kind, HeadingKind::Plain(_))
    }
}

/// The block structure of a file: its spans and headings, in line order.
struct Scan {
    spans: Vec<Span>,
    headings: Vec<RawHeading>,
    /// Lines that open a fence or comment that is never closed.
    unclosed: Vec<(usize, SpanKind)>,
}

impl Scan {
    fn new(text: &str, lines: &[Line], from: usize) -> Scan {
        let line = |index: usize| &text[lines[index].start..lines[index].end];
        let mut scan = Scan { spans: Vec::new(), headings: Vec::new(), unclosed: Vec::new() };
        let mut index = from;
        while index < lines.len() {
            let current = line(index);
            if let Some((fence, info)) = Fence::open(current) {
                match (index + 1..lines.len()).find(|&next| fence.closes(line(next))) {
                    Some(last) => {
                        scan.spans.push(Span { kind: SpanKind::Fence, first: index, last, info: info.to_owned() });
                        index = last + 1;
                    }
                    None => {
                        scan.unclosed.push((index, SpanKind::Fence));
                        index += 1;
                    }
                }
                continue;
            }
            if let Some(rest) = current.trim_start().strip_prefix("<!--") {
                let close = if rest.contains("-->") {
                    Some(index)
                } else {
                    (index + 1..lines.len()).find(|&next| line(next).contains("-->"))
                };
                match close {
                    Some(last) => {
                        scan.spans.push(Span { kind: SpanKind::Comment, first: index, last, info: String::new() });
                        index = last + 1;
                    }
                    None => {
                        scan.unclosed.push((index, SpanKind::Comment));
                        index += 1;
                    }
                }
                continue;
            }
            if let Some((level, content)) = atx_heading(current) {
                let kind = match code_span(content) {
                    Some("") => HeadingKind::EmptySymbol,
                    Some(symbol) => HeadingKind::Symbol(symbol.to_owned()),
                    None => HeadingKind::Plain(content.to_owned()),
                };
                scan.headings.push(RawHeading { line: index, level, kind });
            }
            index += 1;
        }
        scan
    }

    /// The span of `kind` whose first line is `line`.
    fn starting_at(&self, line: usize, kind: SpanKind) -> Option<&Span> {
        self.spans.iter().find(|span| span.first == line && span.kind == kind)
    }
}

/// An opening code fence: three or more backticks or tildes, as `gloss_doc` reads them.
#[derive(Debug, Clone, Copy)]
struct Fence {
    marker: u8,
    len: usize,
}

impl Fence {
    /// The fence `line` opens, with its info string.
    fn open(line: &str) -> Option<(Fence, &str)> {
        let text = line.trim_start();
        let marker = *text.as_bytes().first()?;
        if marker != b'`' && marker != b'~' {
            return None;
        }
        let len = text.bytes().take_while(|&byte| byte == marker).count();
        let info = &text[len..];
        if len < 3 || (marker == b'`' && info.contains('`')) {
            return None;
        }
        Some((Fence { marker, len }, info.trim()))
    }

    /// Whether `line` closes this fence: at least as many of the same marker, then only whitespace.
    fn closes(&self, line: &str) -> bool {
        let text = line.trim_start();
        let len = text.bytes().take_while(|&byte| byte == self.marker).count();
        len >= self.len && text[len..].trim().is_empty()
    }
}

/// The level and text of an ATX heading, without its closing `#`s.
fn atx_heading(line: &str) -> Option<(u8, &str)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let level = rest.bytes().take_while(|&byte| byte == b'#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let after = &rest[level..];
    if !(after.is_empty() || after.starts_with([' ', '\t'])) {
        return None;
    }
    let content = after.trim_matches([' ', '\t']);
    let open = content.trim_end_matches('#');
    let content = if open.is_empty() {
        ""
    } else if open.ends_with([' ', '\t']) {
        open.trim_end_matches([' ', '\t'])
    } else {
        content
    };
    Some((level as u8, content))
}

/// The trimmed text of a heading that is exactly one code span; `Some("")` for an empty span.
fn code_span(text: &str) -> Option<&str> {
    let open = text.bytes().take_while(|&byte| byte == b'`').count();
    if open == 0 {
        return None;
    }
    if open == text.len() {
        return (open >= 2).then_some("");
    }
    let close = text.bytes().rev().take_while(|&byte| byte == b'`').count();
    if close != open {
        return None;
    }
    let inner = &text[open..text.len() - close];
    // A run of exactly `open` backticks inside would close the span early.
    let mut run = 0;
    for byte in inner.bytes().chain(std::iter::once(b' ')) {
        if byte == b'`' {
            run += 1;
        } else {
            if run == open {
                return None;
            }
            run = 0;
        }
    }
    Some(inner.trim())
}

/// Whether `next` ends an entry whose heading has `level`: for a page title (level 1) any
/// heading; otherwise a symbol heading, or a plain heading at the same or a lower level.
fn ends_entry(level: u8, next: &RawHeading) -> bool {
    level == 1 || next.is_symbol() || next.level <= level
}

/// The group of an entry at `level`: the nearest lower-level heading, if plain and not empty.
fn group_of(before: &[RawHeading], level: u8) -> Option<String> {
    match &before.iter().rev().find(|heading| heading.level < level)?.kind {
        HeadingKind::Plain(text) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

/// The entry of `heading`, whose text runs up to line `end` (exclusive).
fn read_entry(
    text: &str,
    lines: &[Line],
    scan: &Scan,
    heading: &RawHeading,
    symbol: &str,
    end: usize,
    problems: &mut Vec<FileProblem>,
) -> Entry {
    let blank = |index: usize| text[lines[index].start..lines[index].end].trim().is_empty();
    let content_from = |from: usize| (from..end).find(|&index| !blank(index)).unwrap_or(end);

    // The heading, signature block and review marker; `after` is the line after the last one.
    let mut after = heading.line + 1;
    let mut signature = None;
    let mut review = None;

    let at = content_from(after);
    if let Some(span) = scan.starting_at(at, SpanKind::Fence).filter(|span| is_signature_info(&span.info)) {
        let code = match span.last - span.first {
            0 | 1 => lines[span.last].start..lines[span.last].start,
            _ => lines[span.first + 1].start..lines[span.last - 1].end,
        };
        signature = Some(SignatureBlock {
            text: text[code].to_owned(),
            line: number(span.first),
            range: lines[span.first].start..lines[span.last].next,
        });
        after = span.last + 1;
    }

    let at = content_from(after);
    if let Some(span) = scan.starting_at(at, SpanKind::Comment) {
        let comment = &text[lines[span.first].start..lines[span.last].end];
        match review_marker(comment) {
            Some(Ok(was)) => {
                review = Some(ReviewMarker {
                    was,
                    line: number(span.first),
                    range: lines[span.first].start..lines[span.last].next,
                });
                after = span.last + 1;
            }
            Some(Err(())) => problems.push(problem(
                number(span.first),
                "this `gloss:` comment is not a review marker, which reads \
                 `<!-- gloss: signature changed, was: <old signature> -->`; it is read as text",
            )),
            None => {}
        }
    }

    // The body: every line after those, with blank lines trimmed from both ends.
    let first = content_from(after);
    let last = (after..end).rev().find(|&index| !blank(index));
    let (body_range, body_line, end_line) = match last {
        Some(last) => (lines[first].start..lines[last].end, number(first), number(last)),
        None => {
            let at = lines.get(after).map_or(text.len(), |line| line.start);
            (at..at, number(after), number(after - 1))
        }
    };
    let body = text[body_range.clone()].to_owned();

    // A signature block anywhere else in the entry is text.
    if last.is_some() {
        let in_body = |span: &&Span| span.kind == SpanKind::Fence && span.first >= first && span.first < end;
        for span in scan.spans.iter().filter(in_body).filter(|span| is_signature_info(&span.info)) {
            let message = if signature.is_some() {
                format!("`{symbol}` has a second signature block; only the one right under the heading is read")
            } else {
                format!(
                    "this signature block is not right under the heading of `{symbol}`, so it is read as text"
                )
            };
            problems.push(problem(number(span.first), message));
        }
    }

    let mut block = gloss_doc::parse_entry(&body, body_line as usize);
    name_kind_tags(&mut block, &body, body_line as usize, symbol);

    Entry {
        symbol: symbol.to_owned(),
        level: heading.level,
        line: number(heading.line),
        end_line,
        range: lines[heading.line].start..lines[end_line as usize - 1].next,
        group: None,
        signature,
        review,
        body,
        body_line,
        body_range,
        block,
    }
}

/// Whether a fence's info string is [`SIGNATURE_INFO`], however it is spaced.
fn is_signature_info(info: &str) -> bool {
    info.split_whitespace().eq(SIGNATURE_INFO.split_whitespace())
}

/// Reads an HTML comment: `Some(Ok(was))` for a review marker, `Some(Err(()))` for another
/// `<!-- gloss: ... -->` comment, `None` for any other comment.
fn review_marker(comment: &str) -> Option<Result<String, ()>> {
    let inner = comment.trim_start().strip_prefix("<!--")?;
    let inner = inner.find("-->").map_or(inner, |at| &inner[..at]);
    let rest = inner.trim_start().strip_prefix("gloss:")?.trim_start();
    let Some(rest) = rest.strip_prefix("signature changed") else {
        return Some(Err(()));
    };
    let rest = rest.trim_start();
    let rest = rest.strip_prefix(',').unwrap_or(rest).trim_start();
    let rest = rest.strip_prefix("was:").or_else(|| rest.strip_prefix("was")).unwrap_or(rest);
    let was: Vec<&str> = rest.trim().lines().map(str::trim_end).collect();
    Some(Ok(was.join("\n")))
}

/// Names a nameless kind tag (`@function`) after the heading, dropping its missing-name problem.
fn name_kind_tags(block: &mut DocBlock, body: &str, body_line: usize, symbol: &str) {
    let name = last_segment(symbol);
    let lines: Vec<&str> = body.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).collect();
    let mut named = Vec::new();
    block.problems.retain(|problem| {
        if problem.kind != ProblemKind::MissingArgument {
            return true;
        }
        let Some(line) = problem.line.checked_sub(body_line).and_then(|index| lines.get(index)) else {
            return true;
        };
        let kind = match line.trim() {
            "@function" => TagKind::Function(name.to_owned()),
            "@method" => TagKind::Method(name.to_owned()),
            "@prop" => TagKind::Prop { name: name.to_owned(), ty: None },
            "@type" => TagKind::Type { name: name.to_owned(), ty: None },
            "@interface" => TagKind::Interface(name.to_owned()),
            "@class" => TagKind::Class(name.to_owned()),
            _ => return true,
        };
        named.push(Tag { line: problem.line, kind });
        false
    });
    if !named.is_empty() {
        block.tags.extend(named);
        block.tags.sort_by_key(|tag| tag.line);
    }
}

/// The last segment of a symbol: `Options` for `type Server.Options`.
fn last_segment(symbol: &str) -> &str {
    let symbol = symbol.strip_prefix("type ").unwrap_or(symbol).trim();
    symbol.rfind(['.', ':']).map_or(symbol, |at| &symbol[at + 1..])
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use gloss_doc::{ProblemKind, TagKind};

    use super::parse;
    use crate::{DocFile, Entry, Layout};

    /// A byte range as a `(start, end)` pair.
    fn pair(range: &Range<usize>) -> (usize, usize) {
        (range.start, range.end)
    }

    fn entry<'f>(file: &'f DocFile, symbol: &str) -> &'f Entry {
        file.entries
            .iter()
            .find(|entry| entry.symbol == symbol)
            .unwrap_or_else(|| panic!("no entry {symbol} in {:#?}", file.entries))
    }

    fn symbols(file: &DocFile) -> Vec<(&str, u8, Option<&str>)> {
        file.entries.iter().map(|e| (e.symbol.as_str(), e.level, e.group.as_deref())).collect()
    }

    fn headings(file: &DocFile) -> Vec<(u8, &str, u32)> {
        file.headings.iter().map(|h| (h.level, h.text.as_str(), h.line)).collect()
    }

    fn problems(file: &DocFile) -> Vec<(u32, &str)> {
        file.problems.iter().map(|p| (p.line, p.message.as_str())).collect()
    }

    /// An example file with every part of the format.
    const SERVER: &str = "\
# `Server`

The server half of Signet.

@server

## Lifecycle

### `Server.WaitReady`
```luau signature
function Server.WaitReady(player: Player, timeout: number?): boolean
```
Yields until the player completes the handshake. Returns false if the timeout in seconds
expires.

@yields
@param timeout -- Seconds to wait. Omit to wait forever.

#### Example

```luau
local ready = Server.WaitReady(player, 10)
```

### `Server.Flush`
```luau signature
function Server.Flush(player: Player, options: FlushOptions?): boolean
```
<!-- gloss: signature changed, was: function Server.Flush(player: Player): boolean -->
Writes the player's pending changes now.

## Unsorted

### `Server.Kick`
```luau signature
function Server.Kick(player: Player, reason: string?): ()
```
";

    #[test]
    fn the_spec_example() {
        let file = parse("docs/api/Server.md", SERVER);
        assert_eq!(file.path, "docs/api/Server.md");
        assert_eq!(file.newline, "\n");
        assert!(file.problems.is_empty(), "{:#?}", file.problems);
        assert_eq!(
            symbols(&file),
            [
                ("Server", 1, None),
                ("Server.WaitReady", 3, Some("Lifecycle")),
                ("Server.Flush", 3, Some("Lifecycle")),
                ("Server.Kick", 3, Some("Unsorted")),
            ]
        );
        assert_eq!(headings(&file), [(2, "Lifecycle", 7), (4, "Example", 19), (2, "Unsorted", 32)]);

        // The page title's body is the introduction, up to the next heading of any kind.
        let server = entry(&file, "Server");
        assert_eq!((server.line, server.end_line, server.body_line), (1, 5, 3));
        assert_eq!(server.body, "The server half of Signet.\n\n@server");
        assert_eq!(server.block.description, "The server half of Signet.");
        assert_eq!(server.block.tags.len(), 1);
        assert_eq!(server.block.tags[0].kind, TagKind::Server);
        assert!(server.signature.is_none() && server.review.is_none());
        assert!(!server.is_stub());
        assert_eq!(&SERVER[server.range.clone()], "# `Server`\n\nThe server half of Signet.\n\n@server\n");

        // A deeper plain heading belongs to the entry; the next symbol heading ends it.
        let wait = entry(&file, "Server.WaitReady");
        assert_eq!((wait.line, wait.end_line, wait.body_line), (9, 23, 13));
        let signature = wait.signature.as_ref().expect("signature");
        assert_eq!(signature.text, "function Server.WaitReady(player: Player, timeout: number?): boolean");
        assert_eq!(signature.line, 10);
        assert_eq!(
            &SERVER[signature.range.clone()],
            "```luau signature\nfunction Server.WaitReady(player: Player, timeout: number?): boolean\n```\n"
        );
        assert!(wait.body.starts_with("Yields until the player"));
        assert!(wait.body.ends_with("local ready = Server.WaitReady(player, 10)\n```"));
        assert_eq!(&SERVER[wait.body_range.clone()], wait.body);
        assert_eq!(
            wait.block.tags.iter().map(|tag| (tag.line, tag.kind.name())).collect::<Vec<_>>(),
            [(16, "yields"), (17, "param")]
        );
        assert!(wait.block.description.contains("#### Example"));
        assert_eq!(wait.block.description_lines.first(), Some(&13));

        let flush = entry(&file, "Server.Flush");
        let review = flush.review.as_ref().expect("review marker");
        assert_eq!(review.was, "function Server.Flush(player: Player): boolean");
        assert_eq!(review.line, 29);
        assert!(SERVER[review.range.clone()].starts_with("<!-- gloss:"));
        assert!(SERVER[review.range.clone()].ends_with("-->\n"));
        assert_eq!(flush.body, "Writes the player's pending changes now.");
        assert_eq!((flush.body_line, flush.end_line), (30, 30));

        // An entry with only a signature is a stub, and its empty body sits after the block.
        let kick = entry(&file, "Server.Kick");
        assert!(kick.is_stub());
        assert_eq!(kick.body, "");
        assert_eq!((kick.line, kick.end_line, kick.body_line), (34, 37, 38));
        assert_eq!(pair(&kick.body_range), (SERVER.len(), SERVER.len()));
        assert_eq!(kick.range.end, SERVER.len());
    }

    #[test]
    fn atx_headings_and_their_closing_hashes() {
        let text = "\
# `Lib` #

## Group one ##
### `Lib.a` ###
#### `Lib.b`#
##### `Lib.c` #####
###### `Lib.d`
####### `Lib.e`
#5 not a heading
    # indented four spaces: code
   ## `Lib.f`
##
## ###
#\tTabbed\t#
";
        let file = parse("docs/api/Lib.md", text);
        // `Lib.b`# is not one code span: the `#` is not preceded by a space.
        assert_eq!(
            headings(&file),
            [(2, "Group one", 3), (4, "`Lib.b`#", 5), (2, "", 12), (2, "", 13), (1, "Tabbed", 14)]
        );
        assert_eq!(
            symbols(&file),
            [
                ("Lib", 1, None),
                ("Lib.a", 3, Some("Group one")),
                ("Lib.c", 5, Some("`Lib.b`#")),
                // The nearest lower heading is the symbol heading `Lib.c`: no group.
                ("Lib.d", 6, None),
                // Three spaces of indentation still make a heading.
                ("Lib.f", 2, None),
            ]
        );
        // `####### `Lib.e``, `#5` and the indented line are text in `Lib.d`'s body.
        let d = entry(&file, "Lib.d");
        assert_eq!(d.body, "####### `Lib.e`\n#5 not a heading\n    # indented four spaces: code");
    }

    #[test]
    fn fences_of_every_kind_hide_headings() {
        let text = "\
# `Lib`

### `Lib.a`
~~~~lua
# not a heading
~~~
still code
~~~~
After the tildes.

````md
```luau signature
### `Lib.fake`
```
````

### `Lib.b`
~~~luau signature
function Lib.b(): ()
~~~
";
        let file = parse("docs/api/Lib.md", text);
        assert!(file.problems.is_empty(), "{:#?}", file.problems);
        assert_eq!(symbols(&file), [("Lib", 1, None), ("Lib.a", 3, None), ("Lib.b", 3, None)]);
        let a = entry(&file, "Lib.a");
        assert!(a.signature.is_none());
        assert_eq!((a.body_line, a.end_line), (4, 15));
        assert!(a.body.starts_with("~~~~lua\n# not a heading"));
        assert!(a.block.tags.is_empty());
        let b = entry(&file, "Lib.b");
        assert_eq!(b.signature.as_ref().map(|s| s.text.as_str()), Some("function Lib.b(): ()"));
        assert_eq!(b.level, 3);
    }

    #[test]
    fn crlf_files_keep_their_bytes() {
        let text = "# `Lib`\r\n\r\nIntro.\r\n\r\n## Group\r\n\r\n### `Lib.f`\r\n```luau signature\r\nfunction Lib.f(\r\n\ta: number\r\n): ()\r\n```\r\n<!-- gloss: signature changed,\r\nwas: function Lib.f(): () -->\r\nDoes things.\r\n\r\n@yields\r\n\r\n";
        let file = parse("docs/api/Lib.md", text);
        assert_eq!(file.newline, "\r\n");
        assert!(file.problems.is_empty(), "{:#?}", file.problems);
        assert_eq!(headings(&file), [(2, "Group", 5)]);
        assert_eq!(pair(&file.headings[0].range), (21, 31));
        assert_eq!(&text[file.headings[0].range.clone()], "## Group\r\n");

        let intro = entry(&file, "Lib");
        assert_eq!(intro.body, "Intro.");
        assert_eq!(&text[intro.range.clone()], "# `Lib`\r\n\r\nIntro.\r\n");

        let f = entry(&file, "Lib.f");
        assert_eq!(f.group.as_deref(), Some("Group"));
        let signature = f.signature.as_ref().expect("signature");
        assert_eq!(signature.text, "function Lib.f(\r\n\ta: number\r\n): ()");
        assert_eq!(&text[signature.range.clone()], "```luau signature\r\nfunction Lib.f(\r\n\ta: number\r\n): ()\r\n```\r\n");
        let review = f.review.as_ref().expect("review");
        assert_eq!(review.was, "function Lib.f(): ()");
        assert_eq!(review.line, 13);
        assert_eq!(&text[review.range.clone()], "<!-- gloss: signature changed,\r\nwas: function Lib.f(): () -->\r\n");
        assert_eq!(f.body, "Does things.\r\n\r\n@yields");
        assert_eq!((f.body_line, f.end_line), (15, 17));
        assert_eq!(f.block.description, "Does things.");
        assert_eq!(f.block.tags.iter().map(|t| (t.line, t.kind.name())).collect::<Vec<_>>(), [(17, "yields")]);
        assert!(text[f.range.clone()].ends_with("@yields\r\n"));
        assert_eq!(f.range.end, text.len() - 2);
    }

    #[test]
    fn yaml_front_matter_is_skipped() {
        let text = "---\ntitle: Server\n# not a heading\n---\n# `Server`\n\nIntro.\n";
        let file = parse("docs/api/Server.md", text);
        assert!(file.headings.is_empty());
        assert_eq!(symbols(&file), [("Server", 1, None)]);
        assert_eq!(entry(&file, "Server").line, 5);

        let dots = parse("a.md", "---\ntitle: x\n...\n## `A.b`\n");
        assert_eq!(symbols(&dots), [("A.b", 2, None)]);

        // Never closed: a thematic break, and the heading after it counts.
        let open = parse("a.md", "---\n# `A`\ntext\n");
        assert_eq!(symbols(&open), [("A", 1, None)]);
        assert_eq!(entry(&open, "A").body, "text");

        // Only at the very top.
        let late = parse("a.md", "\n---\n# `A`\n---\n");
        assert_eq!(symbols(&late), [("A", 1, None)]);
    }

    #[test]
    fn review_markers_may_span_lines() {
        let text = "\
### `Lib.f`
```luau signature
function Lib.f(a: number): ()
```

<!--
  gloss: signature changed, was:
  function Lib.f(
      a: string
  ): ()
-->

Prose.
";
        let file = parse("a.md", text);
        let f = entry(&file, "Lib.f");
        let review = f.review.as_ref().expect("review");
        assert_eq!(review.was, "function Lib.f(\n      a: string\n  ): ()");
        assert_eq!((review.line, f.body_line, f.end_line), (6, 13, 13));
        assert_eq!(&text[review.range.clone()], &text[text.find("<!--").unwrap()..text.find("-->\n").unwrap() + 4]);
        assert_eq!(f.body, "Prose.");

        // A marker without a signature block, and a plain comment, which is body text.
        let file = parse("a.md", "### `A.b`\n<!-- gloss: signature changed -->\n<!-- a note -->\nText.\n");
        let b = entry(&file, "A.b");
        assert_eq!(b.review.as_ref().map(|r| r.was.as_str()), Some(""));
        assert_eq!(b.body, "<!-- a note -->\nText.");

        // Another `gloss:` comment is reported and read as text.
        let file = parse("a.md", "### `A.b`\n<!-- gloss: frobnicate -->\nText.\n");
        let b = entry(&file, "A.b");
        assert!(b.review.is_none());
        assert_eq!(b.body, "<!-- gloss: frobnicate -->\nText.");
        assert_eq!(file.problems.len(), 1);
        assert_eq!(file.problems[0].line, 2);

        // A heading inside a comment is not a heading.
        let file = parse("a.md", "### `A.b`\n<!--\n### `A.c`\n-->\nText.\n");
        assert_eq!(symbols(&file), [("A.b", 3, None)]);
    }

    #[test]
    fn where_entries_end_and_their_groups() {
        let text = "\
# Overview

Prose that belongs to no entry.

## `Lib`

Intro of a level-2 container entry.

### Methods

#### `Lib:a`
A.

##### Details

More about a.

#### `Lib:b`
B.

### Functions

###### `Lib.c`
C.

## Notes

Page content.

# `Other`
Other's intro.
## `Other.x`
X.
### Sub
Sub text.
## Plain
";
        let file = parse("a.md", text);
        assert_eq!(
            symbols(&file),
            [
                ("Lib", 2, Some("Overview")),
                ("Lib:a", 4, Some("Methods")),
                ("Lib:b", 4, Some("Methods")),
                ("Lib.c", 6, Some("Functions")),
                ("Other", 1, None),
                ("Other.x", 2, None),
            ]
        );
        // A `###` plain heading is deeper than the level-2 entry `Lib`, so it belongs to it.
        let lib = entry(&file, "Lib");
        assert_eq!(lib.body, "Intro of a level-2 container entry.\n\n### Methods");
        // `##### Details` is deeper than `Lib:a`, so it is part of its body.
        assert_eq!(entry(&file, "Lib:a").body, "A.\n\n##### Details\n\nMore about a.");
        // `### Functions` is a lower level than `Lib:b` (4).
        assert_eq!(entry(&file, "Lib:b").body, "B.");
        // `## Notes` ends `Lib.c`; its prose is page content.
        assert_eq!(entry(&file, "Lib.c").body, "C.");
        // A page title ends at the next heading of any kind.
        assert_eq!(entry(&file, "Other").body, "Other's intro.");
        assert_eq!(entry(&file, "Other.x").body, "X.\n### Sub\nSub text.");
        assert!(file.problems.is_empty(), "{:#?}", file.problems);
    }

    #[test]
    fn a_second_signature_block_is_a_problem() {
        let text = "\
### `Lib.f`
```luau signature
function Lib.f(): ()
```
Text.

```luau signature
function Lib.f(a: number): ()
```

### `Lib.g`
Text first.
```luau  signature
function Lib.g(): ()
```
";
        let file = parse("a.md", text);
        let f = entry(&file, "Lib.f");
        assert_eq!(f.signature.as_ref().map(|s| s.text.as_str()), Some("function Lib.f(): ()"));
        assert!(f.body.contains("function Lib.f(a: number)"));
        let g = entry(&file, "Lib.g");
        assert!(g.signature.is_none());
        assert_eq!(
            problems(&file),
            [
                (7, "`Lib.f` has a second signature block; only the one right under the heading is read"),
                (13, "this signature block is not right under the heading of `Lib.g`, so it is read as text"),
            ]
        );
    }

    #[test]
    fn empty_code_spans_and_odd_spans() {
        let text = "\
# `Lib`
## ` `
Lost text.
## ``
## `` a`b ``
## `a` `b`
### `Lib.x`
";
        let file = parse("a.md", text);
        assert_eq!(
            problems(&file),
            [
                (2, "this heading's code span is empty, so it names no symbol and the text under it belongs to nothing"),
                (4, "this heading's code span is empty, so it names no symbol and the text under it belongs to nothing"),
            ]
        );
        assert_eq!(symbols(&file), [("Lib", 1, None), ("a`b", 2, None), ("Lib.x", 3, Some("`a` `b`"))]);
        // The empty heading ended the title's body, and its text went nowhere.
        assert_eq!(entry(&file, "Lib").body, "");
        assert_eq!(headings(&file), [(2, "`a` `b`", 6)]);
    }

    #[test]
    fn signature_blocks_and_stubs() {
        // Blank lines between the heading and the block are allowed.
        let file = parse("a.md", "### `A.b`\n\n```luau signature\n```\n\n\n");
        let b = entry(&file, "A.b");
        let signature = b.signature.as_ref().expect("signature");
        assert_eq!((signature.text.as_str(), signature.line), ("", 3));
        assert!(b.is_stub());
        assert_eq!((b.end_line, b.body_line), (4, 5));
        assert_eq!(pair(&b.body_range), (33, 33));
        assert_eq!(&"### `A.b`\n\n```luau signature\n```\n\n\n"[b.range.clone()], "### `A.b`\n\n```luau signature\n```\n");

        // A heading alone at the end of a file with no final line break.
        let file = parse("a.md", "# `A`\n## `A.b`");
        let b = entry(&file, "A.b");
        assert_eq!((b.line, b.end_line, b.body_line), (2, 2, 3));
        assert_eq!(pair(&b.range), (6, 14));
        assert_eq!(pair(&b.body_range), (14, 14));
        let a = entry(&file, "A");
        assert_eq!(pair(&a.range), (0, 6));
        assert!(a.is_stub());

        // Tags alone are not a stub; a `luau` block that is not a signature is body text.
        let file = parse("a.md", "### `A.b`\n```luau\nlocal x = 1\n```\n@yields\n");
        let b = entry(&file, "A.b");
        assert!(b.signature.is_none());
        assert!(!b.is_stub());
        assert_eq!(b.body_line, 2);
    }

    #[test]
    fn unclosed_fences_and_comments() {
        // Outside an entry's body the file reports it; inside, the body's parse does.
        let text = "# Title\n~~~lua\n# `Lib`\nIntro.\n### `Lib.f`\n```\nnot closed either...\n";
        let file = parse("a.md", text);
        assert_eq!(symbols(&file), [("Lib", 1, None), ("Lib.f", 3, None)]);
        assert_eq!(file.problems.len(), 1, "{:#?}", file.problems);
        assert_eq!(file.problems[0].line, 2);
        let f = entry(&file, "Lib.f");
        assert!(f.block.problems.iter().any(|p| p.kind == ProblemKind::UnclosedFence && p.line == 6));

        let file = parse("a.md", "# `Lib`\n<!-- open\n## `Lib.f`\nText.\n");
        assert_eq!(symbols(&file), [("Lib", 1, None), ("Lib.f", 2, None)]);
        assert_eq!(problems(&file).iter().map(|p| p.0).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn kind_tags_take_the_heading_name() {
        let text = "### `Server.Ping`\nPings.\n\n@function\n@param n number\n\n### `type Server.Options`\n@interface\n.timeout number\n";
        let file = parse("a.md", text);
        let ping = entry(&file, "Server.Ping");
        assert!(ping.block.problems.is_empty(), "{:#?}", ping.block.problems);
        assert_eq!(ping.block.tags[0].kind, TagKind::Function("Ping".into()));
        assert_eq!(ping.block.tags[0].line, 4);
        assert_eq!(ping.block.tags[1].kind.name(), "param");
        assert_eq!(ping.block.declared_name(), Some("Ping"));

        let options = entry(&file, "type Server.Options");
        assert_eq!(options.block.tags[0].kind, TagKind::Interface("Options".into()));
        assert!(options.block.problems.is_empty());

        // A name that is given is kept as written; other missing arguments stay problems.
        let file = parse("a.md", "### `A.b`\n@method c\n@param\n");
        let b = entry(&file, "A.b");
        assert_eq!(b.block.tags[0].kind, TagKind::Method("c".into()));
        assert_eq!(b.block.problems.len(), 1);
        assert_eq!(b.block.problems[0].kind, ProblemKind::MissingArgument);
    }

    #[test]
    fn a_byte_order_mark_is_not_part_of_the_first_line() {
        let text = "\u{feff}# `Lib`\nIntro.\n";
        let file = parse("a.md", text);
        let lib = entry(&file, "Lib");
        assert_eq!(lib.range.start, 3);
        assert_eq!(lib.body, "Intro.");
    }

    #[test]
    fn empty_and_headingless_files() {
        let file = parse("a.md", "");
        assert!(file.entries.is_empty() && file.headings.is_empty() && file.problems.is_empty());
        let file = parse("a.md", "Just prose.\n\n- a list\n");
        assert!(file.entries.is_empty() && file.headings.is_empty());
    }

    /// A directory under the system temp folder, removed when dropped.
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(name: &str) -> TempDir {
            let dir = std::env::temp_dir().join(format!("gloss-sidecar-read-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("temp dir");
            TempDir(dir)
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
            std::fs::write(path, text).expect("write");
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn load_package_reads_every_markdown_file_in_path_order() {
        let dir = TempDir::new("load");
        dir.write("docs/api/Server.md", "# `Server`\n");
        dir.write("docs/api/Client.md", "# `Client`\n");
        dir.write("docs/api/Server/Extra.md", "## `Server.Extra`\n");
        dir.write("docs/api/notes.txt", "# `Ignored`\n");
        dir.write("docs/api/.hidden/Secret.md", "# `Secret`\n");
        dir.write("docs/api/upper.MD", "# `Upper`\n");
        dir.write("docs/api/bad.md", "");
        std::fs::write(dir.0.join("docs/api/bad.md"), b"# `Bad`\n\xff\n").expect("write");

        let files = super::load_package(&dir.0, &Layout::default(), "signet").expect("load");
        let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "docs/api/Client.md",
                "docs/api/Server.md",
                "docs/api/Server/Extra.md",
                "docs/api/bad.md",
                "docs/api/upper.MD"
            ]
        );
        assert_eq!(files[2].entries[0].symbol, "Server.Extra");
        assert_eq!(files[3].entries[0].symbol, "Bad");
        assert_eq!(files[3].problems.len(), 1);
        assert_eq!(files[3].problems[0].line, 0);

        // One folder per package when the project has several.
        let layout = Layout { api: "docs/api".into(), per_package: true };
        dir.write("docs/api/signet-guards/Guards.md", "# `Guards`\n");
        let files = super::load_package(&dir.0, &layout, "signet-guards").expect("load");
        assert_eq!(files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["docs/api/signet-guards/Guards.md"]);

        // A missing folder is no files.
        assert!(super::load_package(&dir.0, &layout, "nothing").expect("load").is_empty());
        let other = Layout { api: "elsewhere".into(), per_package: false };
        assert!(super::load_package(&dir.0, &other, "signet").expect("load").is_empty());
    }

    #[test]
    fn an_overlay_replaces_adds_and_removes_files() {
        let dir = TempDir::new("overlay");
        dir.write("docs/api/Server.md", "# `Server`\n");
        dir.write("docs/api/Client.md", "# `Client`\n");
        let mut overlay = std::collections::BTreeMap::new();
        overlay.insert(dir.0.join("docs/api/Server.md"), Some("# `Server`\n\nNew intro.\n".to_owned()));
        overlay.insert(dir.0.join("docs/api/Client.md"), None);
        overlay.insert(dir.0.join("docs/api/sub/Signal.md"), Some("# `Signal`\n".to_owned()));
        // Outside the folder, not Markdown, or hidden: not docs-folder files.
        overlay.insert(dir.0.join("src/init.luau"), Some("return {}\n".to_owned()));
        overlay.insert(dir.0.join("docs/api/notes.txt"), Some("# `Notes`\n".to_owned()));
        overlay.insert(dir.0.join("docs/api/.drafts/Draft.md"), Some("# `Draft`\n".to_owned()));
        overlay.insert(dir.0.join("docs/guide/Intro.md"), Some("# `Intro`\n".to_owned()));

        let files = super::load_package_with(&dir.0, &Layout::default(), "lib", &overlay).expect("load");
        let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["docs/api/Server.md", "docs/api/sub/Signal.md"]);
        assert_eq!(files[0].entries[0].body, "New intro.");
        // The disk is untouched.
        assert!(dir.0.join("docs/api/Client.md").is_file());
        assert!(!dir.0.join("docs/api/sub").exists());
    }
}
