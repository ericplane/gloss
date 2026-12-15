//! Markdown to HTML: pulldown-cmark, with asides, highlighted code, heading anchors, and the
//! headings and text that the table of contents and search use.

use std::collections::BTreeMap;
use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd, html};

use crate::md::Fences;
use crate::site::{MEDIA_FOLDER, SIGNATURE_MARK};
use crate::text;

/// How many characters of text a search excerpt keeps.
const EXCERPT: usize = 160;

/// A heading with an anchor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Heading {
    pub level: u8,
    pub id: String,
    /// The heading as plain text.
    pub text: String,
    /// The start of the text below it, for search.
    pub excerpt: String,
    /// Whether it heads an API member.
    pub member: bool,
}

/// A page body as HTML.
#[derive(Debug, Clone, Default)]
pub(crate) struct Rendered {
    pub html: String,
    pub headings: Vec<Heading>,
    /// The start of the text before the first heading.
    pub intro: String,
    /// The destinations of images, and of links into the media folder, for copying their files
    /// into the site.
    pub images: Vec<String>,
}

/// The type links of a marked signature block, from its code, the text before its types and the
/// page's own type name: each range of the code and its destination.
pub(crate) type SignatureLinks<'a> = dyn Fn(&str, &str, &str) -> Vec<(Range<usize>, String)> + 'a;

/// What a page's Markdown needs from the rest of the site.
pub(crate) struct Context<'a> {
    pub signature_links: &'a SignatureLinks<'a>,
    /// Member headings by anchor, with the member's source link.
    pub members: &'a BTreeMap<String, Option<String>>,
}

/// The Markdown options of the site: CommonMark with GFM tables, task lists, strikethrough
/// and footnotes, and `{#id}` heading attributes.
fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_HEADING_ATTRIBUTES
}

