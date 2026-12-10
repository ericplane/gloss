//! The pesde target: a package's `docs` folder, which the pesde registry shows.
//!
//! Pages are the Markdown target's, with sidebar front matter and `_category_.json` files.

use std::collections::{BTreeMap, BTreeSet};

use gloss_model::PackageModel;

use crate::config::{PesdeConfig, StarlightConfig};
use crate::md::{self, Fences};
use crate::site::{Builder, Entry, PageKind, Style, output_folder, select, short_name};
use crate::{OutFile, Output, PageFact, Sources, text};

/// Builds each selected package's docs folder, following the Starlight `site` config if any.
pub fn pesde(
    config: &PesdeConfig,
    site: Option<&StarlightConfig>,
    models: &[&PackageModel],
    sources: &Sources,
) -> Result<Output, String> {
    let dir = output_folder(&config.dir, "[output.pesde] dir")?;
    let selected = select(models, &config.packages)?;
    let guides = Guides::new(config, sources)?;
    let mut output = Output::default();
    for model in &selected {
        let root = if selected.len() > 1 { format!("{dir}/{}", short_name(&model.name)) } else { dir.clone() };
        package(config, site, model, sources, &guides, &root, &mut output)?;
    }
    output.files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(output)
}

/// The guides the config names, by source path.
struct Guides {
    /// The guide written as `intro.md`.
    intro: Option<String>,
    /// The other guides, with their paths in the docs folder, in sidebar order.
    listed: Vec<(String, String)>,
}

impl Guides {
    fn new(config: &PesdeConfig, sources: &Sources) -> Result<Guides, String> {
        let mut guides = Guides { intro: None, listed: Vec::new() };
        if config.guides.is_empty() && config.intro.is_none() {
            return Ok(guides);
        }
        let Some(folder) = sources.guides.as_deref() else {
            return Err(
                "[output.pesde] guides and intro name guides below [docs] guides, which gloss.toml does not set".to_owned()
            );
        };
        let folder = folder.trim_start_matches("./").trim_end_matches('/');
        let find = |written: &str, what: &str| -> Result<(String, String), String> {
            let path = written.trim().replace('\\', "/");
            let path = path.trim_start_matches("./");
            let path = if path.ends_with(".md") { path.to_owned() } else { format!("{path}.md") };
            let source = format!("{folder}/{path}");
            if path.split('/').any(|part| part == ".." || part.is_empty()) || !sources.texts.contains_key(&source) {
                return Err(format!(
                    "[output.pesde] {what}: there is no guide `{written}` ({source})\n  \
                     help: name guides by their path below {folder}, such as \"getting-started.md\""
                ));
            }
            Ok((source, path))
        };
        if let Some(intro) = &config.intro {
            guides.intro = Some(find(intro, "intro")?.0);
        }
        let mut seen = BTreeSet::new();
        for written in &config.guides {
            let (source, path) = find(written, "guides")?;
            if guides.intro.as_ref() == Some(&source) || !seen.insert(source.clone()) {
                continue;
            }
            if guides.intro.is_none() && path == "intro.md" {
                guides.intro = Some(source);
                continue;
            }
            guides.listed.push((source, path));
        }
        Ok(guides)
    }
}

