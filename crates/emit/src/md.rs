//! Line-level Markdown scanning: fenced code blocks, code spans, inline links and symbol links.

use std::ops::Range;

/// Tracks fenced code blocks (three or more backticks or tildes) across lines.
#[derive(Debug, Default, Clone)]
pub struct Fences {
    open: Option<(char, usize)>,
}

impl Fences {
    /// Whether the lines fed so far leave a fenced block open.
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Feeds one line. True when the line is part of a fenced block, fences included.
    pub fn line(&mut self, line: &str) -> bool {
        let trimmed = line.trim_start_matches([' ', '\t']);
        let marker = trimmed.chars().next().filter(|&c| c == '`' || c == '~');
        let run = marker.map_or(0, |m| trimmed.chars().take_while(|&c| c == m).count());
        match self.open {
            Some((ch, len)) => {
                if marker == Some(ch) && run >= len && trimmed[run..].trim().is_empty() {
                    self.open = None;
                }
                true
            }
            None => {
                if let Some(ch) = marker
                    && run >= 3
                    && !(ch == '`' && trimmed[run..].contains('`'))
                {
                    self.open = Some((ch, run));
                    return true;
                }
                false
            }
        }
    }
}

/// The byte ranges of a line's code spans, backticks included.
pub fn code_spans(line: &str) -> Vec<Range<usize>> {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'`' => {
                let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
                let mut j = i + run;
                let mut closed = None;
                while j < bytes.len() {
                    if bytes[j] == b'`' {
                        let close = bytes[j..].iter().take_while(|&&b| b == b'`').count();
                        if close == run {
                            closed = Some(j + close);
                            break;
                        }
                        j += close;
                    } else {
                        j += 1;
                    }
                }
                match closed {
                    Some(end) => {
                        spans.push(i..end);
                        i = end;
                    }
                    None => i += run,
                }
            }
            _ => i += 1,
        }
    }
    spans
}

fn in_spans(spans: &[Range<usize>], at: usize) -> bool {
    spans.iter().any(|span| span.contains(&at))
}

/// One inline link or image: `[label](destination)`, with the destination's byte range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineLink {
    /// The label's byte range, without the brackets.
    pub label: Range<usize>,
    /// The destination's byte range, without the parentheses.
    pub dest: Range<usize>,
}

/// The inline links in a line outside code spans; a link with a title is left alone.
pub fn inline_links(line: &str) -> Vec<InlineLink> {
    let bytes = line.as_bytes();
    let spans = code_spans(line);
    let mut links = Vec::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b']' && bytes[i + 1] == b'(' && !in_spans(&spans, i) {
            let start = i + 2;
            let mut j = start;
            while j < bytes.len() && bytes[j] != b')' && !bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b')' && j > start {
                let label_start = label_start(line, i, &spans).unwrap_or(i);
                links.push(InlineLink { label: label_start..i, dest: start..j });
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    links
}

/// The start of the label whose `]` is at `close`: after the matching `[`.
fn label_start(line: &str, close: usize, spans: &[Range<usize>]) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut depth = 0usize;
    let mut j = close;
    while j > 0 {
        j -= 1;
        if in_spans(spans, j) {
            continue;
        }
        match bytes[j] {
            b']' => depth += 1,
            b'[' if j == 0 || bytes[j - 1] != b'\\' => {
                if depth == 0 {
                    return Some(j + 1);
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    None
}

/// A symbol link in prose: `[Server.WaitReady]` or ``[`Signal:Connect`]``.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolLink {
    /// The whole link, brackets included.
    pub range: Range<usize>,
    /// The text between the brackets, as written.
    pub text: String,
}

/// The symbol links in a line, by the rules `gloss_model` uses: bracketed paths of names.
pub fn symbol_links(line: &str) -> Vec<SymbolLink> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'`' => i = skip_code_span(bytes, i),
            b'[' => {
                let indexing =
                    i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || matches!(bytes[i - 1], b'_' | b']' | b')'));
                if indexing {
                    i += 1;
                    continue;
                }
                let Some(close) = find_close(bytes, i + 1) else {
                    i += 1;
                    continue;
                };
                let content = &line[i + 1..close];
                match bytes.get(close + 1) {
                    Some(b'(') => {
                        i = skip_parens(bytes, close + 1);
                        continue;
                    }
                    Some(b'[') => {
                        i = find_close(bytes, close + 2).map_or(close + 2, |end| end + 1);
                        continue;
                    }
                    Some(b':') if line[..i].trim().is_empty() && is_definition(&line[close + 2..]) => return out,
                    _ => {}
                }
                if matches!(content, " " | "x" | "X") && after_list_marker(&line[..i]) {
                    i = close + 1;
                    continue;
                }
                if is_symbol(content) {
                    out.push(SymbolLink { range: i..close + 1, text: content.to_owned() });
                }
                i = close + 1;
            }
            _ => i += 1,
        }
    }
    out
}