/// Renders a page body.
pub(crate) fn render(markdown: &str, context: &Context) -> Rendered {
    let markdown = asides(markdown);
    let events: Vec<Event> = Parser::new_ext(&markdown, options()).collect();
    let mut out: Vec<Event> = Vec::with_capacity(events.len() + 16);
    let mut footnotes: Vec<Event> = Vec::new();
    let mut rendered = Rendered::default();
    let mut section = String::new();
    let mut i = 0;
    while i < events.len() {
        match &events[i] {
            Event::Start(Tag::Heading { level, id, .. }) => {
                let end = closing(&events, i);
                let inner = &events[i + 1..end];
                let Some(id) = id else {
                    out.extend(events[i..=end].iter().cloned());
                    i = end + 1;
                    continue;
                };
                finish_section(&mut rendered, &mut section);
                let level = *level as u8;
                let id = id.to_string();
                let label = plain(inner);
                let member = context.members.get(&id);
                let escaped = text::html_escape(&id);
                if member.is_some() {
                    out.push(Event::Html(CowStr::from("<div class=\"member-head\">")));
                }
                let class = if member.is_some() { " class=\"member\"" } else { "" };
                out.push(Event::Html(CowStr::from(format!("<h{level} id=\"{escaped}\"{class}>"))));
                out.extend(inner.iter().cloned());
                out.push(Event::Html(CowStr::from(format!(
                    "<a class=\"anchor\" href=\"#{escaped}\" aria-label=\"Link to {}\"></a></h{level}>",
                    text::html_escape(&label)
                ))));
                if let Some(source) = member {
                    if let Some(source) = source {
                        out.push(Event::Html(CowStr::from(format!(
                            "<a class=\"source-link\" href=\"{}\" title=\"View the source\">Source</a>",
                            text::html_escape(source)
                        ))));
                    }
                    out.push(Event::Html(CowStr::from("</div>")));
                }
                out.push(Event::Html(CowStr::from("\n")));
                rendered.headings.push(Heading { level, id, text: label, excerpt: String::new(), member: member.is_some() });
                i = end + 1;
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let end = closing(&events, i);
                let mut code = String::new();
                for event in &events[i + 1..end] {
                    if let Event::Text(text) = event {
                        code.push_str(text);
                    }
                }
                let info = match kind {
                    CodeBlockKind::Fenced(info) => info.as_ref(),
                    CodeBlockKind::Indented => "",
                };
                out.push(Event::Html(CowStr::from(code_block(info, &code, context))));
                i = end + 1;
            }
            Event::Start(Tag::FootnoteDefinition(_)) => {
                let end = closing(&events, i);
                footnotes.extend(events[i..=end].iter().cloned());
                i = end + 1;
            }
            Event::Start(Tag::Paragraph) => {
                let end = closing(&events, i);
                if only_anchors(&events[i + 1..end]) {
                    // A line of `<span id>` anchors marks a place; it is no paragraph.
                    out.extend(events[i + 1..end].iter().cloned());
                    i = end + 1;
                    continue;
                }
                out.push(events[i].clone());
                i += 1;
            }
            Event::Start(Tag::Table(_)) => {
                out.push(Event::Html(CowStr::from("<div class=\"table-wrap\">")));
                out.push(events[i].clone());
                i += 1;
            }
            Event::End(TagEnd::Table) => {
                out.push(events[i].clone());
                out.push(Event::Html(CowStr::from("</div>\n")));
                i += 1;
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                rendered.images.push(dest_url.to_string());
                out.push(events[i].clone());
                i += 1;
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                if dest_url.contains(MEDIA_FOLDER) {
                    rendered.images.push(dest_url.to_string());
                }
                out.push(events[i].clone());
                i += 1;
            }
            Event::Text(text) | Event::Code(text) => {
                if section.len() < EXCERPT * 2 {
                    section.push_str(text);
                }
                out.push(events[i].clone());
                i += 1;
            }
            event => {
                if matches!(
                    event,
                    Event::SoftBreak
                        | Event::HardBreak
                        | Event::End(TagEnd::Paragraph | TagEnd::Item | TagEnd::TableCell | TagEnd::HtmlBlock)
                ) {
                    section.push(' ');
                }
                out.push(event.clone());
                i += 1;
            }
        }
    }
    finish_section(&mut rendered, &mut section);
    if !footnotes.is_empty() {
        out.push(Event::Html(CowStr::from("<section class=\"footnotes\" aria-label=\"Footnotes\">\n")));
        out.extend(footnotes);
        out.push(Event::Html(CowStr::from("</section>\n")));
    }
    html::push_html(&mut rendered.html, out.into_iter());
    rendered
}

/// Markdown as HTML, with nothing from the site: the footer.
pub(crate) fn block(markdown: &str) -> String {
    let mut out = String::new();
    html::push_html(&mut out, Parser::new_ext(markdown, options()));
    out
}

/// Inline Markdown as HTML, without a paragraph around it.
pub(crate) fn inline(markdown: &str) -> String {
    let mut out = String::new();
    html::push_html(&mut out, Parser::new_ext(markdown, options()));
    let trimmed = out.trim_end();
    let inner = trimmed.strip_prefix("<p>").and_then(|rest| rest.strip_suffix("</p>"));
    inner.unwrap_or(trimmed).to_owned()
}

/// Gives the text gathered since the last heading to that heading, or to the intro.
fn finish_section(rendered: &mut Rendered, section: &mut String) {
    let excerpt = excerpt(section);
    section.clear();
    match rendered.headings.last_mut() {
        Some(heading) => heading.excerpt = excerpt,
        None => rendered.intro = excerpt,
    }
}

/// The first [`EXCERPT`] characters of text, cut at a word.
fn excerpt(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= EXCERPT {
        return flat;
    }
    let cut: String = flat.chars().take(EXCERPT).collect();
    let cut = match cut.rfind(' ') {
        Some(space) if space > EXCERPT / 2 => &cut[..space],
        _ => cut.as_str(),
    };
    format!("{}…", cut.trim_end_matches([',', ';', ':', '.']))
}

/// The index of the event that closes the one at `start`.
fn closing(events: &[Event], start: usize) -> usize {
    let mut depth = 0usize;
    for (index, event) in events.iter().enumerate().skip(start) {
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    return index;
                }
            }
            _ => {}
        }
    }
    events.len() - 1
}

