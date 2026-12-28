//! Converts Markdown into a target's dialect line by line: admonitions, heading anchors, links.
//!
//! Admonitions may be GitHub alerts, MkDocs notes (`!!!`, collapsible `???`) or `:::` blocks.

use crate::md::{self, Fences};
use crate::text;

/// GitHub alert kinds and their asides; CAUTION is red on GitHub, so it is danger.
const ALERTS: [(&str, &str); 5] =
    [("NOTE", "note"), ("TIP", "tip"), ("IMPORTANT", "note"), ("WARNING", "caution"), ("CAUTION", "danger")];

/// MkDocs and Docusaurus admonition types and the aside each becomes. Others are notes.
fn aside_kind(style: &str) -> &'static str {
    match style {
        "tip" | "success" | "hint" => "tip",
        "warning" | "caution" | "attention" => "caution",
        "danger" | "failure" | "error" | "bug" => "danger",
        _ => "note",
    }
}

/// Removes a YAML front matter block at the top of the text.
pub fn strip_frontmatter(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("---\n") else {
        return text;
    };
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        offset += line.len();
        if line.trim_end_matches('\n') == "---" {
            return &rest[offset..];
        }
    }
    text
}

/// Leaves out the lines that `--# ` hides in `lua` and `luau` code blocks: `gloss check` reads them,
/// readers don't. A block that had some loses its leading and trailing blank lines, and a run of
/// blank lines in it becomes one.
pub fn drop_hidden_lines(text: &str) -> String {
    let mut fences = Fences::default();
    let mut out: Vec<&str> = Vec::new();
    // The open Luau block: where its code starts in `out`, and whether a line was left out.
    let mut block: Option<(usize, bool)> = None;
    for line in text.split('\n') {
        let was_open = fences.is_open();
        let fenced = fences.line(line);
        if !was_open {
            if fenced && is_luau_fence(line) {
                block = Some((out.len() + 1, false));
            }
            out.push(line);
        } else if !fences.is_open() {
            if let Some((start, true)) = block.take() {
                tidy_blank_lines(&mut out, start);
            }
            out.push(line);
        } else if let Some((_, dropped)) = &mut block
            && is_hidden(line)
        {
            *dropped = true;
        } else {
            out.push(line);
        }
    }
    if let Some((start, true)) = block {
        tidy_blank_lines(&mut out, start);
    }
    out.join("\n")
}

/// Whether `line` opens a block `gloss check` reads: its language is `lua` or `luau`.
fn is_luau_fence(line: &str) -> bool {
    let rest = line.trim_start_matches([' ', '\t']);
    let Some(marker) = rest.chars().next() else { return false };
    let lang = rest.trim_start_matches(marker).split_whitespace().next().unwrap_or("");
    lang.eq_ignore_ascii_case("lua") || lang.eq_ignore_ascii_case("luau")
}

/// Whether `gloss check` reads `line` as hidden: `--# code`, or `--#` alone.
fn is_hidden(line: &str) -> bool {
    let body = line.trim_start_matches([' ', '\t']);
    body.starts_with("--# ") || body.trim_end() == "--#"
}

/// Drops the blank lines at the start and end of `lines[start..]`, and all but the first of each run.
fn tidy_blank_lines(lines: &mut Vec<&str>, start: usize) {
    let code: Vec<&str> = lines.drain(start..).collect();
    for line in code {
        let blank = line.trim().is_empty();
        if blank && lines[start..].last().is_none_or(|last| last.trim().is_empty()) {
            continue;
        }
        lines.push(line);
    }
    while lines.len() > start && lines.last().is_some_and(|last| last.trim().is_empty()) {
        lines.pop();
    }
}

/// Converts admonitions into Starlight asides; `details` is the class prefix of collapsible notes.
pub fn admonitions(text: &str, details: &str) -> String {
    let text = docusaurus(text);
    let text = github_alerts(&text);
    mkdocs(&text, details)
}