fn skip_code_span(bytes: &[u8], start: usize) -> usize {
    let run = bytes[start..].iter().take_while(|&&b| b == b'`').count();
    let mut j = start + run;
    while j < bytes.len() {
        if bytes[j] == b'`' {
            let close = bytes[j..].iter().take_while(|&&b| b == b'`').count();
            if close == run {
                return j + close;
            }
            j += close;
        } else {
            j += 1;
        }
    }
    start + run
}

fn find_close(bytes: &[u8], from: usize) -> Option<usize> {
    let mut j = from;
    while j < bytes.len() {
        match bytes[j] {
            b'\\' => j += 2,
            b'`' => {
                let end = skip_code_span(bytes, j);
                let run = bytes[j..].iter().take_while(|&&b| b == b'`').count();
                j = if end == j + run { j + run } else { end };
            }
            b']' => return Some(j),
            b'[' => return None,
            _ => j += 1,
        }
    }
    None
}

fn skip_parens(bytes: &[u8], open: usize) -> usize {
    let mut depth = 0usize;
    let mut j = open;
    while j < bytes.len() {
        match bytes[j] {
            b'\\' => j += 1,
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return j + 1;
                }
            }
            _ => {}
        }
        j += 1;
    }
    bytes.len()
}

/// Whether the text after `[label]:` is a destination and optional title, not prose.
fn is_definition(rest: &str) -> bool {
    let rest = rest.trim();
    let after = if let Some(inner) = rest.strip_prefix('<') {
        match inner.find('>') {
            Some(end) => &inner[end + 1..],
            None => return false,
        }
    } else {
        rest.find(char::is_whitespace).map_or("", |at| &rest[at..])
    };
    let title = after.trim();
    let quoted = |open: char, close: char| title.len() >= 2 && title.starts_with(open) && title.ends_with(close);
    title.is_empty() || quoted('"', '"') || quoted('\'', '\'') || quoted('(', ')')
}

fn after_list_marker(before: &str) -> bool {
    let text = before.trim();
    if matches!(text, "-" | "*" | "+") {
        return true;
    }
    match text.strip_suffix(['.', ')']) {
        Some(digits) => !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()),
        None => false,
    }
}