/// One package's docs folder, at `root`.
fn package(
    config: &PesdeConfig,
    site: Option<&StarlightConfig>,
    model: &PackageModel,
    sources: &Sources,
    guides: &Guides,
    root: &str,
    output: &mut Output,
) -> Result<(), String> {
    let mut builder = Builder::new(Style::Pesde, &[model], "api");
    builder.guides = sources.guides.clone();
    builder.source_url = config.source_url.clone().or_else(|| site.and_then(|site| site.source_url.clone()));
    builder.add_api_pages(&|path| format!("{root}/{path}"))?;

    // Every guide is a page so links to it resolve; only the listed ones are written.
    let mut written: BTreeMap<&str, String> = BTreeMap::new();
    if let Some(intro) = &guides.intro {
        written.insert(intro, format!("{root}/intro.md"));
    }
    for (source, path) in &guides.listed {
        written.insert(source, format!("{root}/{path}"));
    }
    let pages = site.map(|site| site.pages.clone()).unwrap_or_default();
    builder.add_source_pages(&pages, sources, &[], false, &|_, source| {
        written.get(source).cloned().unwrap_or_else(|| source.to_owned())
    })?;
    for page in &mut builder.pages {
        if page.kind == PageKind::Source && page.source.as_deref().is_some_and(|source| written.contains_key(source)) {
            page.write = true;
        }
    }

    // A section of `order` is a folder below `api/`.
    let order = site.map(|site| site.order.as_slice()).unwrap_or(&[]);
    let entries = builder.ordered(order);
    let mut sections: Vec<(String, String, bool)> = Vec::new();
    for entry in &entries {
        if let Entry::Section { label, collapsed, pages, .. } = entry {
            let folder = format!("api/{}", text::slug(label));
            for &index in pages {
                let page = &mut builder.pages[index];
                let file = page.location.rsplit('/').next().unwrap_or_default().to_owned();
                page.location = format!("{root}/{folder}/{file}");
            }
            sections.push((folder, label.clone(), *collapsed));
        }
    }

    let mut locations = BTreeSet::new();
    for page in builder.pages.iter().filter(|page| page.write) {
        if !locations.insert(page.location.clone()) {
            return Err(format!("[output.pesde]: two pages would be written to `{}`", page.location));
        }
    }

    builder.render_api(site.and_then(|site| site.types_intro.as_deref()), None);
    builder.render_sources(sources, &[]);
    builder.anchor();
    builder.collect_links(sources);
    builder.link();

    // Sidebar positions: the intro, the guides in the listed order, then the API pages.
    let mut positions = Positions::default();
    let mut files = Vec::new();
    let intro_page = guides.intro.as_ref().and_then(|intro| source_page(&builder, intro));
    let listed: Vec<usize> = guides.listed.iter().filter_map(|(source, _)| source_page(&builder, source)).collect();
    positions.take("");
    match intro_page {
        Some(index) => files.push(page_file(&builder, index, root, 1)),
        None => {
            let mut lines = intro(&builder, &listed, &entries, sources, root);
            escape_directives(&mut lines);
            files.push(OutFile { path: format!("{root}/intro.md"), content: assemble("Overview", 1, lines) });
        }
    }
    for &index in &listed {
        let folder = text::parent(relative_to(&builder.pages[index].location, root)).to_owned();
        let position = positions.take(&folder);
        files.push(page_file(&builder, index, root, position));
    }
    for entry in &entries {
        let indexes = match entry {
            Entry::Page(index) => vec![*index],
            Entry::Section { pages, .. } => pages.clone(),
        };
        for index in indexes {
            let folder = text::parent(relative_to(&builder.pages[index].location, root)).to_owned();
            let position = positions.take(&folder);
            files.push(page_file(&builder, index, root, position));
        }
    }
    for index in (0..builder.pages.len()).filter(|&index| builder.pages[index].kind == PageKind::Types) {
        let position = positions.take("api");
        files.push(page_file(&builder, index, root, position));
    }

    for (folder, position) in &positions.folders {
        let section = sections.iter().find(|(path, _, _)| path == folder);
        let label = match section {
            Some((_, label, _)) => label.clone(),
            None if folder == "api" => "API".to_owned(),
            None => title_case(folder.rsplit('/').next().unwrap_or(folder)),
        };
        let collapsed = section.is_some_and(|(_, _, collapsed)| *collapsed);
        let content = category(&label, *position, collapsed);
        files.push(OutFile { path: format!("{root}/{folder}/_category_.json"), content });
    }

    for page in builder.pages.iter().filter(|page| page.write) {
        output.pages.push(PageFact {
            page: relative_to(&page.location, root).to_owned(),
            source: page.source.clone(),
            anchors: page.anchors.clone(),
        });
    }
    output.links.append(&mut builder.links);
    output.files.extend(files);
    Ok(())
}

/// Sidebar positions, 1, 2, ... per folder, unique so the registry does not merge entries.
#[derive(Default)]
struct Positions {
    next: BTreeMap<String, usize>,
    /// Each folder below the docs root and its position in its parent.
    folders: BTreeMap<String, usize>,
}

impl Positions {
    fn take(&mut self, folder: &str) -> usize {
        if !folder.is_empty() && !self.folders.contains_key(folder) {
            let position = self.take(text::parent(folder));
            self.folders.insert(folder.to_owned(), position);
        }
        let next = self.next.entry(folder.to_owned()).or_insert(1);
        let position = *next;
        *next += 1;
        position
    }
}

/// The written page made from a source file.
fn source_page(builder: &Builder, source: &str) -> Option<usize> {
    builder
        .pages
        .iter()
        .position(|page| page.kind == PageKind::Source && page.write && page.source.as_deref() == Some(source))
}

/// A path below `root`.
fn relative_to<'a>(path: &'a str, root: &str) -> &'a str {
    path.strip_prefix(root).map_or(path, |rest| rest.trim_start_matches('/'))
}

/// A page's file: its label and position, then the body.
fn page_file(builder: &Builder, index: usize, root: &str, position: usize) -> OutFile {
    let page = &builder.pages[index];
    let label = match page.kind {
        PageKind::Api => builder.label(index),
        PageKind::Types => "Types".to_owned(),
        PageKind::Source => match &page.title {
            Some(title) => plain_label(title),
            None => {
                let file = relative_to(&page.location, root).rsplit('/').next().unwrap_or("");
                title_case(file.trim_end_matches(".md"))
            }
        },
    };
    let mut lines = page.lines.clone();
    escape_directives(&mut lines);
    OutFile { path: page.location.clone(), content: assemble(&label, position, lines) }
}

