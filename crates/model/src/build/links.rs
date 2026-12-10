//! Finding symbol links in Markdown prose: `[Server.WaitReady]` and ``[`Server.WaitReady`]``.
//! Code, real links, reference definitions, task boxes, escaped brackets and indexing are skipped.

/// One candidate: the text between the brackets, verbatim, and its line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Candidate {
    pub text: String,
    pub line: Option<u32>,
}

/// Scans Markdown `text`; `line_of(i)` is the file line of line `i`.
pub(super) fn scan(text: &str, line_of: &dyn Fn(usize) -> Option<u32>, out: &mut Vec<Candidate>) {
    let mut fence: Option<(char, usize)> = None;
    for (index, line) in text.split('\n').enumerate() {
        let trimmed = line.trim_start();
        if let Some((marker, len)) = fence {
            let run = trimmed.chars().take_while(|&c| c == marker).count();
            if run >= len && trimmed[run * marker.len_utf8()..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        if let Some(marker) = trimmed.chars().next().filter(|&c| c == '`' || c == '~') {
            let run = trimmed.chars().take_while(|&c| c == marker).count();
            if run >= 3 {
                fence = Some((marker, run));
                continue;
            }
        }
        scan_line(line, line_of(index), out);
    }
}

fn scan_line(line: &str, at: Option<u32>, out: &mut Vec<Candidate>) {
    let bytes = line.as_bytes();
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
                    Some(b':') if line[..i].trim().is_empty() && is_definition(&line[close + 2..]) => return,
                    _ => {}
                }
                if matches!(content, " " | "x" | "X") && after_list_marker(&line[..i]) {
                    i = close + 1;
                    continue;
                }
                if is_symbol(content) {
                    out.push(Candidate { text: content.to_string(), line: at });
                }
                i = close + 1;
            }
            _ => i += 1,
        }
    }
}

/// The index after the code span at `start`, or after its opening backticks if it never closes.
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

/// The `]` closing the bracket whose content starts at `from`; `None` if a `[` comes first.
fn find_close(bytes: &[u8], from: usize) -> Option<usize> {
    let mut j = from;
    while j < bytes.len() {
        match bytes[j] {
            b'\\' => j += 2,
            b'`' => {
                let end = skip_code_span(bytes, j);
                let run = bytes[j..].iter().take_while(|&&b| b == b'`').count();
                if end == j + run {
                    // An unclosed backtick is literal.
                    j += run;
                } else {
                    j = end;
                }
            }
            b']' => return Some(j),
            b'[' => return None,
            _ => j += 1,
        }
    }
    None
}

/// The index after the `)` matching the `(` at `open`.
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

/// Whether what follows `[label]:` is a destination and at most a title: a reference definition.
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

/// Only a list marker (`-`, `*`, `+`, `1.`) and spaces before.
fn after_list_marker(before: &str) -> bool {
    let text = before.trim();
    if matches!(text, "-" | "*" | "+") {
        return true;
    }
    // `1.` or `1)`: digits, then the marker.
    match text.strip_suffix(['.', ')']) {
        Some(digits) => !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()),
        None => false,
    }
}

/// A path of names, maybe in backticks, with an optional `type ` prefix and `()` suffix.
pub(super) fn is_symbol(content: &str) -> bool {
    let mut text = content.trim();
    if text.len() >= 2 && text.starts_with('`') && text.ends_with('`') {
        text = &text[1..text.len() - 1];
    }
    let text = text.strip_prefix("type ").unwrap_or(text);
    let text = text.strip_suffix("()").unwrap_or(text);
    !text.is_empty()
        && text.split(['.', ':']).all(|segment| {
            segment.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && segment.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<(String, Option<u32>)> {
        let mut out = Vec::new();
        scan(text, &|i| Some(i as u32 + 10), &mut out);
        out.into_iter().map(|c| (c.text, c.line)).collect()
    }

    #[test]
    fn finds_symbol_links() {
        assert_eq!(
            found("See [Server.WaitReady] and [`Signal:Connect`].\nAlso [Net]."),
            vec![
                ("Server.WaitReady".into(), Some(10)),
                ("`Signal:Connect`".into(), Some(10)),
                ("Net".into(), Some(11)),
            ]
        );
    }

    #[test]
    fn skips_code_links_and_boxes() {
        let text = "Use `t[Server.X]` or [docs](https://x.y/[A]) or [ref][Net.T].\n\
                    [Net.Y]: https://example.com\n\
                    - [ ] todo\n\
                    - [x] done\n\
                    ```lua\n\
                    local a = b[Net.Z]\n\
                    ```\n\
                    t[key] and f()[Index] and \\[Escaped] and [two words] and [1.2]";
        assert_eq!(found(text), Vec::<(String, Option<u32>)>::new());
    }

    #[test]
    fn definitions_need_a_destination_only() {
        let text = "[Net.Y]: https://example.com \"Title\"\n\
                    [Net.Z]: <./page.md>\n\
                    [Net.Debug]: Studio diagnostics; inert in live games.";
        assert_eq!(found(text), vec![("Net.Debug".into(), Some(12))]);
    }

    #[test]
    fn symbols() {
        assert!(is_symbol("Server.WaitReady"));
        assert!(is_symbol("`t.Float`"));
        assert!(is_symbol("type Net.Group"));
        assert!(is_symbol("Scribe.new()"));
        assert!(!is_symbol("e.g. this"));
        assert!(!is_symbol("!NOTE"));
        assert!(!is_symbol(""));
    }
}