/// A heading's text.
fn plain(events: &[Event]) -> String {
    let mut out = String::new();
    for event in events {
        if let Event::Text(text) | Event::Code(text) = event {
            out.push_str(text);
        }
    }
    out.trim().to_owned()
}

/// Whether a paragraph holds only empty `<span id>` or `<a id>` anchors.
fn only_anchors(events: &[Event]) -> bool {
    let mut any = false;
    for event in events {
        match event {
            Event::InlineHtml(html) => {
                let html = html.trim();
                if html.starts_with("<span ") || html.starts_with("<a ") {
                    any = true;
                } else if html != "</span>" && html != "</a>" {
                    return false;
                }
            }
            Event::Text(text) if text.trim().is_empty() => {}
            Event::SoftBreak => {}
            _ => return false,
        }
    }
    any
}

/// A code block: highlighted, with its title as a caption; a marked signature block gets its
/// type names linked.
fn code_block(info: &str, code: &str, context: &Context) -> String {
    let info = info.trim();
    let (lang, meta) = match info.find(char::is_whitespace) {
        Some(at) => (&info[..at], info[at..].trim()),
        None => (info, ""),
    };
    // `lua{1,3}` and `lua,ignore` name the language before the punctuation.
    let lang = lang.split(['{', ',']).next().unwrap_or("");
    let code = code.strip_suffix('\n').unwrap_or(code);
    let highlighted = match lang {
        "" => text::html_escape_text(code),
        _ => gloss_highlight::highlight(lang, code).unwrap_or_else(|| text::html_escape_text(code)),
    };
    let lang_attr = if lang.is_empty() { String::new() } else { format!(" data-lang=\"{}\"", text::html_escape(lang)) };
    if meta.split_whitespace().next() == Some(SIGNATURE_MARK) {
        let head = meta_value(meta, "head").unwrap_or_default();
        let own = meta_value(meta, "own").unwrap_or_default();
        let links = (context.signature_links)(code, &head, &own);
        let linked = link_ranges(&highlighted, &links);
        return format!("<div class=\"code-block signature\"><pre{lang_attr}><code>{linked}</code></pre></div>\n");
    }
    let title = meta_value(meta, "title")
        .map(|title| format!("<div class=\"code-title\">{}</div>", text::html_escape(&title)))
        .unwrap_or_default();
    format!("<div class=\"code-block\">{title}<pre{lang_attr}><code>{highlighted}</code></pre></div>\n")
}

/// The value of `key="value"` in a code block's meta string.
fn meta_value(meta: &str, key: &str) -> Option<String> {
    let mut rest = meta;
    while let Some(at) = rest.find(&format!("{key}=")) {
        let before_ok = at == 0 || rest.as_bytes()[at - 1].is_ascii_whitespace();
        let after = &rest[at + key.len() + 1..];
        if before_ok {
            let quote = after.chars().next()?;
            if quote == '"' || quote == '\'' {
                let end = after[1..].find(quote)?;
                return Some(after[1..1 + end].to_owned());
            }
            let end = after.find(char::is_whitespace).unwrap_or(after.len());
            return Some(after[..end].to_owned());
        }
        rest = after;
    }
    None
}

/// Wraps ranges of the text of escaped, highlighted HTML in links. A range that a tag splits is
/// left alone.
pub(crate) fn link_ranges(html: &str, links: &[(Range<usize>, String)]) -> String {
    if links.is_empty() {
        return html.to_owned();
    }
    // Where tags sit, in text positions.
    let mut breaks = Vec::new();
    walk(html, &mut |text_at, piece| {
        if piece.starts_with('<') {
            breaks.push(text_at);
        }
    });
    let mut links: Vec<&(Range<usize>, String)> = links
        .iter()
        .filter(|(range, _)| range.start < range.end && !breaks.iter().any(|&at| at > range.start && at < range.end))
        .collect();
    links.sort_by_key(|(range, _)| range.start);
    let mut out = String::with_capacity(html.len() + links.len() * 48);
    let mut next = 0;
    let mut open: Option<usize> = None;
    walk(html, &mut |text_at, piece| {
        if let Some(end) = open
            && text_at == end
        {
            out.push_str("</a>");
            open = None;
        }
        if !piece.starts_with('<') {
            while next < links.len() && links[next].0.start < text_at {
                next += 1;
            }
            if open.is_none()
                && let Some((range, href)) = links.get(next)
                && range.start == text_at
            {
                out.push_str(&format!("<a href=\"{}\">", text::html_escape(href)));
                open = Some(range.end);
                next += 1;
            }
        }
        out.push_str(piece);
    });
    if open.is_some() {
        out.push_str("</a>");
    }
    out
}

