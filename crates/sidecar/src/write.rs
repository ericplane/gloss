//! Writing docs-folder files as [`crate::parse`] reads them: new text or [`TextEdit`]s against
//! the file as read, never touching the disk, in the file's [`DocFile::newline`]. The title,
//! `## <group>` headings and entries are separated by one blank line.

use crate::{DocFile, Entry, Heading, SIGNATURE_INFO, TextEdit};

/// What a new entry holds.
#[derive(Debug, Clone, Default)]
pub struct NewEntry<'a> {
    /// The symbol, written into the heading's code span: `Server.WaitReady`.
    pub symbol: &'a str,
    /// Heading level: 1 for a container, 3 for a member under a `##` group.
    pub level: u8,
    /// The ```` ```luau signature ```` block's text, when the code has one.
    pub signature: Option<&'a str>,
    /// Prose and tag lines, `\n`-separated. Empty for a stub.
    pub body: &'a str,
}

/// An entry's text: heading, signature block, body, ending with one line break. The body is
/// trimmed of blank lines and every line ends with `newline`.
pub fn render_entry(entry: &NewEntry, newline: &str) -> String {
    let mut out = heading_line(entry.level, entry.symbol, newline);
    if let Some(signature) = entry.signature {
        out.push_str(&signature_block(signature, newline));
    }
    let body = body_lines(entry.body);
    if !body.is_empty() {
        if entry.signature.is_none() {
            out.push_str(newline);
        }
        for line in body {
            out.push_str(line);
            out.push_str(newline);
        }
    }
    out
}

/// A new file whose first entry is the container's (level 1).
pub fn render_file(container: &NewEntry, newline: &str) -> String {
    render_entry(&NewEntry { level: 1, ..container.clone() }, newline)
}

/// The text of a group heading: `## <group>` and a line break.
pub fn render_group(group: &str, newline: &str) -> String {
    format!("## {}{newline}", group.trim())
}

/// The edit that adds `rendered` (from [`render_entry`]) to `file`, whose text is `text`: after
/// the last entry of `group` (a new group goes at the end), else after the last ungrouped entry.
pub fn insert_entry(file: &DocFile, text: &str, group: Option<&str>, rendered: &str) -> TextEdit {
    let newline = file.newline;
    let sections = section_headings(file);
    match group {
        Some(group) => {
            let group = group.trim();
            let last = file.entries.iter().rfind(|entry| entry.group.as_deref() == Some(group));
            if let Some(last) = last {
                return place(text, last.range.end, rendered, newline);
            }
            if let Some(heading) = sections.iter().find(|heading| heading.text == group) {
                return place(text, section_end(file, text, heading), rendered, newline);
            }
            let block = format!("{}{newline}{rendered}", render_group(group, newline));
            place(text, text.len(), &block, newline)
        }
        None => {
            let limit = sections.first().map_or(text.len(), |heading| heading.range.start);
            let last = file
                .entries
                .iter()
                .rfind(|entry| entry.group.is_none() && entry.range.start < limit);
            place(text, last.map_or(limit, |entry| entry.range.end), rendered, newline)
        }
    }
}

/// The edit that adds `block` at `at` (a line start or the end), with a blank line on each side.
pub fn insert_block(text: &str, at: usize, block: &str, newline: &str) -> TextEdit {
    place(text, at, block, newline)
}

/// The edit that removes `entry` and the blank lines before it (after it, for the first entry).
/// For several entries of one file use [`remove_entries`], since their edits may overlap.
pub fn remove_entry(text: &str, entry: &Entry) -> TextEdit {
    let (start, end) = removal(text, entry.range.start, entry.range.end);
    TextEdit::delete(start..end)
}

/// The edits that remove `entries` (of one file, in any order) from `text`, never overlapping.
pub fn remove_entries(text: &str, entries: &[&Entry]) -> Vec<TextEdit> {
    let mut ranges: Vec<(usize, usize)> = entries.iter().map(|entry| (entry.range.start, entry.range.end)).collect();
    ranges.sort_unstable();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (start, end) in ranges {
        match runs.last_mut() {
            Some(run) if start <= blank_lines_after(text, run.1) => run.1 = run.1.max(end),
            _ => runs.push((start, end)),
        }
    }
    runs.into_iter()
        .map(|(start, end)| {
            let (start, end) = removal(text, start, end);
            TextEdit::delete(start..end)
        })
        .collect()
}

