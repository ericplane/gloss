//! Slugs, escaping and other small text helpers.

/// A member anchor: lowercase alphanumerics joined by `-`, so `Raw.F32` is `raw-f32`.
pub fn slug(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut dash = false;
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c);
        } else {
            dash = true;
        }
    }
    out
}

/// A heading anchor as Python-Markdown's `toc` extension makes it; `0.1.0` is `010`.
pub fn heading_slug(text: &str) -> String {
    let text = strip_links(text);
    let text = strip_tags(&text);
    let text = html_unescape(&text);
    let mut kept = String::with_capacity(text.len());
    for c in text.chars() {
        let Some(c) = fold(c) else { continue };
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' || c.is_ascii_whitespace() {
            kept.push(c);
        }
    }
    let kept = kept.trim_matches(|c: char| c.is_ascii_whitespace()).to_ascii_lowercase();
    let mut out = String::with_capacity(kept.len());
    let mut run = false;
    for c in kept.chars() {
        if c == '-' || c.is_ascii_whitespace() {
            if !run {
                out.push('-');
            }
            run = true;
        } else {
            out.push(c);
            run = false;
        }
    }
    out
}

/// A heading anchor as GitHub makes it.
pub fn github_slug(text: &str) -> String {
    let text = strip_links(text);
    let text = strip_tags(&text);
    let text = html_unescape(&text);
    let mut out = String::with_capacity(text.len());
    for c in text.trim().chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() || c == '-' || c == '_' {
            out.push(c);
        } else if c == ' ' {
            out.push('-');
        }
    }
    out
}

