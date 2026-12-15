//! `llms.txt`, an index of the site for coding agents in the llmstxt.org format.

use std::collections::BTreeMap;

use crate::config::{OrderEntry, StarlightConfig};
use crate::md::{self, Fences};
use crate::site::{Builder, Entry, PageKind, short_name};
use crate::text;

/// `llms.txt` for a Starlight site: absolute URLs when `site` is set, else root-relative ones.
pub(crate) fn starlight(builder: &Builder, config: &StarlightConfig, descriptions: &BTreeMap<String, String>) -> String {
    let base = config.site.as_deref().map(|site| site.trim_end_matches('/').to_owned()).unwrap_or_default();
    write(builder, &config.order, descriptions, &|location: &str, anchor: Option<&str>| {
        let mut url = format!("{base}/");
        if !location.is_empty() {
            url.push_str(location);
            url.push('/');
        }
        if let Some(anchor) = anchor {
            url.push('#');
            url.push_str(anchor);
        }
        url
    })
}

/// The index; `url` makes a link from a page's location and an anchor.
/// The summary line is the package's description, else its root module's summary.
pub(crate) fn write(
    builder: &Builder,
    order: &[OrderEntry],
    descriptions: &BTreeMap<String, String>,
    url: &dyn Fn(&str, Option<&str>) -> String,
) -> String {
    let mut out = String::new();
    let title = builder.plans.first().map(|plan| capitalize(short_name(&plan.model.name))).unwrap_or_else(|| "Docs".to_owned());
    out.push_str(&format!("# {title}\n"));
    let summary = builder.plans.first().and_then(|plan| {
        let root = plan.model.get(&plan.model.root).and_then(|root| root.summary.as_deref());
        descriptions.get(&plan.model.name).map(String::as_str).or(root).map(plain)
    });
    if let Some(summary) = summary.filter(|summary| !summary.is_empty()) {
        out.push_str(&format!("\n> {summary}\n"));
    }

    let guides: Vec<usize> = (0..builder.pages.len())
        .filter(|&index| builder.pages[index].kind == PageKind::Source && builder.pages[index].write)
        .collect();
    if !guides.is_empty() {
        out.push_str("\n## Docs\n\n");
        for index in guides {
            let page = &builder.pages[index];
            let title = page.title.clone().unwrap_or_else(|| page.path.clone());
            out.push_str(&entry(&text::html_unescape(&title), &url(&page.location, None), &first_paragraph(&page.lines)));
        }
    }

    let pages: Vec<usize> = builder
        .ordered(order)
        .into_iter()
        .flat_map(|entry| match entry {
            Entry::Page(index) => vec![index],
            Entry::Section { pages, .. } => pages,
        })
        .collect();
    if !pages.is_empty() {
        out.push_str("\n## API\n\n");
        for &index in &pages {
            let page = &builder.pages[index];
            let note = builder.container_docs(index).and_then(|item| item.summary.as_deref()).map(plain).unwrap_or_default();
            out.push_str(&entry(&builder.label(index), &url(&page.location, None), &note));
        }
    }
    for &index in &pages {
        let page = &builder.pages[index];
        let Some(container) = builder.container(index) else { continue };
        let plan = &builder.plans[page.package];
        let members = plan.members(container);
        if members.is_empty() {
            continue;
        }
        out.push_str(&format!("\n## {}\n\n", container.name));
        for member in members {
            let anchor = builder.anchor_of(page.package, &member.item.id);
            let name = format!("{}{}{}", container.name, member.sep, member.path);
            let note = plan.model.docs_of(member.item).summary.as_deref().map(plain).unwrap_or_default();
            out.push_str(&entry(&name, &url(&page.location, anchor.as_deref()), &note));
        }
    }
    for page in builder.pages.iter().filter(|page| page.kind == PageKind::Types) {
        let plan = &builder.plans[page.package];
        out.push_str("\n## Types\n\n");
        for item in &plan.types {
            let anchor = builder.anchor_of(page.package, &item.id);
            let note = item.summary.as_deref().map(plain).unwrap_or_default();
            out.push_str(&entry(&plan.type_title(item), &url(&page.location, anchor.as_deref()), &note));
        }
    }
    out
}

fn entry(name: &str, url: &str, note: &str) -> String {
    let name = name.replace('[', "\\[").replace(']', "\\]");
    if note.is_empty() { format!("- [{name}]({url})\n") } else { format!("- [{name}]({url}): {note}\n") }
}

/// The first sentence of a summary as plain text: link syntax dropped, whitespace joined.
pub(crate) fn plain(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(flat.len());
    let mut copied = 0;
    for link in md::inline_links(&flat) {
        let start = flat[..link.label.start].rfind('[').unwrap_or(link.label.start);
        out.push_str(&flat[copied..start]);
        out.push_str(&flat[link.label.clone()]);
        copied = link.dest.end + 1;
    }
    out.push_str(&flat[copied.min(flat.len())..]);
    let mut stripped = String::with_capacity(out.len());
    let mut copied = 0;
    for link in md::symbol_links(&out) {
        stripped.push_str(&out[copied..link.range.start]);
        stripped.push_str(md::symbol_text(&link.text));
        copied = link.range.end;
    }
    stripped.push_str(&out[copied..]);
    text::first_sentence(&stripped)
}

/// The first prose paragraph of a converted page, as one plain sentence.
fn first_paragraph(lines: &[String]) -> String {
    let mut fences = Fences::default();
    let mut paragraph: Vec<&str> = Vec::new();
    for line in lines {
        if fences.line(line) {
            if !paragraph.is_empty() {
                break;
            }
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !paragraph.is_empty() {
                break;
            }
            continue;
        }
        if paragraph.is_empty() && !starts_paragraph(trimmed) {
            continue;
        }
        paragraph.push(trimmed);
    }
    plain(&paragraph.join(" "))
}

/// Whether a line starts a prose paragraph, not a heading, list, table or other block.
fn starts_paragraph(line: &str) -> bool {
    if line.starts_with(['#', '<', '|', ':', '>', '!']) {
        return false;
    }
    let bullet = line.len() > 1 && line.starts_with(['-', '*', '+']) && line[1..].starts_with(' ');
    let rule = line.len() >= 3 && line.chars().all(|c| matches!(c, '-' | '*' | '_' | ' '));
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    let numbered = digits > 0 && (line[digits..].starts_with(". ") || line[digits..].starts_with(") "));
    let definition = line.starts_with('[') && line.contains("]:");
    !(bullet || rule || numbered || definition)
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}