/// `start..end` (whole lines) with the blank lines [`remove_entry`] takes along.
fn removal(text: &str, start: usize, end: usize) -> (usize, usize) {
    let before = blank_lines_before(text, start);
    if before > gloss_edit::bom_len(text) { (before, end) } else { (before, blank_lines_after(text, end)) }
}

/// The edits that make `entry`'s signature block read `signature`, adding one if missing. With
/// `review`, a change beyond layout also leaves a review marker, unless one is there already.
pub fn set_signature(text: &str, entry: &Entry, signature: &str, review: bool) -> Vec<TextEdit> {
    let newline = newline_of(text);
    let block = signature_block(signature, newline);
    let Some(old) = &entry.signature else {
        let heading_end = line_end(text, entry.range.start);
        let mut insert = String::new();
        if !text[..heading_end].ends_with('\n') {
            insert.push_str(newline);
        }
        insert.push_str(&block);
        let pulls_body = entry.review.is_none()
            && !entry.body.is_empty()
            && entry.body_range.start >= heading_end
            && text[heading_end..entry.body_range.start].trim().is_empty();
        let end = if pulls_body { entry.body_range.start } else { heading_end };
        return vec![TextEdit::replace(heading_end..end, insert)];
    };
    if signature_lines(&old.text) == signature_lines(signature) {
        return Vec::new();
    }
    let mut new = block;
    if review && entry.review.is_none() && normalize(&old.text) != normalize(signature) {
        new.push_str(&review_marker(&old.text, newline));
    }
    vec![TextEdit::replace(old.range.clone(), new)]
}

/// Same as `gloss_model::normalize_signature`, which this crate cannot depend on.
fn normalize(signature: &str) -> String {
    let spaced = signature.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(spaced.len());
    let mut chars = spaced.chars().peekable();
    while let Some(c) = chars.next() {
        if c == ' '
            && (out.ends_with(['(', '[', '{', '<'])
                || chars.peek().is_some_and(|next| matches!(next, ')' | ']' | '}' | '>' | ',')))
        {
            continue;
        }
        out.push(c);
    }
    out
}

/// `<!-- gloss: signature changed, was: OLD -->` and a line break.
fn review_marker(was: &str, newline: &str) -> String {
    format!("<!-- gloss: signature changed, was: {} -->{newline}", signature_lines(was).join(newline))
}

fn heading_line(level: u8, symbol: &str, newline: &str) -> String {
    let level = usize::from(level.clamp(1, 6));
    format!("{} {}{newline}", "#".repeat(level), code_span(symbol.trim()))
}

/// `symbol` as one code span, with a longer, padded delimiter when it holds backticks.
fn code_span(symbol: &str) -> String {
    let run = longest_run(symbol, '`');
    if run == 0 {
        return format!("`{symbol}`");
    }
    let ticks = "`".repeat(run + 1);
    format!("{ticks} {symbol} {ticks}")
}

/// A ```` ```luau signature ```` block holding `signature`, with a fence longer than its backticks.
fn signature_block(signature: &str, newline: &str) -> String {
    let fence = "`".repeat(longest_run(signature, '`').max(2) + 1);
    let mut out = format!("{fence}{SIGNATURE_INFO}{newline}");
    for line in signature_lines(signature) {
        out.push_str(line);
        out.push_str(newline);
    }
    out.push_str(&fence);
    out.push_str(newline);
    out
}

/// The lines of a signature without their line breaks; none for an empty one.
fn signature_lines(signature: &str) -> Vec<&str> {
    let signature = signature.trim_end_matches(['\r', '\n']);
    if signature.is_empty() {
        return Vec::new();
    }
    signature.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).collect()
}

