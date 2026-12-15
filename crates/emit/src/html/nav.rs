//! The sidebar, the header links, and the order of the previous and next links.

use std::collections::{BTreeMap, BTreeSet};

use crate::config::{NavLink, SidebarItem, SiteConfig};
use crate::site::{Builder, Entry, PageKind, has_scheme, short_name};
use crate::text;

/// One entry of the sidebar or the header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NavItem {
    /// A page of the site, by its index in the builder.
    Page { page: usize, label: String },
    /// An address as written, or a path from the site's root.
    Link { label: String, href: Href },
    Group { label: String, collapsed: bool, items: Vec<NavItem> },
}

/// Where a link that is not a page goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Href {
    /// An address with a scheme, or `#anchor`: written as it is.
    Url(String),
    /// A path from the site's root, made relative on each page.
    Site(String),
}

/// What a page's front matter says.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Front {
    pub title: Option<String>,
    pub description: Option<String>,
    /// `sidebar_label`, or `label` under `sidebar`.
    pub label: Option<String>,
    /// `sidebar_position`, or `order` under `sidebar`.
    pub order: Option<f64>,
}

/// Reads the keys gloss uses from a YAML front matter block: `title`, `description`,
/// `sidebar_position`, `sidebar_label`, and `order` and `label` under `sidebar`.
pub(crate) fn front_matter(source: &str) -> Front {
    let text = text::normalize_newlines(source);
    let mut front = Front::default();
    let Some(rest) = text.strip_prefix("---\n") else { return front };
    let mut in_sidebar = false;
    for line in rest.split('\n') {
        if line.trim_end() == "---" {
            break;
        }
        let indented = line.starts_with([' ', '\t']);
        let Some((key, value)) = line.trim().split_once(':') else { continue };
        let value = unquote(value.trim());
        if !indented {
            in_sidebar = key == "sidebar" && value.is_empty();
        }
        match (indented && in_sidebar, key.trim()) {
            (false, "title") if !value.is_empty() => front.title = Some(value),
            (false, "description") if !value.is_empty() => front.description = Some(value),
            (false, "sidebar_label") | (true, "label") if !value.is_empty() => front.label = Some(value),
            (false, "sidebar_position") | (true, "order") => front.order = value.parse().ok(),
            _ => {}
        }
    }
    front
}

/// A YAML scalar without its quotes.
fn unquote(value: &str) -> String {
    let value = value.split(" #").next().unwrap_or(value).trim();
    if value.len() >= 2
        && let Some(inner) = value.strip_prefix('"').and_then(|rest| rest.strip_suffix('"'))
    {
        return inner.replace("\\\"", "\"");
    }
    if value.len() >= 2
        && let Some(inner) = value.strip_prefix('\'').and_then(|rest| rest.strip_suffix('\''))
    {
        return inner.replace("''", "'");
    }
    value.to_owned()
}

/// The pages the guide part of the sidebar can hold: pages made from source files, except the
/// home page and pages in the API folder.
fn guide_pages(builder: &Builder, api_folder: &str) -> Vec<usize> {
    let prefix = format!("{api_folder}/");
    (0..builder.pages.len())
        .filter(|&index| {
            let page = &builder.pages[index];
            page.kind == PageKind::Source && page.write && !page.location.is_empty() && !page.path.starts_with(&prefix)
        })
        .collect()
}

/// A page's sidebar label: its front matter's label, else its title.
pub(crate) fn label(builder: &Builder, fronts: &[Front], page: usize) -> String {
    fronts[page].label.clone().unwrap_or_else(|| title(builder, fronts, page))
}

/// A page's title: its front matter's, else its first heading's, else its file name.
pub(crate) fn title(builder: &Builder, fronts: &[Front], page: usize) -> String {
    if let Some(title) = &fronts[page].title {
        return title.clone();
    }
    match &builder.pages[page].title {
        Some(title) => strip_markup(&text::html_unescape(title)),
        None => {
            let path = &builder.pages[page].path;
            let name = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".md");
            humanize(name)
        }
    }
}

/// Heading text without code-span backticks and link syntax.
fn strip_markup(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut chars = title.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '`' => {}
            '[' => {
                let mut label = String::new();
                for inner in chars.by_ref() {
                    if inner == ']' {
                        break;
                    }
                    label.push(inner);
                }
                if chars.peek() == Some(&'(') {
                    for inner in chars.by_ref() {
                        if inner == ')' {
                            break;
                        }
                    }
                }
                out.push_str(&label);
            }
            _ => out.push(c),
        }
    }
    out.trim().to_owned()
}