/// Front matter, then the body.
fn assemble(label: &str, position: usize, lines: Vec<String>) -> String {
    let mut out = format!("---\nlabel: {}\nsidebar_position: {position}\n---\n\n", text::json_string(label));
    out.push_str(lines.join("\n").trim());
    out.push('\n');
    out
}

/// A folder's `_category_.json`.
fn category(label: &str, position: usize, collapsed: bool) -> String {
    let mut out = format!("{{\n  \"label\": {},\n  \"position\": {position}", text::json_string(label));
    if collapsed {
        out.push_str(",\n  \"collapsed\": true");
    }
    out.push_str("\n}\n");
    out
}

/// A generated `intro.md`, the page the registry opens first, linking every other page.
fn intro(builder: &Builder, guides: &[usize], entries: &[Entry], sources: &Sources, root: &str) -> Vec<String> {
    let Some(plan) = builder.plans.first() else { return Vec::new() };
    let mut lines = vec![format!("# {}", capitalize(short_name(&plan.model.name))), String::new()];
    let root_summary = plan.model.get(&plan.model.root).and_then(|item| item.summary.as_deref());
    if let Some(description) = sources.descriptions.get(&plan.model.name).map(String::as_str).or(root_summary) {
        lines.push(description.trim().to_owned());
        lines.push(String::new());
    }
    let href = |index: usize, anchor: Option<&str>| {
        let mut href = text::relative(&builder.pages[index].location, root);
        if let Some(anchor) = anchor {
            href.push('#');
            href.push_str(anchor);
        }
        href
    };
    let link = |index: usize| format!("[{}]({})", builder.label(index), href(index, None));
    if !guides.is_empty() {
        lines.push("## Guides".to_owned());
        lines.push(String::new());
        for &index in guides {
            let page = &builder.pages[index];
            let label = page.title.as_deref().map(plain_label).unwrap_or_else(|| page.path.clone());
            lines.push(format!("- [{label}]({})", href(index, None)));
        }
        lines.push(String::new());
    }
    lines.push("## API".to_owned());
    lines.push(String::new());
    for entry in entries {
        match entry {
            Entry::Page(index) => {
                let note = builder
                    .container_docs(*index)
                    .and_then(|item| item.summary.as_deref())
                    .map(text::first_sentence)
                    .unwrap_or_default();
                let note = builder.symbols_in(&note, &href).unwrap_or(note);
                if note.is_empty() {
                    lines.push(format!("- {}", link(*index)));
                } else {
                    lines.push(format!("- {}: {note}", link(*index)));
                }
            }
            Entry::Section { label, summary, pages, .. } => {
                let links: Vec<String> = pages.iter().map(|&index| link(index)).collect();
                let lead = summary.as_ref().map(|summary| format!("{summary} ")).unwrap_or_default();
                lines.push(format!("- {label}: {lead}{}", links.join(", ")));
            }
        }
    }
    for index in (0..builder.pages.len()).filter(|&index| builder.pages[index].kind == PageKind::Types) {
        lines.push(format!("- [Types]({}): the named types the signatures use", href(index, None)));
    }
    lines
}

/// A heading as a sidebar label: entities decoded, code marks and backslash escapes dropped.
fn plain_label(title: &str) -> String {
    let title = text::html_unescape(title);
    let mut out = String::with_capacity(title.len());
    let mut chars = title.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '`' => {}
            '\\' if chars.peek().is_some_and(char::is_ascii_punctuation) => {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            }
            _ => out.push(c),
        }
    }
    out.trim().to_owned()
}