fn aside(kind: &str, title: &str, content: &str, out: &mut Vec<String>) {
    let title = title.replace("\\\"", "\"").replace('[', "\\[").replace(']', "\\]");
    out.push(format!(":::{kind}[{title}]"));
    out.push(content.to_owned());
    out.push(":::".to_owned());
    out.push(String::new());
}

fn github_alerts(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut fences = Fences::default();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if fences.line(line) {
            out.push(line.to_owned());
            index += 1;
            continue;
        }
        let Some(kind) = alert(line) else {
            out.push(line.to_owned());
            index += 1;
            continue;
        };
        index += 1;
        let mut body: Vec<&str> = Vec::new();
        while index < lines.len() && lines[index].starts_with('>') {
            let rest = &lines[index][1..];
            body.push(rest.strip_prefix(' ').unwrap_or(rest));
            index += 1;
        }
        let name = ALERTS.iter().find(|(name, _)| *name == kind).map_or("note", |(_, aside)| aside);
        let mut title = capitalize(&kind.to_ascii_lowercase());
        let first = body.first().map(|line| line.trim()).unwrap_or("");
        if first.len() > 4 && first.starts_with("**") && first.ends_with("**") {
            title = first[2..first.len() - 2].trim_end_matches(['.', ':']).to_owned();
            body.remove(0);
        }
        let content = body.join("\n");
        aside(name, &title, content.trim_matches('\n'), &mut out);
    }
    out.join("\n")
}