/// `getting-started` as `Getting started`.
pub(crate) fn humanize(name: &str) -> String {
    let words = name.replace(['-', '_'], " ");
    let mut chars = words.trim().chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The default guide sidebar: each folder is a group, with its index first, then its guides by
/// front matter order, then by title, then its subfolders, then its pages from outside the
/// guides folder, such as a changelog.
pub(crate) fn default_guides(builder: &Builder, fronts: &[Front], api_folder: &str) -> Vec<NavItem> {
    #[derive(Default)]
    struct Folder {
        pages: Vec<usize>,
        folders: BTreeMap<String, Folder>,
    }
    let mut top = Folder::default();
    for page in guide_pages(builder, api_folder) {
        let path = &builder.pages[page].path;
        let mut folder = &mut top;
        let parts: Vec<&str> = path.split('/').collect();
        for part in &parts[..parts.len() - 1] {
            folder = folder.folders.entry((*part).to_owned()).or_default();
        }
        folder.pages.push(page);
    }
    fn items(folder: &Folder, builder: &Builder, fronts: &[Front]) -> Vec<NavItem> {
        let mut pages = folder.pages.clone();
        // 0: the folder's index, also when renamed; 1: a guide; 2: a page from elsewhere.
        let rank = |page: usize| {
            let path = &builder.pages[page].path;
            let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
            let guides = builder.guides.as_deref().map(|guides| format!("{guides}/"));
            let source = builder.pages[page].source.as_deref().unwrap_or("");
            let in_guides = guides.as_deref().and_then(|guides| source.strip_prefix(guides));
            let index = path.ends_with("index.md")
                || in_guides.is_some_and(|rest| rest.rsplit_once('/').map_or(rest == "index.md", |(dir, name)| dir == folder && name == "index.md"));
            if index {
                0
            } else if in_guides.is_some() || builder.pages[page].source.is_none() {
                1
            } else {
                2
            }
        };
        pages.sort_by(|&a, &b| {
            let key = |page: usize| (rank(page), fronts[page].order.is_none());
            key(a)
                .cmp(&key(b))
                .then_with(|| {
                    let (x, y) = (fronts[a].order.unwrap_or(0.0), fronts[b].order.unwrap_or(0.0));
                    x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| label(builder, fronts, a).to_lowercase().cmp(&label(builder, fronts, b).to_lowercase()))
                .then_with(|| builder.pages[a].path.cmp(&builder.pages[b].path))
        });
        let item = |page: usize| NavItem::Page { page, label: label(builder, fronts, page) };
        let mut out: Vec<NavItem> = pages.iter().filter(|&&page| rank(page) < 2).map(|&page| item(page)).collect();
        for (name, inner) in &folder.folders {
            out.push(NavItem::Group { label: humanize(name), collapsed: false, items: items(inner, builder, fronts) });
        }
        out.extend(pages.iter().filter(|&&page| rank(page) == 2).map(|&page| item(page)));
        out
    }
    items(&top, builder, fronts)
}

/// The `sidebar` item that stands for the API pages, as in Starlight's `...api`.
pub(crate) const API_ITEMS: &str = "...api";

/// The configured guide sidebar, then the guides it leaves out in the default order; `api`
/// fills in [`API_ITEMS`]. Also returns the pages it lists.
pub(crate) fn configured_guides(
    entries: &[SidebarItem],
    builder: &Builder,
    fronts: &[Front],
    api_folder: &str,
    api: &[NavItem],
) -> Result<(Vec<NavItem>, BTreeSet<usize>), String> {
    let mut used = BTreeSet::new();
    let mut out = configured(entries, builder, fronts, api, &mut used)?;
    let rest = prune(default_guides(builder, fronts, api_folder), &used);
    out.extend(rest);
    Ok((out, used))
}

fn configured(
    entries: &[SidebarItem],
    builder: &Builder,
    fronts: &[Front],
    api: &[NavItem],
    used: &mut BTreeSet<usize>,
) -> Result<Vec<NavItem>, String> {
    let mut out = Vec::new();
    for entry in entries {
        match entry {
            SidebarItem::Page(path) if path.trim() == API_ITEMS => {
                used.extend(flatten(api).into_iter().map(|(page, _)| page));
                out.extend(api.iter().cloned());
            }
            SidebarItem::Page(path) => {
                let page = find_page(builder, path).ok_or_else(|| missing(path))?;
                used.insert(page);
                out.push(NavItem::Page { page, label: label(builder, fronts, page) });
            }
            SidebarItem::Link(link) => match target(builder, link) {
                NavItem::Page { page, .. } => {
                    used.insert(page);
                    out.push(NavItem::Page { page, label: link.label.clone() });
                }
                other => out.push(other),
            },
            SidebarItem::Group(group) => {
                let items = configured(&group.items, builder, fronts, api, used)?;
                out.push(NavItem::Group { label: group.group.clone(), collapsed: group.collapsed, items });
            }
        }
    }
    Ok(out)
}

fn missing(path: &str) -> String {
    format!(
        "[output.site] sidebar: no page `{path}`\n  help: name a page by its path in the site, such as \
         \"getting-started.md\", or by its source file"
    )
}

/// The tree without the pages in `used`, and without groups left empty.
pub(crate) fn prune(items: Vec<NavItem>, used: &BTreeSet<usize>) -> Vec<NavItem> {
    items
        .into_iter()
        .filter_map(|item| match item {
            NavItem::Page { page, .. } if used.contains(&page) => None,
            NavItem::Group { label, collapsed, items } => {
                let items = prune(items, used);
                (!items.is_empty()).then_some(NavItem::Group { label, collapsed, items })
            }
            other => Some(other),
        })
        .collect()
}

/// The page a sidebar entry or link names: its path in the site (`.md` optional), its route,
/// or its source file.
pub(crate) fn find_page(builder: &Builder, written: &str) -> Option<usize> {
    let path = written.trim().replace('\\', "/");
    let path = path.trim_start_matches("./").trim_start_matches('/');
    let bare = path.trim_end_matches('/');
    let candidates = if bare.is_empty() {
        vec!["index.md".to_owned()]
    } else {
        vec![bare.to_owned(), format!("{bare}.md"), format!("{bare}/index.md")]
    };
    candidates
        .iter()
        .find_map(|candidate| builder.page_at(candidate))
        .or_else(|| (0..builder.pages.len()).find(|&index| builder.pages[index].source.as_deref() == Some(path)))
        .or_else(|| (0..builder.pages.len()).find(|&index| builder.pages[index].location == bare))
}

/// A configured link: a page when it names one, else an address or a path in the site.
pub(crate) fn target(builder: &Builder, link: &NavLink) -> NavItem {
    let written = link.link.trim();
    if has_scheme(written) || written.starts_with("//") || written.starts_with('#') {
        return NavItem::Link { label: link.label.clone(), href: Href::Url(written.to_owned()) };
    }
    let (path, _, _) = crate::site::split_dest(written);
    match find_page(builder, path) {
        Some(page) if !written.contains(['#', '?']) => NavItem::Page { page, label: link.label.clone() },
        _ => NavItem::Link { label: link.label.clone(), href: Href::Site(written.trim_start_matches('/').to_owned()) },
    }
}

/// The API part of the sidebar: the overview, the `order` entries and the Types pages.
pub(crate) fn api(builder: &Builder, config: &SiteConfig, fronts: &[Front]) -> Vec<NavItem> {
    let api_folder = config.api.trim_matches('/');
    let mut items = Vec::new();
    let prefix = format!("{api_folder}/");
    for index in 0..builder.pages.len() {
        let page = &builder.pages[index];
        if page.kind == PageKind::Source && page.write && page.path.starts_with(&prefix) {
            let label = if page.path == format!("{api_folder}/index.md") {
                config.index_label.clone().unwrap_or_else(|| label(builder, fronts, index))
            } else {
                label(builder, fronts, index)
            };
            items.push(NavItem::Page { page: index, label });
        }
    }
    for entry in builder.ordered(&config.order) {
        match entry {
            Entry::Page(page) => items.push(NavItem::Page { page, label: builder.label(page) }),
            Entry::Section { label, collapsed, pages, .. } => items.push(NavItem::Group {
                label,
                collapsed,
                items: pages.into_iter().map(|page| NavItem::Page { page, label: builder.label(page) }).collect(),
            }),
        }
    }
    for (index, page) in builder.pages.iter().enumerate() {
        if page.kind == PageKind::Types {
            let label = if builder.plans.len() > 1 {
                format!("Types ({})", short_name(&builder.plans[page.package].model.name))
            } else {
                "Types".to_owned()
            };
            items.push(NavItem::Page { page: index, label });
        }
    }
    items
}

/// The pages in sidebar order, with their labels, for the previous and next links.
pub(crate) fn flatten(items: &[NavItem]) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for item in items {
        match item {
            NavItem::Page { page, label } => {
                if !out.iter().any(|(seen, _)| seen == page) {
                    out.push((*page, label.clone()));
                }
            }
            NavItem::Group { items, .. } => {
                for (page, label) in flatten(items) {
                    if !out.iter().any(|(seen, _)| *seen == page) {
                        out.push((page, label));
                    }
                }
            }
            NavItem::Link { .. } => {}
        }
    }
    out
}

/// The labels of the groups holding `page`, outermost first.
pub(crate) fn trail(items: &[NavItem], page: usize) -> Option<Vec<String>> {
    for item in items {
        match item {
            NavItem::Page { page: found, .. } if *found == page => return Some(Vec::new()),
            NavItem::Group { label, items, .. } => {
                if let Some(mut inner) = trail(items, page) {
                    inner.insert(0, label.clone());
                    return Some(inner);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter_keys() {
        let front = front_matter("---\ntitle: \"Hello: there\"\nsidebar:\n  order: 2\n  label: Hi\ndescription: Says hi # note\n---\n# x\n");
        assert_eq!(front.title.as_deref(), Some("Hello: there"));
        assert_eq!(front.label.as_deref(), Some("Hi"));
        assert_eq!(front.order, Some(2.0));
        assert_eq!(front.description.as_deref(), Some("Says hi"));
        let docusaurus = front_matter("---\r\nsidebar_position: 3\r\nsidebar_label: 'It''s'\r\n---\r\n");
        assert_eq!((docusaurus.order, docusaurus.label.as_deref()), (Some(3.0), Some("It's")));
        assert_eq!(front_matter("# No front matter\n"), Front::default());
    }

    #[test]
    fn names() {
        assert_eq!(humanize("getting-started"), "Getting started");
        assert_eq!(strip_markup("The `Get` [method](x.md)"), "The Get method");
    }
}