/// The lines of a body without their line breaks, blank lines at both ends left out.
fn body_lines(body: &str) -> Vec<&str> {
    let lines: Vec<&str> = body.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).collect();
    let blank = |line: &&str| line.trim().is_empty();
    let Some(first) = lines.iter().position(|line| !blank(line)) else {
        return Vec::new();
    };
    let last = lines.iter().rposition(|line| !blank(line)).unwrap_or(first);
    lines[first..=last].to_vec()
}

fn longest_run(text: &str, c: char) -> usize {
    let mut longest = 0;
    let mut run = 0;
    for ch in text.chars() {
        if ch == c {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    longest
}

/// The plain headings between entries rather than inside an entry's body: groups and sections.
fn section_headings(file: &DocFile) -> Vec<&Heading> {
    file.headings
        .iter()
        .filter(|heading| {
            !file.entries.iter().any(|entry| entry.range.start <= heading.range.start && heading.range.start < entry.range.end)
        })
        .collect()
}

/// Where `heading`'s section ends: the next heading at the same or a lower level, else the end.
fn section_end(file: &DocFile, text: &str, heading: &Heading) -> usize {
    let plain = file
        .headings
        .iter()
        .filter(|next| next.range.start > heading.range.start && next.level <= heading.level)
        .map(|next| next.range.start);
    let symbols = file
        .entries
        .iter()
        .filter(|next| next.range.start > heading.range.start && next.level <= heading.level)
        .map(|next| next.range.start);
    plain.chain(symbols).min().unwrap_or(text.len())
}

/// Inserts `block` at `at` with one blank line on each side, counting those already there.
fn place(text: &str, at: usize, block: &str, newline: &str) -> TextEdit {
    let before = &text[..at];
    let after = &text[at..];
    let mut out = String::new();
    if !before[gloss_edit::bom_len(before)..].is_empty() {
        let last_line = match before.strip_suffix('\n') {
            Some(rest) => rest.rsplit('\n').next().unwrap_or(""),
            None => {
                // The text ends without a line break.
                out.push_str(newline);
                before.rsplit('\n').next().unwrap_or("")
            }
        };
        if !is_blank(last_line) {
            out.push_str(newline);
        }
    }
    out.push_str(block);
    let next_line = after.split('\n').next().unwrap_or("");
    if !after.is_empty() && !is_blank(next_line) {
        out.push_str(newline);
    }
    TextEdit::insert(at, out)
}

fn is_blank(line: &str) -> bool {
    line.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}').is_empty()
}

/// The start of the run of blank lines ending at line start `at`, never inside a byte-order mark.
fn blank_lines_before(text: &str, at: usize) -> usize {
    let floor = gloss_edit::bom_len(text);
    let mut at = at;
    while at > floor {
        let Some(head) = text[..at].strip_suffix('\n') else { break };
        let start = head.rfind('\n').map_or(floor, |i| i + 1).max(floor);
        if !is_blank(&head[start..]) {
            break;
        }
        at = start;
    }
    at
}

/// The end of the run of blank lines that starts at `at`, a line start.
fn blank_lines_after(text: &str, at: usize) -> usize {
    let mut at = at;
    while at < text.len() {
        let end = line_end(text, at);
        if !is_blank(&text[at..end]) {
            break;
        }
        at = end;
    }
    at
}

/// The start of the line after the one holding `at`, or the end of the text.
fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |i| at + i + 1)
}