/// `my-event_log` as `My Event Log`.
fn title_case(name: &str) -> String {
    name.split(['-', '_', ' ']).filter(|word| !word.is_empty()).map(capitalize).collect::<Vec<_>>().join(" ")
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Writes `\:` for each prose `:name`, which the registry's `remark-directive` would swallow.
fn escape_directives(lines: &mut [String]) {
    let mut fences = Fences::default();
    let mut html = false;
    for line in lines.iter_mut() {
        let content = quote_content(line);
        if fences.line(content) {
            html = false;
            continue;
        }
        if content.trim().is_empty() {
            html = false;
            continue;
        }
        if html || html_block_start(content) {
            html = true;
            continue;
        }
        if let Some(escaped) = escape_line(line) {
            *line = escaped;
        }
    }
}

/// A line without its blockquote markers.
fn quote_content(line: &str) -> &str {
    let mut rest = line;
    loop {
        let trimmed = rest.trim_start_matches(' ');
        if rest.len() - trimmed.len() > 3 {
            return rest;
        }
        match trimmed.strip_prefix('>') {
            Some(after) => rest = after.strip_prefix(' ').unwrap_or(after),
            None => return trimmed,
        }
    }
}

/// CommonMark's HTML block tags: each starts raw HTML that runs to the next blank line.
const BLOCK_TAGS: &[&str] = &[
    "address", "article", "aside", "base", "basefont", "blockquote", "body", "caption", "center", "col", "colgroup",
    "dd", "details", "dialog", "dir", "div", "dl", "dt", "fieldset", "figcaption", "figure", "footer", "form", "frame",
    "frameset", "h1", "h2", "h3", "h4", "h5", "h6", "head", "header", "hr", "html", "iframe", "legend", "li", "link",
    "main", "menu", "menuitem", "nav", "noframes", "ol", "optgroup", "option", "p", "param", "search", "section",
    "summary", "table", "tbody", "td", "tfoot", "th", "thead", "title", "tr", "track", "ul",
];

/// Whether a line starts an HTML block, whose text is not Markdown.
fn html_block_start(line: &str) -> bool {
    let rest = line.trim_start_matches(' ');
    if line.len() - rest.len() > 3 {
        return false;
    }
    let Some(after) = rest.strip_prefix('<') else { return false };
    if after.starts_with("!--") || after.starts_with('?') || after.starts_with("![CDATA[") {
        return true;
    }
    if let Some(bang) = after.strip_prefix('!') {
        return bang.starts_with(|c: char| c.is_ascii_alphabetic());
    }
    let closing = after.starts_with('/');
    let tag = if closing { &after[1..] } else { after };
    let name_len = tag.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).unwrap_or(tag.len());
    if name_len == 0 {
        return false;
    }
    let name = tag[..name_len].to_ascii_lowercase();
    let next = tag[name_len..].chars().next();
    if !closing && ["script", "pre", "style", "textarea"].contains(&name.as_str()) {
        return true;
    }
    if BLOCK_TAGS.contains(&name.as_str()) {
        return matches!(next, None | Some(' ' | '\t' | '>' | '/'));
    }
    // Any other tag alone on its line.
    let trimmed = rest.trim_end();
    trimmed.ends_with('>') && !trimmed[1..trimmed.len() - 1].contains(['<', '>'])
}

/// The line with its directive colons escaped, or `None` when it has none.
fn escape_line(line: &str) -> Option<String> {
    if !line.contains(':') || is_definition(line) {
        return None;
    }
    let spans = md::code_spans(line);
    let mut spans = spans.iter().peekable();
    let bytes = line.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        while spans.peek().is_some_and(|span| span.end <= i) {
            spans.next();
        }
        if let Some(span) = spans.peek()
            && span.start <= i
        {
            i = span.end;
            continue;
        }
        match bytes[i] {
            b'\\' => i += 2,
            b'<' => i = skip_tag(line, i),
            b']' if bytes.get(i + 1) == Some(&b'(') => i = skip_destination(line, i + 1),
            b'h' | b'H' | b'w' | b'W' if url_at(line, i) => {
                i = line[i..].find(|c: char| c.is_whitespace() || c == '<').map_or(line.len(), |end| i + end);
            }
            b':' if (i == 0 || bytes[i - 1] != b':') && bytes.get(i + 1).is_some_and(u8::is_ascii_alphabetic) => {
                out.push_str(&line[copied..i]);
                out.push('\\');
                copied = i;
                i += 1;
            }
            _ => i += 1,
        }
    }
    if copied == 0 {
        return None;
    }
    out.push_str(&line[copied..]);
    Some(out)
}

/// `[label]: destination`, a link reference definition.
fn is_definition(line: &str) -> bool {
    let rest = line.trim_start_matches(' ');
    rest.starts_with('[') && rest.find("]:").is_some_and(|at| at > 1 && !rest[1..at].contains(']'))
}

/// The index after the HTML tag or autolink at `at`, else after its `<`.
fn skip_tag(line: &str, at: usize) -> usize {
    let starts_tag = line[at + 1..].starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'));
    match line[at..].find('>') {
        Some(end) if starts_tag => at + end + 1,
        _ => at + 1,
    }
}

/// The index after a link destination whose `(` is at `open`.
fn skip_destination(line: &str, open: usize) -> usize {
    let bytes = line.as_bytes();
    let mut depth = 0;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    line.len()
}

/// Whether a bare URL (`http://`, `https://`, `www.`) starts at `at`.
fn url_at(line: &str, at: usize) -> bool {
    if at > 0 && line.as_bytes()[at - 1].is_ascii_alphanumeric() {
        return false;
    }
    let rest = &line.as_bytes()[at..];
    ["http://", "https://", "www."]
        .iter()
        .any(|prefix| rest.len() >= prefix.len() && rest[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes()))
}

#[cfg(test)]
mod tests;