/// `[text](url)` and `![alt](src)` become their text.
fn strip_links(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut copied = 0;
    while i < bytes.len() {
        if bytes[i] == b'['
            && let Some(close) = text[i + 1..].find(']').map(|at| i + 1 + at)
            && close > i + 1
            && bytes.get(close + 1) == Some(&b'(')
            && let Some(end) = text[close + 2..].find(')').map(|at| close + 2 + at)
        {
            let start = if i > 0 && bytes[i - 1] == b'!' { i - 1 } else { i };
            out.push_str(&text[copied..start]);
            out.push_str(&text[i + 1..close]);
            i = end + 1;
            copied = i;
            continue;
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
    out
}

/// Deletes `<...>` tags.
fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        match rest[open + 1..].find('>') {
            Some(close) if close > 0 => {
                out.push_str(&rest[..open]);
                rest = &rest[open + 1 + close + 1..];
            }
            _ => {
                out.push_str(&rest[..=open]);
                rest = &rest[open + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A character folded to ASCII: Latin letters lose their accents, other non-ASCII is dropped.
fn fold(c: char) -> Option<char> {
    if c.is_ascii() {
        return Some(c);
    }
    Some(match c {
        'À'..='Å' => 'A',
        'à'..='å' => 'a',
        'Ç' => 'C',
        'ç' => 'c',
        'È'..='Ë' => 'E',
        'è'..='ë' => 'e',
        'Ì'..='Ï' => 'I',
        'ì'..='ï' => 'i',
        'Ñ' => 'N',
        'ñ' => 'n',
        'Ò'..='Ö' => 'O',
        'ò'..='ö' => 'o',
        'Ù'..='Ü' => 'U',
        'ù'..='ü' => 'u',
        'Ý' => 'Y',
        'ý' | 'ÿ' => 'y',
        '\u{a0}' => ' ',
        _ => return None,
    })
}

/// Escapes `&`, `<`, `>`, `"` and `'` for HTML text and attributes.
pub fn html_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(c),
        }
    }
    out
}

/// Escapes `&`, `<` and `>` only: text in a heading or a table, where quotes are fine.
pub fn html_escape_text(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Decodes the common named entities and numeric character references.
pub fn html_unescape(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let end = after.find(';').filter(|&end| end <= 10);
        let decoded = end.and_then(|end| {
            let name = &after[..end];
            let c = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                "mdash" => Some('\u{2014}'),
                "ndash" => Some('\u{2013}'),
                "hellip" => Some('\u{2026}'),
                _ => name
                    .strip_prefix("#x")
                    .or_else(|| name.strip_prefix("#X"))
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .or_else(|| name.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                    .and_then(char::from_u32),
            };
            c.map(|c| (c, end))
        });
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = &after[end + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The text as a JSON string literal.
pub fn json_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned())
}

/// The text with `\r\n` and lone `\r` line breaks made `\n`, and a byte-order mark removed.
pub fn normalize_newlines(text: &str) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if !text.contains('\r') {
        return text.to_owned();
    }
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// A path's folder: `docs/guide` for `docs/guide/x.md`, empty for `x.md`.
pub fn parent(path: &str) -> &str {
    path.rfind('/').map_or("", |at| &path[..at])
}

/// Joins `relative` onto the folder `base`, resolving `.` and `..`; `None` above the root.
pub fn join(base: &str, relative: &str) -> Option<String> {
    let mut parts: Vec<&str> = base.split('/').filter(|part| !part.is_empty()).collect();
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// The relative path from the folder `from` to `to`; `.` when they are the same.
pub fn relative(to: &str, from: &str) -> String {
    let to_parts: Vec<&str> = to.split('/').filter(|part| !part.is_empty()).collect();
    let from_parts: Vec<&str> = from.split('/').filter(|part| !part.is_empty()).collect();
    let common = to_parts.iter().zip(&from_parts).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<&str> = vec![".."; from_parts.len() - common];
    parts.extend(&to_parts[common..]);
    if parts.is_empty() { ".".to_owned() } else { parts.join("/") }
}

/// The first sentence of a paragraph, on one line.
pub fn first_sentence(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut end = flat.len();
    let bytes = flat.as_bytes();
    let mut in_code = false;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'`' => in_code = !in_code,
            b'.' | b'!' | b'?' if !in_code && (i + 1 == bytes.len() || bytes[i + 1] == b' ') => {
                end = i + 1;
                break;
            }
            _ => {}
        }
    }
    flat[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_slugs() {
        assert_eq!(slug("WaitReady"), "waitready");
        assert_eq!(slug("Raw.F32"), "raw-f32");
        assert_eq!(slug("__call"), "call");
        assert_eq!(slug("Exchange.Attempt"), "exchange-attempt");
        assert_eq!(slug("Server#2"), "server-2");
    }

    #[test]
    fn heading_slugs_match_python_markdown() {
        assert_eq!(heading_slug("Find a member"), "find-a-member");
        assert_eq!(heading_slug("0.1.0"), "010");
        assert_eq!(heading_slug("`Server.WaitReady`"), "serverwaitready");
        assert_eq!(heading_slug("What [the docs](x.md) say"), "what-the-docs-say");
        assert_eq!(heading_slug("A &amp; B"), "a-b");
        assert_eq!(heading_slug("Codec&lt;T&gt;"), "codect");
        assert_eq!(heading_slug("Café -- au lait"), "cafe-au-lait");
        assert_eq!(heading_slug("snake_case name"), "snake_case-name");
        assert_eq!(heading_slug("Why `Pow` beats it?"), "why-pow-beats-it");
    }

    #[test]
    fn github_slugs() {
        assert_eq!(github_slug("`Server.WaitReady`"), "serverwaitready");
        assert_eq!(github_slug("Foo & Bar"), "foo--bar");
        assert_eq!(github_slug("snake_case name"), "snake_case-name");
    }

    #[test]
    fn paths() {
        assert_eq!(join("docs/guide", "../../SECURITY.md").as_deref(), Some("SECURITY.md"));
        assert_eq!(join("docs/guide", "./x.md").as_deref(), Some("docs/guide/x.md"));
        assert_eq!(join("", "../x.md"), None);
        assert_eq!(relative("api/server", "api/server"), ".");
        assert_eq!(relative("api/types", "api/server"), "../types");
        assert_eq!(relative("configuration", "api/scribe"), "../../configuration");
        assert_eq!(relative("security", "changelog"), "../security");
        assert_eq!(relative("api/net", "api"), "net");
    }

    #[test]
    fn unescaping() {
        assert_eq!(html_unescape("a &lt;b&gt; &amp; &#39;c&#x27; &bogus; &"), "a <b> & 'c' &bogus; &");
    }

    #[test]
    fn sentences() {
        assert_eq!(first_sentence("Yields until ready. Returns false."), "Yields until ready.");
        assert_eq!(first_sentence("Calls `x.y()` once.\nThen more."), "Calls `x.y()` once.");
        assert_eq!(first_sentence("No full stop"), "No full stop");
    }
}