/// `"\r\n"` when the first line break of `text` is CRLF, else `"\n"`.
fn newline_of(text: &str) -> &'static str {
    match text.find('\n') {
        Some(at) if text[..at].ends_with('\r') => "\r\n",
        _ => "\n",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse;

    fn apply(text: &str, edits: &[TextEdit]) -> String {
        gloss_edit::apply(text, edits).expect("edits apply")
    }

    fn entry<'f>(file: &'f DocFile, symbol: &str) -> &'f Entry {
        file.entries.iter().find(|entry| entry.symbol == symbol).unwrap_or_else(|| panic!("no entry {symbol}"))
    }

    fn wait_ready() -> NewEntry<'static> {
        NewEntry {
            symbol: "Server.WaitReady",
            level: 3,
            signature: Some("function Server.WaitReady(player: Player, timeout: number?): boolean"),
            body: "Yields until the player completes the handshake.\n\n@yields\n@param timeout -- Seconds to wait.",
        }
    }

    #[test]
    fn an_entry_with_a_signature() {
        assert_eq!(
            render_entry(&wait_ready(), "\n"),
            "\
### `Server.WaitReady`
```luau signature
function Server.WaitReady(player: Player, timeout: number?): boolean
```
Yields until the player completes the handshake.

@yields
@param timeout -- Seconds to wait.
"
        );
    }

    #[test]
    fn crlf_everywhere() {
        let text = render_entry(&wait_ready(), "\r\n");
        assert_eq!(
            text,
            "### `Server.WaitReady`\r\n```luau signature\r\nfunction Server.WaitReady(player: Player, timeout: number?): boolean\r\n```\r\nYields until the player completes the handshake.\r\n\r\n@yields\r\n@param timeout -- Seconds to wait.\r\n"
        );
        // A body that already has CRLF line breaks does not get doubled `\r`s.
        let crlf_body = NewEntry { body: "One.\r\n\r\nTwo.\r\n", ..wait_ready() };
        assert!(render_entry(&crlf_body, "\r\n").ends_with("```\r\nOne.\r\n\r\nTwo.\r\n"));
        assert!(!render_entry(&crlf_body, "\n").contains('\r'));
    }

    #[test]
    fn stubs_titles_and_bodies_without_a_signature() {
        let stub = NewEntry { symbol: "Server.Kick", level: 3, signature: Some("function Server.Kick(player: Player): ()"), body: "" };
        assert_eq!(render_entry(&stub, "\n"), "### `Server.Kick`\n```luau signature\nfunction Server.Kick(player: Player): ()\n```\n");
        let bare = NewEntry { symbol: "Server.Kick", level: 3, signature: None, body: "\n\n" };
        assert_eq!(render_entry(&bare, "\n"), "### `Server.Kick`\n");

        // Without a block, a blank line separates the heading from the body.
        let title = NewEntry { symbol: "Server", level: 3, signature: None, body: "\n\nThe server half.\n\n@server\n\n" };
        assert_eq!(render_file(&title, "\n"), "# `Server`\n\nThe server half.\n\n@server\n");
        assert_eq!(render_file(&title, "\r\n"), "# `Server`\r\n\r\nThe server half.\r\n\r\n@server\r\n");
    }

    #[test]
    fn odd_symbols_and_signatures() {
        let odd = NewEntry { symbol: "a`b", level: 9, signature: Some("type T = \"```\""), body: "" };
        assert_eq!(render_entry(&odd, "\n"), "###### `` a`b ``\n````luau signature\ntype T = \"```\"\n````\n");
        let file = parse("a.md", &render_entry(&odd, "\n"));
        assert_eq!(file.entries[0].symbol, "a`b");
        assert_eq!(file.entries[0].signature.as_ref().map(|s| s.text.as_str()), Some("type T = \"```\""));

        let types = NewEntry { symbol: "type Server.Options", level: 3, signature: Some("type Options = { timeout: number? }"), body: "" };
        assert!(render_entry(&types, "\n").starts_with("### `type Server.Options`\n"));
    }

    #[test]
    fn round_trips_through_parse() {
        for newline in ["\n", "\r\n"] {
            let container = NewEntry { symbol: "Server", level: 1, signature: None, body: "The server half.\n\n@server" };
            let mut text = render_file(&container, newline);
            text.push_str(newline);
            text.push_str(&render_group("Lifecycle", newline));
            text.push_str(newline);
            text.push_str(&render_entry(&wait_ready(), newline));
            text.push_str(newline);
            let stub = NewEntry { symbol: "Server.Kick", level: 3, signature: Some("function Server.Kick(): ()"), body: "" };
            text.push_str(&render_entry(&stub, newline));
            let bare = NewEntry { symbol: "Server.Ping", level: 3, signature: None, body: "Pings.\n\n@function" };
            text.push_str(newline);
            text.push_str(&render_entry(&bare, newline));

            let file = parse("docs/api/Server.md", &text);
            assert!(file.problems.is_empty(), "{:#?}", file.problems);
            assert_eq!(file.newline, newline);
            let summary: Vec<_> = file.entries.iter().map(|e| (e.symbol.as_str(), e.level, e.group.as_deref(), e.is_stub())).collect();
            assert_eq!(
                summary,
                [
                    ("Server", 1, None, false),
                    ("Server.WaitReady", 3, Some("Lifecycle"), false),
                    ("Server.Kick", 3, Some("Lifecycle"), true),
                    ("Server.Ping", 3, Some("Lifecycle"), false),
                ]
            );
            let server = entry(&file, "Server");
            assert_eq!(server.body.replace('\r', ""), container.body);
            assert!(server.signature.is_none());
            let wait = entry(&file, "Server.WaitReady");
            assert_eq!(wait.signature.as_ref().map(|s| s.text.as_str()), wait_ready().signature);
            assert_eq!(wait.body.replace('\r', ""), wait_ready().body);
            assert_eq!(wait.block.description, "Yields until the player completes the handshake.");
            assert_eq!(wait.block.tags.len(), 2);
            assert!(wait.review.is_none());
            let ping = entry(&file, "Server.Ping");
            assert_eq!(ping.block.declared_name(), Some("Ping"));
            assert_eq!(ping.body.replace('\r', ""), bare.body);
        }
    }

    const FILE: &str = "\
# `Server`