/// Whether bracketed text is a path of names, such as `Server.WaitReady` or `type Net.Group`.
pub fn is_symbol(content: &str) -> bool {
    let text = symbol_text(content);
    !text.is_empty()
        && text.split(['.', ':']).all(|segment| {
            segment.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && segment.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

/// The path a symbol link names: without backticks, a `type ` prefix or a `()` suffix.
pub fn symbol_text(content: &str) -> &str {
    let mut text = content.trim();
    if text.len() >= 2 && text.starts_with('`') && text.ends_with('`') {
        text = &text[1..text.len() - 1];
    }
    let text = text.strip_prefix("type ").unwrap_or(text);
    text.strip_suffix("()").unwrap_or(text)
}

/// Escapes `|` in a table row's code spans, which GFM would read as cell boundaries.
pub fn escape_table_pipes(line: &str) -> String {
    if !line.trim_start().starts_with('|') || !line.contains('`') {
        return line.to_owned();
    }
    map_single_code_spans(line, |code| {
        let mut out = String::with_capacity(code.len());
        let mut previous = '\0';
        for c in code.chars() {
            if c == '|' && previous != '\\' {
                out.push('\\');
            }
            out.push(c);
            previous = c;
        }
        out
    })
}

/// Unescapes `\|` in code spans, the inverse of [`escape_table_pipes`].
pub fn unescape_code_pipes(line: &str) -> String {
    if !line.contains("\\|") {
        return line.to_owned();
    }
    map_single_code_spans(line, |code| code.replace("\\|", "|"))
}

/// Applies `f` to each `` `...` `` span (single backticks, no backtick inside).
fn map_single_code_spans(line: &str, f: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(line.len() + 8);
    let mut rest = line;
    while let Some(open) = rest.find('`') {
        let after = &rest[open + 1..];
        match after.find('`') {
            Some(close) => {
                out.push_str(&rest[..open]);
                out.push_str(&f(&rest[open..open + 1 + close + 1]));
                rest = &after[close + 1..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out
}

/// The anchors a line's raw HTML defines (`id`, `<a name>`), outside code spans.
pub fn html_ids(line: &str) -> Vec<String> {
    if !line.contains('<') {
        return Vec::new();
    }
    let spans = code_spans(line);
    let mut out = Vec::new();
    for attr in [" id=\"", " name=\""] {
        let mut from = 0;
        while let Some(at) = line[from..].find(attr) {
            let start = from + at + attr.len();
            from = start;
            if in_spans(&spans, start) {
                continue;
            }
            let tag_open = line[..start].rfind('<');
            let tag_closed = line[..start].rfind('>');
            if tag_open.is_none() || tag_closed > tag_open {
                continue;
            }
            if attr == " name=\"" && !line[tag_open.unwrap_or(0)..].starts_with("<a") {
                continue;
            }
            if let Some(end) = line[start..].find('"') {
                out.push(line[start..start + end].to_owned());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fences() {
        let mut fences = Fences::default();
        // A closing fence has nothing after it and is at least as long, as in CommonMark.
        let lines = ["a", "```lua", "# not a heading", "``` not closing", "````", "b", "~~~", "```", "~~~~", "c"];
        let inside: Vec<bool> = lines.iter().map(|line| fences.line(line)).collect();
        assert_eq!(inside, [false, true, true, true, true, false, true, true, true, false]);
    }

    #[test]
    fn links_outside_code() {
        let line = "See [a](x.md#b) and `[c](d)` and ![e](f.png) and [g](h \"t\").";
        let found: Vec<(&str, &str)> =
            inline_links(line).iter().map(|link| (&line[link.label.clone()], &line[link.dest.clone()])).collect();
        assert_eq!(found, [("a", "x.md#b"), ("e", "f.png")]);
    }

    #[test]
    fn symbols() {
        let line = "Use [Server.WaitReady] or [`Signal:Connect`], not `[Net.X]`, [x](y) or t[k].";
        let found: Vec<String> = symbol_links(line).into_iter().map(|link| link.text).collect();
        assert_eq!(found, ["Server.WaitReady", "`Signal:Connect`"]);
        assert_eq!(symbol_text("`type Net.Group`"), "Net.Group");
    }

    #[test]
    fn table_pipes() {
        assert_eq!(escape_table_pipes("| `a | b` | c |"), "| `a \\| b` | c |");
        assert_eq!(escape_table_pipes("| `a \\| b` |"), "| `a \\| b` |");
        assert_eq!(escape_table_pipes("not `a | b`"), "not `a | b`");
        assert_eq!(unescape_code_pipes("x `a \\| b` y \\|"), "x `a | b` y \\|");
    }

    #[test]
    fn ids() {
        assert_eq!(html_ids(r#"<span id="install"></span> <a name="old">x</a>"#), ["install", "old"]);
        assert!(html_ids("`<span id=\"code\">`").is_empty());
    }
}