/// `> [!NOTE]` and the other alert kinds.
fn alert(line: &str) -> Option<&'static str> {
    let rest = line.strip_prefix('>')?.trim_start();
    let rest = rest.strip_prefix("[!")?;
    let close = rest.find(']')?;
    if !rest[close + 1..].trim().is_empty() {
        return None;
    }
    ALERTS.iter().map(|(name, _)| *name).find(|name| *name == &rest[..close])
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn mkdocs(text: &str, details: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut fences = Fences::default();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if fences.line(line) {
            out.push(line.to_owned());
            index += 1;
            continue;
        }
        let Some((marker, style, title)) = mkdocs_header(line) else {
            out.push(line.to_owned());
            index += 1;
            continue;
        };
        let title = title.unwrap_or_else(|| capitalize(style));
        index += 1;
        let mut body: Vec<&str> = Vec::new();
        while index < lines.len() {
            if let Some(rest) = lines[index].strip_prefix("    ") {
                body.push(rest);
            } else if lines[index].trim().is_empty() {
                body.push("");
            } else {
                break;
            }
            index += 1;
        }
        let content = mkdocs(body.join("\n").trim_matches('\n'), details);
        if marker.starts_with("???") {
            let open = if marker.ends_with('+') { " open" } else { "" };
            out.push(format!(r#"<details class="{details} {details}--{style}"{open}>"#));
            out.push(format!("<summary>{}</summary>", inline_title(&title)));
            out.push(String::new());
            out.push(content);
            out.push(String::new());
            out.push("</details>".to_owned());
            out.push(String::new());
        } else {
            aside(aside_kind(style), &title, &content, &mut out);
        }
    }
    out.join("\n")
}

/// Splits `!!! warning "Title"`, `??? note` or `???+ tip "Title"` into marker, style and title.
fn mkdocs_header(line: &str) -> Option<(&str, &str, Option<String>)> {
    let marker = ["???+", "???", "!!!"].into_iter().find(|marker| line.starts_with(marker))?;
    let rest = &line[marker.len()..];
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let style_end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
    if style_end == 0 {
        return None;
    }
    let style = &rest[..style_end];
    let after = &rest[style_end..];
    if after.trim().is_empty() {
        return Some((marker, style, None));
    }
    if !after.starts_with(char::is_whitespace) {
        return None;
    }
    let quoted = after.trim();
    let title = quoted.strip_prefix('"')?.strip_suffix('"')?;
    Some((marker, style, Some(title.to_owned())))
}

/// A `<summary>` title: HTML-escaped, with code spans as `<code>`.
fn inline_title(text: &str) -> String {
    let escaped = text::html_escape(&text.replace("\\\"", "\""));
    let mut out = String::with_capacity(escaped.len());
    let mut rest = escaped.as_str();
    while let Some(open) = rest.find('`') {
        match rest[open + 1..].find('`') {
            Some(close) if close > 0 => {
                out.push_str(&rest[..open]);
                out.push_str("<code>");
                out.push_str(&rest[open + 1..open + 1 + close]);
                out.push_str("</code>");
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

/// Rewrites Docusaurus `:::caution Title` blocks as Starlight's `:::caution[Title]`.
fn docusaurus(text: &str) -> String {
    if !text.contains(":::") {
        return text.to_owned();
    }
    let mut fences = Fences::default();
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        if fences.line(line) {
            out.push(line.to_owned());
            continue;
        }
        if let Some(rest) = line.strip_prefix(":::") {
            let name_end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
            let (name, after) = rest.split_at(name_end);
            if !name.is_empty() && !after.starts_with('[') && !after.starts_with('{') {
                let title = after.trim();
                let kind = aside_kind(name);
                if title.is_empty() {
                    out.push(format!(":::{kind}"));
                } else {
                    let title = title.replace('[', "\\[").replace(']', "\\]");
                    out.push(format!(":::{kind}[{title}]"));
                }
                continue;
            }
            if !name.is_empty() && name != aside_kind(name) && after.starts_with('[') {
                out.push(format!(":::{}{after}", aside_kind(name)));
                continue;
            }
        }
        out.push(line.to_owned());
    }
    out.join("\n")
}

/// How heading anchors are made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorStyle {
    /// Explicit `{#id}` anchors (`_1` for repeats); the `#` title becomes a `<span id>`.
    Starlight,
    /// Headings left alone, with GitHub's slugs as anchors (`-1` for repeats).
    Github,
}

/// What [`anchor_headings`] found.
#[derive(Debug, Clone, Default)]
pub struct Headings {
    /// The text of the first `#` heading, without an explicit `{#id}`.
    pub title: Option<String>,
    /// Every anchor, in page order.
    pub anchors: Vec<String>,
    /// Line index to the anchor its heading got.
    pub by_line: Vec<(usize, String)>,
}

/// Gives every heading outside code blocks its anchor, rewriting the lines for Starlight.
pub fn anchor_headings(lines: &mut [String], style: AnchorStyle) -> Headings {
    let mut found = Headings::default();
    let mut used: Vec<String> = Vec::new();
    let mut fences = Fences::default();
    for (index, line) in lines.iter_mut().enumerate() {
        if fences.line(line) {
            continue;
        }
        let hashes = line.bytes().take_while(|&b| b == b'#').count();
        if !(1..=6).contains(&hashes) || line.as_bytes().get(hashes) != Some(&b' ') {
            continue;
        }
        let rest = &line[hashes + 1..];
        let (label, explicit) = split_explicit_id(rest);
        if hashes == 1 && found.title.is_none() {
            let title = label.trim().to_owned();
            let id = match style {
                AnchorStyle::Starlight => text::heading_slug(&title),
                AnchorStyle::Github => text::github_slug(&title),
            };
            if style == AnchorStyle::Starlight {
                *line = format!(r#"<span id="{id}"></span>"#);
            }
            used.push(id.clone());
            found.anchors.push(id.clone());
            found.by_line.push((index, id));
            found.title = Some(title);
            continue;
        }
        if hashes == 1 && style == AnchorStyle::Starlight {
            continue;
        }
        let label = label.trim_end();
        if label.trim().is_empty() {
            continue;
        }
        let base = match (style, explicit) {
            (AnchorStyle::Starlight, Some(id)) => id.to_owned(),
            (AnchorStyle::Starlight, None) => text::heading_slug(label),
            (AnchorStyle::Github, _) => text::github_slug(label),
        };
        let mut candidate = base.clone();
        let mut suffix = 1;
        while used.contains(&candidate) {
            candidate = match style {
                AnchorStyle::Starlight => format!("{base}_{suffix}"),
                AnchorStyle::Github => format!("{base}-{suffix}"),
            };
            suffix += 1;
        }
        used.push(candidate.clone());
        if style == AnchorStyle::Starlight {
            *line = format!("{} {label} {{#{candidate}}}", "#".repeat(hashes));
        }
        found.anchors.push(candidate.clone());
        found.by_line.push((index, candidate));
    }
    found
}

/// A heading's text and its explicit `{#id}`, if it ends with one.
fn split_explicit_id(rest: &str) -> (&str, Option<&str>) {
    let trimmed = rest.trim_end();
    if let Some(body) = trimmed.strip_suffix('}')
        && let Some(open) = body.rfind('{')
    {
        let inner = body[open + 1..].trim();
        if let Some(id) = inner.strip_prefix('#') {
            let id = id.trim();
            if !id.is_empty() && id.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-') {
                return (body[..open].trim_end(), Some(id));
            }
        }
    }
    (rest, None)
}

/// Rewrites inline link destinations outside code blocks.
/// `rewrite` gets the destination and line index, and returns a new one or `None` to keep it.
pub fn rewrite_links(lines: &mut [String], rewrite: &mut dyn FnMut(&str, usize) -> Option<String>) {
    let mut fences = Fences::default();
    for (index, line) in lines.iter_mut().enumerate() {
        if fences.line(line) || !line.contains("](") {
            continue;
        }
        let links = md::inline_links(line);
        if links.is_empty() {
            continue;
        }
        let mut out = String::with_capacity(line.len() + 16);
        let mut copied = 0;
        for link in links {
            let dest = &line[link.dest.clone()];
            if let Some(new) = rewrite(dest, index) {
                out.push_str(&line[copied..link.dest.start]);
                out.push_str(&new);
                copied = link.dest.end;
            }
        }
        out.push_str(&line[copied..]);
        *line = out;
    }
}

/// Code-span pipes in table rows, outside code blocks (see [`md::escape_table_pipes`]).
pub fn table_pipes(lines: &mut [String]) {
    let mut fences = Fences::default();
    for line in lines.iter_mut() {
        if fences.line(line) {
            continue;
        }
        if line.trim_start().starts_with('|') {
            *line = md::escape_table_pipes(line);
        }
    }
}

/// Raw HTML `id` attributes outside code blocks (see [`md::html_ids`]).
pub fn html_ids(lines: &[String]) -> Vec<String> {
    let mut fences = Fences::default();
    let mut out = Vec::new();
    for line in lines {
        if fences.line(line) {
            continue;
        }
        out.extend(md::html_ids(line));
    }
    out
}

/// Prose `\|` in code spans becomes `|`, outside code blocks.
pub fn unescape_code_pipes(text: &str) -> String {
    if !text.contains("\\|") {
        return text.to_owned();
    }
    let mut fences = Fences::default();
    let mut out: Vec<String> = Vec::new();
    for line in text.split('\n') {
        if fences.line(line) {
            out.push(line.to_owned());
        } else {
            out.push(md::unescape_code_pipes(line));
        }
    }
    out.join("\n")
}

/// Converts MkDocs notes and `:::` blocks into GitHub alerts, collapsible notes into `<details>`.
pub fn github_admonitions(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut fences = Fences::default();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if fences.line(line) {
            out.push(line.to_owned());
            index += 1;
            continue;
        }
        if let Some((kind, title)) = colon_header(line) {
            index += 1;
            let mut body: Vec<&str> = Vec::new();
            while index < lines.len() && lines[index].trim() != ":::" {
                body.push(lines[index]);
                index += 1;
            }
            index += 1;
            github_alert(aside_kind(kind), title.as_deref(), &body.join("\n"), &mut out);
            continue;
        }
        let Some((marker, style, title)) = mkdocs_header(line) else {
            out.push(line.to_owned());
            index += 1;
            continue;
        };
        index += 1;
        let mut body: Vec<&str> = Vec::new();
        while index < lines.len() {
            if let Some(rest) = lines[index].strip_prefix("    ") {
                body.push(rest);
            } else if lines[index].trim().is_empty() {
                body.push("");
            } else {
                break;
            }
            index += 1;
        }
        let content = github_admonitions(body.join("\n").trim_matches('\n'));
        if marker.starts_with("???") {
            let open = if marker.ends_with('+') { " open" } else { "" };
            let title = title.unwrap_or_else(|| capitalize(style));
            out.push(format!("<details{open}>"));
            out.push(format!("<summary>{}</summary>", inline_title(&title)));
            out.push(String::new());
            out.push(content);
            out.push(String::new());
            out.push("</details>".to_owned());
            out.push(String::new());
        } else {
            github_alert(aside_kind(style), title.as_deref(), &content, &mut out);
        }
    }
    out.join("\n")
}

/// `:::caution Title`, `:::caution[Title]` or `:::note`: the kind and the title.
fn colon_header(line: &str) -> Option<(&str, Option<String>)> {
    let rest = line.strip_prefix(":::")?;
    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    let (kind, after) = rest.split_at(end);
    let title = match after.trim() {
        "" => None,
        bracketed if bracketed.starts_with('[') && bracketed.ends_with(']') => {
            Some(bracketed[1..bracketed.len() - 1].replace("\\[", "[").replace("\\]", "]"))
        }
        plain => Some(plain.to_owned()),
    };
    Some((kind, title))
}

/// A GitHub alert of the aside kind `kind`.
fn github_alert(kind: &str, title: Option<&str>, body: &str, out: &mut Vec<String>) {
    let name = match kind {
        "tip" => "TIP",
        "caution" => "WARNING",
        "danger" => "CAUTION",
        _ => "NOTE",
    };
    out.push(format!("> [!{name}]"));
    if let Some(title) = title.map(|title| title.replace("\\\"", "\""))
        && !title.eq_ignore_ascii_case(name)
        && !title.eq_ignore_ascii_case(kind)
    {
        out.push(format!("> **{title}**"));
    }
    for line in body.trim_matches('\n').split('\n') {
        if line.is_empty() {
            out.push(">".to_owned());
        } else {
            out.push(format!("> {line}"));
        }
    }
    out.push(String::new());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admonitions_for_github() {
        let text = "!!! warning \"Mind the gap\"\n    Body `x`.\n\n    More.\nAfter\n:::tip\nShort.\n:::\n??? note\n    Hidden.";
        assert_eq!(
            github_admonitions(text),
            "> [!WARNING]\n> **Mind the gap**\n> Body `x`.\n>\n> More.\n\nAfter\n> [!TIP]\n> Short.\n\n\
             <details>\n<summary>Note</summary>\n\nHidden.\n\n</details>\n"
        );
        let kept = "> [!NOTE]\n> Already GitHub.\n```\n!!! note\n```";
        assert_eq!(github_admonitions(kept), kept);
    }

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    #[test]
    fn github_alerts_become_asides() {
        let text = "Intro\n\n> [!WARNING]\n> **Dot for definitions.**\n> `net.Hit.Fire(x)`, never `:`.\n\nAfter";
        assert_eq!(
            admonitions(text, "x-details"),
            "Intro\n\n:::caution[Dot for definitions]\n`net.Hit.Fire(x)`, never `:`.\n:::\n\n\nAfter"
        );
        let plain = "> [!NOTE]\n> Plain [link] here.";
        assert_eq!(admonitions(plain, "d"), ":::note[Note]\nPlain [link] here.\n:::");
    }

    #[test]
    fn mkdocs_notes_become_asides_and_details() {
        let text = "!!! warning \"Mind the [gap]\"\n    Body line.\n\n    Second.\n\nAfter\n\n??? note \"Why `Pow` wins\"\n    Detail.\n";
        assert_eq!(
            admonitions(text, "scribe-details"),
            ":::caution[Mind the \\[gap\\]]\nBody line.\n\nSecond.\n:::\n\nAfter\n\n\
             <details class=\"scribe-details scribe-details--note\">\n<summary>Why <code>Pow</code> wins</summary>\n\nDetail.\n\n</details>\n"
        );
    }

    #[test]
    fn code_blocks_are_left_alone() {
        let text = "```md\n> [!NOTE]\n!!! note\n    x\n```";
        assert_eq!(admonitions(text, "d"), text);
    }

    #[test]
    fn docusaurus_blocks() {
        assert_eq!(admonitions(":::caution Careful now\nBody\n:::", "d"), ":::caution[Careful now]\nBody\n:::");
        assert_eq!(admonitions(":::info\nBody\n:::", "d"), ":::note\nBody\n:::");
        assert_eq!(admonitions(":::tip[Kept]\nBody\n:::", "d"), ":::tip[Kept]\nBody\n:::");
    }

    #[test]
    fn starlight_headings() {
        let mut page = lines("# Server\n\nIntro\n\n## Lifecycle\n\n### .Lifecycle {#lifecycle}\n\n```\n## not\n```\n## Old {#kept-id}\n## Lifecycle");
        let found = anchor_headings(&mut page, AnchorStyle::Starlight);
        assert_eq!(found.title.as_deref(), Some("Server"));
        assert_eq!(found.anchors, ["server", "lifecycle", "lifecycle_1", "kept-id", "lifecycle_2"]);
        assert_eq!(page[0], r#"<span id="server"></span>"#);
        assert_eq!(page[4], "## Lifecycle {#lifecycle}");
        assert_eq!(page[6], "### .Lifecycle {#lifecycle_1}");
        assert_eq!(page[9], "## not");
        assert_eq!(page[11], "## Old {#kept-id}");
    }

    #[test]
    fn github_headings() {
        let mut page = lines("# `Server`\n\n## Lifecycle\n\n## Lifecycle");
        let found = anchor_headings(&mut page, AnchorStyle::Github);
        assert_eq!(found.anchors, ["server", "lifecycle", "lifecycle-1"]);
        assert_eq!(page[0], "# `Server`");
    }

    #[test]
    fn links_are_rewritten_outside_code() {
        let mut page = lines("See [a](x.md) and `[b](y.md)`.\n```\n[c](z.md)\n```");
        rewrite_links(&mut page, &mut |dest, _| Some(format!("<{dest}>")));
        assert_eq!(page[0], "See [a](<x.md>) and `[b](y.md)`.");
        assert_eq!(page[2], "[c](z.md)");
    }

    #[test]
    fn frontmatter() {
        assert_eq!(strip_frontmatter("---\ntitle: x\n---\n# T\n"), "# T\n");
        assert_eq!(strip_frontmatter("# T\n---\n"), "# T\n---\n");
    }

    #[test]
    fn hidden_lines_are_left_out_of_luau_blocks() {
        let text = "Text\n--# not code\n\n```lua\n--# local Shop = require(script.Shop)\n--#\n\nlocal a = 1\n\n\
                    --# local b = 2\n\nprint(a)\n--#region kept\n\t--# Mount(Shop)\n\n```\n\n\
                    ~~~~Luau title=\"x\"\n  --# hidden\n  local c = 3\n~~~~\n\n```toml\n--# kept\n```\n\n\
                    ```lua\nlocal d = 4\n\n\nprint(d)\n```\n\n```lua\n--#\n";
        assert_eq!(
            drop_hidden_lines(text),
            "Text\n--# not code\n\n```lua\nlocal a = 1\n\nprint(a)\n--#region kept\n```\n\n\
             ~~~~Luau title=\"x\"\n  local c = 3\n~~~~\n\n```toml\n--# kept\n```\n\n\
             ```lua\nlocal d = 4\n\n\nprint(d)\n```\n\n```lua"
        );
        let plain = "# T\n\n```lua\nlocal a = 1\n\n\nprint(a)\n```\n";
        assert_eq!(drop_hidden_lines(plain), plain);
    }
}