Intro.

### `Server.A`
A.

## Lifecycle

### `Server.B`
B.

#### Example

```luau
x()
```

## Notes

Page content.
";

    #[test]
    fn inserting_into_a_group() {
        let file = parse("a.md", FILE);
        let new = render_entry(&NewEntry { symbol: "Server.C", level: 3, signature: None, body: "C." }, "\n");
        let edit = insert_entry(&file, FILE, Some("Lifecycle"), &new);
        let out = apply(FILE, &[edit]);
        assert!(out.contains("x()\n```\n\n### `Server.C`\n\nC.\n\n## Notes\n"), "{out}");
        let reread = parse("a.md", &out);
        assert_eq!(entry(&reread, "Server.C").group.as_deref(), Some("Lifecycle"));

        // A new group goes at the end of the file.
        let edit = insert_entry(&file, FILE, Some("Persistence"), &new);
        let out = apply(FILE, &[edit]);
        assert!(out.ends_with("Page content.\n\n## Persistence\n\n### `Server.C`\n\nC.\n"), "{out}");
        assert_eq!(entry(&parse("a.md", &out), "Server.C").group.as_deref(), Some("Persistence"));

        // A group heading with nothing under it yet: at the end of its section.
        let edit = insert_entry(&file, FILE, Some("Notes"), &new);
        let out = apply(FILE, &[edit]);
        assert!(out.ends_with("## Notes\n\nPage content.\n\n### `Server.C`\n\nC.\n"), "{out}");
    }

    #[test]
    fn inserting_without_a_group() {
        let file = parse("a.md", FILE);
        let new = render_entry(&NewEntry { symbol: "Server.C", level: 3, signature: None, body: "C." }, "\n");
        let out = apply(FILE, &[insert_entry(&file, FILE, None, &new)]);
        assert!(out.contains("### `Server.A`\nA.\n\n### `Server.C`\n\nC.\n\n## Lifecycle\n"), "{out}");
        assert_eq!(entry(&parse("a.md", &out), "Server.C").group, None);

        // After the title's introduction when no member is ungrouped.
        let text = "# `Server`\n\nIntro.\n\n## Lifecycle\n";
        let out = apply(text, &[insert_entry(&parse("a.md", text), text, None, &new)]);
        assert_eq!(out, "# `Server`\n\nIntro.\n\n### `Server.C`\n\nC.\n\n## Lifecycle\n");

        // Into an empty file, and after a last line with no line break.
        assert_eq!(apply("", &[insert_entry(&parse("a.md", ""), "", None, &new)]), new);
        let text = "# `Server`";
        let out = apply(text, &[insert_entry(&parse("a.md", text), text, None, &new)]);
        assert_eq!(out, "# `Server`\n\n### `Server.C`\n\nC.\n");
    }

    #[test]
    fn inserting_keeps_crlf() {
        let text = FILE.replace('\n', "\r\n");
        let file = parse("a.md", &text);
        let new = render_entry(&NewEntry { symbol: "Server.C", level: 3, signature: Some("function Server.C(): ()"), body: "" }, file.newline);
        let out = apply(&text, &[insert_entry(&file, &text, Some("Persistence"), &new)]);
        assert!(out.ends_with("Page content.\r\n\r\n## Persistence\r\n\r\n### `Server.C`\r\n```luau signature\r\nfunction Server.C(): ()\r\n```\r\n"), "{out:?}");
        assert!(!out.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn removing_entries() {
        let file = parse("a.md", FILE);
        // A member takes the blank lines before it.
        let out = apply(FILE, &[remove_entry(FILE, entry(&file, "Server.A"))]);
        assert!(out.starts_with("# `Server`\n\nIntro.\n\n## Lifecycle\n"), "{out}");
        // Its deeper headings go with it.
        let out = apply(FILE, &[remove_entry(FILE, entry(&file, "Server.B"))]);
        assert!(out.contains("## Lifecycle\n\n## Notes\n"), "{out}");
        // The first entry of the file takes the blank lines after it.
        let out = apply(FILE, &[remove_entry(FILE, entry(&file, "Server"))]);
        assert!(out.starts_with("### `Server.A`\nA.\n"), "{out}");

        // Neighbours removed together, the last one at the end of the file.
        let text = "# `S`\n\n### `S.a`\nA.\n\n### `S.b`\n```luau signature\nfunction S.b(): ()\n```\n";
        let file = parse("a.md", text);
        let edits = [remove_entry(text, entry(&file, "S.a")), remove_entry(text, entry(&file, "S.b"))];
        assert_eq!(apply(text, &edits), "# `S`\n");
        let all: Vec<&Entry> = file.entries.iter().collect();
        assert_eq!(remove_entries(text, &all).len(), 1);
        assert_eq!(apply(text, &remove_entries(text, &all)), "");
        let first_two = [entry(&file, "S.a"), entry(&file, "S")];
        assert_eq!(
            apply(text, &remove_entries(text, &first_two)),
            "### `S.b`\n```luau signature\nfunction S.b(): ()\n```\n"
        );
        // Runs apart: one at the top takes the blank lines after it, the other those before it.
        let text = "# `S`\n\nIntro.\n\n## G\n\n### `S.a`\nA.\n";
        let file = parse("a.md", text);
        let both = [entry(&file, "S"), entry(&file, "S.a")];
        assert_eq!(apply(text, &remove_entries(text, &both)), "## G\n");

        // CRLF and a byte-order mark.
        let text = "\u{feff}# `S`\r\n\r\n### `S.a`\r\nA.\r\n";
        let file = parse("a.md", text);
        assert_eq!(apply(text, &[remove_entry(text, entry(&file, "S.a"))]), "\u{feff}# `S`\r\n");
        assert_eq!(apply(text, &[remove_entry(text, entry(&file, "S"))]), "\u{feff}### `S.a`\r\nA.\r\n");
    }

    #[test]
    fn inserting_a_signature_block() {
        // Under a bare heading.
        let text = "### `S.a`\n\n### `S.b`\n";
        let file = parse("a.md", text);
        let out = apply(text, &set_signature(text, entry(&file, "S.a"), "function S.a(): ()", true));
        assert_eq!(out, "### `S.a`\n```luau signature\nfunction S.a(): ()\n```\n\n### `S.b`\n");

        // A body separated from the heading moves up under the block, as `render_entry` writes it.
        let text = "### `S.a`\n\nDoes a.\n";
        let file = parse("a.md", text);
        let out = apply(text, &set_signature(text, entry(&file, "S.a"), "function S.a(): ()", true));
        let rendered = render_entry(&NewEntry { symbol: "S.a", level: 3, signature: Some("function S.a(): ()"), body: "Does a." }, "\n");
        assert_eq!(out, rendered);

        // A heading at the end of a file with no final line break, in a CRLF file.
        let text = "# `S`\r\n## `S.a`";
        let file = parse("a.md", text);
        let out = apply(text, &set_signature(text, entry(&file, "S.a"), "function S.a(): ()", true));
        assert_eq!(out, "# `S`\r\n## `S.a`\r\n```luau signature\r\nfunction S.a(): ()\r\n```\r\n");
    }

    #[test]
    fn rewriting_a_signature_block() {
        let text = "### `S.a`\n```luau signature\nfunction S.a(): ()\n```\nDoes a.\n";
        let file = parse("a.md", text);
        let a = entry(&file, "S.a");

        // The same text: nothing to do.
        assert!(set_signature(text, a, "function S.a(): ()", true).is_empty());

        // Without review: the block only.
        let out = apply(text, &set_signature(text, a, "function S.a(n: number): ()", false));
        assert_eq!(out, "### `S.a`\n```luau signature\nfunction S.a(n: number): ()\n```\nDoes a.\n");

        // With review: a marker under the block records the old signature.
        let out = apply(text, &set_signature(text, a, "function S.a(n: number): ()", true));
        assert_eq!(
            out,
            "### `S.a`\n```luau signature\nfunction S.a(n: number): ()\n```\n<!-- gloss: signature changed, was: function S.a(): () -->\nDoes a.\n"
        );
        let reread = parse("a.md", &out);
        let a2 = entry(&reread, "S.a");
        assert_eq!(a2.review.as_ref().map(|r| r.was.as_str()), Some("function S.a(): ()"));
        assert_eq!(a2.body, "Does a.");

        // A second change keeps the first `was`.
        let out2 = apply(&out, &set_signature(&out, a2, "function S.a(n: string): ()", true));
        let a3 = parse("a.md", &out2);
        let a3 = entry(&a3, "S.a");
        assert_eq!(a3.signature.as_ref().map(|s| s.text.as_str()), Some("function S.a(n: string): ()"));
        assert_eq!(a3.review.as_ref().map(|r| r.was.as_str()), Some("function S.a(): ()"));
        assert_eq!(out2.matches("<!--").count(), 1);

        // Reformatting only is not a change worth a review.
        let out = apply(text, &set_signature(text, a, "function S.a():  ()", true));
        assert!(!out.contains("<!--"), "{out}");

        // Nor is putting a multi-line signature on one line.
        let text = "### `S.b`\n```luau signature\nfunction S.b(\n\tn: number,\n\tm: string\n): ()\n```\nDoes b.\n";
        let file = parse("b.md", text);
        let out = apply(text, &set_signature(text, entry(&file, "S.b"), "function S.b(n: number, m: string): ()", true));
        assert_eq!(out, "### `S.b`\n```luau signature\nfunction S.b(n: number, m: string): ()\n```\nDoes b.\n");
    }

    #[test]
    fn rewriting_a_multi_line_signature_in_a_crlf_file() {
        let text = "### `S.a`\r\n```luau signature\r\nfunction S.a(\r\n\tn: number\r\n): ()\r\n```\r\nDoes a.\r\n";
        let file = parse("a.md", text);
        let a = entry(&file, "S.a");
        assert!(set_signature(text, a, "function S.a(\n\tn: number\n): ()", true).is_empty());
        let out = apply(text, &set_signature(text, a, "function S.a(n: string): ()", true));
        assert_eq!(
            out,
            "### `S.a`\r\n```luau signature\r\nfunction S.a(n: string): ()\r\n```\r\n<!-- gloss: signature changed, was: function S.a(\r\n\tn: number\r\n): () -->\r\nDoes a.\r\n"
        );
        let reread = parse("a.md", &out);
        assert_eq!(entry(&reread, "S.a").review.as_ref().map(|r| r.was.as_str()), Some("function S.a(\n\tn: number\n): ()"));
    }
}