/// Calls `f` with each tag, entity or character of escaped HTML and the position in the text
/// it stands at; a tag stands at the position of the text after it.
fn walk(html: &str, f: &mut dyn FnMut(usize, &str)) {
    let mut text_at = 0;
    let mut i = 0;
    while i < html.len() {
        let rest = &html[i..];
        if rest.starts_with('<') {
            let end = rest.find('>').map_or(rest.len(), |at| at + 1);
            f(text_at, &rest[..end]);
            i += end;
            continue;
        }
        if rest.starts_with('&')
            && let Some(end) = rest.find(';').filter(|&end| end <= 10)
        {
            let decoded = text::html_unescape(&rest[..=end]);
            f(text_at, &rest[..=end]);
            text_at += decoded.len().max(1);
            i += end + 1;
            continue;
        }
        let c = rest.chars().next().unwrap_or(' ');
        f(text_at, &rest[..c.len_utf8()]);
        text_at += c.len_utf8();
        i += c.len_utf8();
    }
    f(text_at, "");
}

/// The aside kinds and their labels.
const ASIDES: [(&str, &str); 4] = [("note", "Note"), ("tip", "Tip"), ("caution", "Caution"), ("danger", "Danger")];

/// `:::note[Title]` blocks as HTML asides, outside code blocks.
fn asides(markdown: &str) -> String {
    if !markdown.contains(":::") {
        return markdown.to_owned();
    }
    let mut fences = Fences::default();
    let mut out = String::with_capacity(markdown.len() + 256);
    let mut depth = 0usize;
    for line in markdown.split('\n') {
        if fences.line(line) {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        let trimmed = line.trim_end();
        if let Some((kind, label, title)) = aside_open(trimmed) {
            depth += 1;
            let title = match title {
                Some(title) if !title.trim().is_empty() => inline(&title),
                _ => label.to_owned(),
            };
            out.push_str(&format!(
                "<aside class=\"aside aside-{kind}\" aria-label=\"{label}\"><p class=\"aside-title\">{}{title}</p>\n\n",
                icon(kind)
            ));
            continue;
        }
        if trimmed == ":::" && depth > 0 {
            depth -= 1;
            out.push_str("\n</aside>\n\n");
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    for _ in 0..depth {
        out.push_str("\n</aside>\n");
    }
    out
}

/// `:::kind` or `:::kind[Title]`: the kind, its label and the title.
fn aside_open(line: &str) -> Option<(&'static str, &'static str, Option<String>)> {
    let rest = line.strip_prefix(":::")?;
    let end = rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len());
    let (kind, label) = ASIDES.iter().find(|(kind, _)| *kind == &rest[..end])?;
    let after = &rest[end..];
    let title = match after {
        "" => None,
        bracketed if bracketed.starts_with('[') && bracketed.ends_with(']') => Some(bracketed[1..bracketed.len() - 1].to_owned()),
        _ => return None,
    };
    Some((kind, label, title))
}

/// A small icon for an aside's title.
fn icon(kind: &str) -> &'static str {
    match kind {
        "tip" => {
            r#"<svg class="aside-icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M9 18h6M10 22h4M12 2a7 7 0 0 0-4 12.7V17h8v-2.3A7 7 0 0 0 12 2Z"/></svg>"#
        }
        "caution" => {
            r#"<svg class="aside-icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0ZM12 9v4M12 17h.01"/></svg>"#
        }
        "danger" => {
            r#"<svg class="aside-icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M7.9 2h8.2L22 7.9v8.2L16.1 22H7.9L2 16.1V7.9L7.9 2ZM12 8v4M12 16h.01"/></svg>"#
        }
        _ => {
            r#"<svg class="aside-icon" viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="10"/><path d="M12 16v-4M12 8h.01"/></svg>"#
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str, _: &str, _: &str) -> Vec<(Range<usize>, String)> {
        Vec::new()
    }

    fn page(markdown: &str) -> Rendered {
        let members = BTreeMap::new();
        render(markdown, &Context { signature_links: &none, members: &members })
    }

    #[test]
    fn headings_get_anchors_and_excerpts() {
        let out = page("Intro text.\n\n## Install {#install}\n\nRun `it`.\n\n### Deep {#deep}\n\nMore.\n\n## No id\n");
        assert!(out.html.contains("<h2 id=\"install\">Install<a class=\"anchor\" href=\"#install\" aria-label=\"Link to Install\"></a></h2>"), "{}", out.html);
        assert_eq!(out.intro, "Intro text.");
        let found: Vec<(u8, &str, &str)> = out.headings.iter().map(|h| (h.level, h.id.as_str(), h.excerpt.as_str())).collect();
        assert_eq!(found, [(2, "install", "Run it."), (3, "deep", "More.")]);
    }

    #[test]
    fn asides_become_html() {
        let out = page(":::caution[Mind `x`]\nBody **bold**.\n:::\n\n```md\n:::note\n```\n");
        assert!(out.html.contains("<aside class=\"aside aside-caution\" aria-label=\"Caution\"><p class=\"aside-title\">"), "{}", out.html);
        assert!(out.html.contains("Mind <code>x</code></p>"), "{}", out.html);
        assert!(out.html.contains("<p>Body <strong>bold</strong>.</p>\n</aside>"), "{}", out.html);
        assert!(out.html.contains(":::note"), "code is left alone: {}", out.html);
    }

    #[test]
    fn code_blocks_keep_their_text_and_title() {
        let out = page("```lua title=\"init.lua\" {1}\nlocal x = 1 < 2\n```\n\n    indented\n");
        assert!(out.html.contains("<div class=\"code-title\">init.lua</div>"), "{}", out.html);
        assert!(out.html.contains("local x = 1 &lt; 2") || out.html.contains("hl-"), "{}", out.html);
        assert!(out.html.contains("<pre><code>indented</code></pre>"), "{}", out.html);
    }

    #[test]
    fn anchor_lines_are_not_paragraphs() {
        let out = page("<span id=\"install\"></span>\n\nText.\n");
        assert!(out.html.starts_with("<span id=\"install\"></span>"), "{}", out.html);
    }

    #[test]
    fn footnotes_go_last_and_tables_scroll() {
        let out = page("A[^1] b.\n\n[^1]: The note.\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n");
        let table = out.html.find("<div class=\"table-wrap\"><table>").expect("wrapped table");
        let notes = out.html.find("<section class=\"footnotes\"").expect("footnotes");
        assert!(table < notes, "{}", out.html);
    }

    #[test]
    fn links_go_inside_highlight_spans() {
        let html = "f(a: <span class=\"hl-type\">Player</span>, b: Info&lt;T&gt;): Info";
        let links = vec![(5..11, "../types/#player".to_owned()), (16..20, "#info".to_owned()), (26..30, "#info".to_owned())];
        assert_eq!(
            link_ranges(html, &links),
            "f(a: <span class=\"hl-type\"><a href=\"../types/#player\">Player</a></span>, b: <a href=\"#info\">Info</a>&lt;T&gt;): <a href=\"#info\">Info</a>"
        );
        // A range a tag splits is left alone.
        assert_eq!(link_ranges("<b>ab</b>cd", &[(1..3, "#x".to_owned())]), "<b>ab</b>cd");
    }

    #[test]
    fn meta_values() {
        assert_eq!(meta_value(r#"wrap title="a b.lua""#, "title").as_deref(), Some("a b.lua"));
        assert_eq!(meta_value(r#"subtitle="x" title='y'"#, "title").as_deref(), Some("y"));
        assert_eq!(meta_value("wrap", "title"), None);
    }
}
