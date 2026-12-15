//! `[output.site]`: a complete static docs website from the gloss binary alone.
//!
//! The pages are the Starlight target's, built by the same page builder in [`Style::Html`], so
//! routes, anchors and links agree. Each is rendered to HTML and wrapped in one layout; every
//! link is relative, so the site works under any base path.

mod layout;
mod nav;
mod render;
mod search;
mod theme;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use gloss_model::{Item, PackageModel};
use pulldown_cmark::{Event, Parser};

use crate::config::{PageSource, SiteConfig};
use crate::site::{self, Builder, MEDIA_FOLDER, PageKind, Style, has_scheme, is_absolute, output_folder, short_name};
use crate::{OutFile, Output, Sources, api, llms, text};
use layout::{Hero, Shell, View};
use nav::{Front, NavItem};

const CSS: &str = include_str!("site.css");
const JS: &str = include_str!("site.js");

/// The README names the home page is looked for under, in order.
pub const READMES: [&str; 3] = ["README.md", "Readme.md", "readme.md"];

/// The files the site reads besides the sources, read by the caller.
#[derive(Debug, Clone, Default)]
pub struct SiteFiles {
    /// The text of each `css` file, in the config's order.
    pub css: Vec<String>,
    /// The text of the `head` file.
    pub head: Option<String>,
}

/// What the site target produced.
#[derive(Debug, Clone, Default)]
pub struct SiteOutput {
    pub output: Output,
    /// Project files to copy into the site: destination and source, both from the project
    /// root. The logo, the favicon and the media files pages show; a missing source is skipped.
    pub copies: Vec<(String, String)>,
}

/// Builds the site. `sources` holds the guides, the page sources and, for the home page, the
/// README under its own name.
pub fn site(config: &SiteConfig, models: &[&PackageModel], sources: &Sources, files: &SiteFiles) -> Result<SiteOutput, String> {
    let dir = output_folder(&config.dir, "[output.site] dir")?;
    let api_folder = config.api.trim_matches('/').to_owned();
    let mut pages_config = config.pages_config();

    // The home page: an `index.md` page, else the README.
    let readme = home_readme(config, sources);
    let mut sources = Cow::Borrowed(sources);
    if let Some(readme) = &readme {
        pages_config.pages.insert("index.md".to_owned(), PageSource::Path(readme.clone()));
        if let Some(shown) = sources.texts.get(readme).and_then(|text| moonwave_hide(text)) {
            sources.to_mut().texts.insert(readme.clone(), shown);
        }
    }
    let mut builder = site::site_styled(Style::Html, &pages_config, models, &sources)?;
    builder.collect_links(&sources);
    builder.link();

    let fronts: Vec<Front> = builder
        .pages
        .iter()
        .map(|page| match (&page.kind, &page.source) {
            (PageKind::Source, Some(source)) => sources.texts.get(source).map(|text| nav::front_matter(text)).unwrap_or_default(),
            _ => Front::default(),
        })
        .collect();
    // The guides, then an API group of the API pages the configured sidebar does not list.
    let all_api = nav::api(&builder, config, &fronts);
    let (guides, listed) = match &config.sidebar {
        Some(entries) => nav::configured_guides(entries, &builder, &fronts, &api_folder, &all_api)?,
        None => (nav::default_guides(&builder, &fronts, &api_folder), BTreeSet::new()),
    };
    let api_items = nav::prune(all_api.clone(), &listed);
    let mut sidebar = guides.clone();
    if !api_items.is_empty() {
        sidebar.push(NavItem::Group { label: "API".to_owned(), collapsed: false, items: api_items.clone() });
    }
    let order = nav::flatten(&sidebar);
    let first_guide = nav::flatten(&guides).first().map(|(page, _)| *page);
    let first_api = nav::flatten(&all_api).first().map(|(page, _)| *page);
    // The header links: Guide and API, each current on its part of the sidebar, then `nav`.
    let api_pages: BTreeSet<usize> = nav::flatten(&all_api).into_iter().map(|(page, _)| page).collect();
    let mut links = Vec::new();
    if let Some(page) = first_guide {
        let guide_pages = nav::flatten(&guides).into_iter().map(|(page, _)| page).filter(|page| !api_pages.contains(page));
        links.push((NavItem::Page { page, label: "Guide".to_owned() }, guide_pages.collect()));
    }
    if let Some(page) = first_api {
        links.push((NavItem::Page { page, label: "API".to_owned() }, api_pages.clone()));
    }
    links.extend(config.nav.iter().map(|link| (nav::target(&builder, link), BTreeSet::new())));
    let (header_nav, nav_pages): (Vec<NavItem>, Vec<BTreeSet<usize>>) = links.into_iter().unzip();

    let first_package = builder.plans.first().map(|plan| plan.model.name.clone());
    let title = config
        .title
        .clone()
        .or_else(|| first_package.as_deref().map(|name| capitalize(short_name(name))))
        .unwrap_or_else(|| "Docs".to_owned());
    let description = config
        .description
        .clone()
        .or_else(|| first_package.as_ref().and_then(|name| sources.descriptions.get(name).cloned()));

    let mut out_files: Vec<OutFile> = Vec::new();
    let mut copies: Vec<(String, String)> = Vec::new();
    let asset = |configured: &Option<String>, copies: &mut Vec<(String, String)>| -> Option<String> {
        let configured = configured.as_deref()?.trim();
        if has_scheme(configured) || configured.starts_with("//") {
            return Some(configured.to_owned());
        }
        let source = configured.replace('\\', "/");
        let name = source.rsplit('/').next().unwrap_or(&source).to_owned();
        let path = format!("_gloss/{name}");
        let destination = format!("{dir}/{path}");
        if !copies.iter().any(|(existing, _)| *existing == destination) {
            copies.push((destination, source.trim_start_matches("./").to_owned()));
        }
        Some(path)
    };
    let logo = asset(&config.logo, &mut copies);
    let favicon = asset(&config.favicon, &mut copies).or_else(|| logo.clone());
    let mut css_paths = Vec::new();
    for (n, (path, content)) in config.css.iter().zip(&files.css).enumerate() {
        let name = path.replace('\\', "/").rsplit('/').next().unwrap_or("custom.css").to_owned();
        let name = if css_paths.iter().any(|existing: &String| existing.ends_with(&format!("/{name}"))) {
            format!("{n}-{name}")
        } else {
            name
        };
        let site_path = format!("_gloss/css/{name}");
        out_files.push(OutFile { path: format!("{dir}/{site_path}"), content: content.clone() });
        css_paths.push(site_path);
    }
    let footer = config.footer.as_deref().map(render::block);
    let shell = Shell {
        title: title.clone(),
        description: description.clone(),
        base_url: config.site.as_deref().map(|site| site.trim().trim_end_matches('/').to_owned()).filter(|site| !site.is_empty()),
        logo,
        favicon,
        accent_css: theme::accent_css(config.accent.as_deref().unwrap_or(theme::DEFAULT_ACCENT)),
        css: css_paths,
        head: files.head.clone(),
        repo: config.repo.clone(),
        nav: header_nav,
        nav_pages,
        sidebar: sidebar.clone(),
        locations: builder.pages.iter().map(|page| page.location.clone()).collect(),
        footer,
        credit: config.credit,
    };
    let hero_for = |location: &str| -> Hero {
        let home = config.home.clone().unwrap_or_default();
        let actions: Vec<(String, String)> = if home.actions.is_empty() {
            let mut actions = Vec::new();
            if let Some(page) = first_guide {
                actions.push(("Get started".to_owned(), layout::href(location, &builder.pages[page].location)));
            }
            if let Some(page) = first_api {
                actions.push(("API reference".to_owned(), layout::href(location, &builder.pages[page].location)));
            }
            actions
        } else {
            home.actions
                .iter()
                .filter_map(|link| layout::item_href(&shell, location, &nav::target(&builder, link)).map(|href| (link.label.clone(), href)))
                .collect()
        };
        Hero {
            title: title.clone(),
            logo: true,
            tagline: home.tagline.as_deref().or(description.as_deref()).map(render::inline),
            actions,
            features: home.features.iter().map(|feature| (feature.title.clone(), render::inline(&feature.text))).collect(),
        }
    };

    let mut index = search::Index::default();
    let mut home_written = false;
    for page_index in 0..builder.pages.len() {
        let page = &builder.pages[page_index];
        if !page.write {
            continue;
        }
        let members = member_sources(&builder, page_index, config.source_url.as_deref());
        let links = |code: &str, head: &str, own: &str| signature_links(&builder, page_index, code, head, own);
        let rendered =
            render::render(&page.lines.join("\n"), &render::Context { signature_links: &links, members: &members });
        if page.kind == PageKind::Source {
            for dest in &rendered.images {
                if let Some(copy) = media_copy(&dir, &page.location, dest)
                    && !copies.contains(&copy)
                {
                    copies.push(copy);
                }
            }
        }
        let page_title = nav::title(&builder, &fronts, page_index);
        let is_home = page.location.is_empty();
        home_written |= is_home;
        let hero = (is_home && (config.home.is_some() || readme.is_some())).then(|| hero_for(""));
        let toc_level = match page.kind {
            PageKind::Source => page.toc.unwrap_or(3),
            _ => 3,
        };
        let toc = rendered.headings.iter().filter(|heading| heading.level >= 2 && heading.level <= toc_level).cloned().collect();
        let position = order.iter().position(|(found, _)| *found == page_index);
        let link_to = |(target, label): &(usize, String)| (label.clone(), layout::href(&page.location, &builder.pages[*target].location));
        let prev = position.and_then(|at| at.checked_sub(1)).map(|at| link_to(&order[at]));
        let next = position.and_then(|at| order.get(at + 1)).map(link_to);
        let source = match page.kind {
            PageKind::Api => builder.container(page_index).and_then(|item| source_link(item, config.source_url.as_deref())),
            _ => None,
        };
        let edit = match (&config.edit_url, &page.source) {
            (Some(prefix), Some(source)) if page.edit && !is_absolute(source) => Some(format!("{prefix}{source}")),
            _ => None,
        };
        let updated = match &page.source {
            Some(source) if config.last_updated => sources.dates.get(source).cloned(),
            _ => None,
        };
        let eyebrow = nav::trail(&sidebar, page_index).and_then(|trail| trail.last().cloned());
        let view = View {
            location: page.location.clone(),
            base: None,
            title: page_title.clone(),
            description: fronts[page_index].description.clone(),
            current: Some(page_index),
            body: rendered.html.clone(),
            toc,
            eyebrow,
            source,
            edit,
            updated,
            prev,
            next,
            splash: hero.is_some(),
            hero,
        };
        out_files.push(OutFile { path: format!("{dir}/{}", page_file(&page.location)), content: layout::page(&shell, &view) });

        let url = route_url(&page.location);
        let headings = rendered
            .headings
            .iter()
            .filter(|heading| page.kind == PageKind::Source && !heading.member)
            .map(|heading| search::HeadingEntry {
                text: heading.text.clone(),
                url: format!("{url}#{}", heading.id),
                excerpt: heading.excerpt.clone(),
            })
            .collect();
        if page.kind != PageKind::Api {
            index.pages.push(search::PageEntry { title: page_title, url, excerpt: rendered.intro.clone(), headings });
        }
    }
    index.members = members(&builder);

    if !home_written {
        let view = View { title: title.clone(), splash: true, hero: Some(hero_for("")), ..View::default() };
        out_files.push(OutFile { path: format!("{dir}/index.html"), content: layout::page(&shell, &view) });
    }
    let base_path = shell.base_url.as_deref().map(url_path).unwrap_or_else(|| "/".to_owned());
    let not_found = View {
        base: Some(base_path),
        title: "Page not found".to_owned(),
        splash: true,
        hero: Some(Hero {
            title: "Page not found".to_owned(),
            logo: false,
            tagline: Some("There is no page at this address. Search the docs, or start from the home page.".to_owned()),
            actions: vec![("Go to the home page".to_owned(), "./".to_owned())],
            features: Vec::new(),
        }),
        ..View::default()
    };
    out_files.push(OutFile { path: format!("{dir}/404.html"), content: layout::page(&shell, &not_found) });
    out_files.push(OutFile { path: format!("{dir}/.nojekyll"), content: String::new() });
    out_files.push(OutFile { path: format!("{dir}/_gloss/site.css"), content: CSS.to_owned() });
    out_files.push(OutFile { path: format!("{dir}/_gloss/site.js"), content: JS.to_owned() });
    out_files.push(OutFile { path: format!("{dir}/_gloss/search.json"), content: index.json() });
    if let Some(base) = &shell.base_url {
        out_files.push(OutFile { path: format!("{dir}/sitemap.xml"), content: sitemap(&builder, base, &sources, config.last_updated) });
    }
    if config.llms {
        let base = shell.base_url.clone();
        let content = llms::write(&builder, &config.order, &sources.descriptions, &|location: &str, anchor: Option<&str>| {
            let mut url = match &base {
                Some(base) => format!("{base}/"),
                None => String::new(),
            };
            if !location.is_empty() {
                url.push_str(location);
                url.push('/');
            }
            if let Some(anchor) = anchor {
                url.push('#');
                url.push_str(anchor);
            }
            url
        });
        out_files.push(OutFile { path: format!("{dir}/llms.txt"), content });
    }
    let output = Output { files: out_files, pages: builder.page_facts(), links: builder.links.clone() };
    Ok(SiteOutput { output, copies })
}

/// The README the home page shows: none when a page is already the home page, the README is
/// already a page, or `[output.site.home]` has `readme = false`.
fn home_readme(config: &SiteConfig, sources: &Sources) -> Option<String> {
    if config.home.as_ref().is_some_and(|home| !home.readme) {
        return None;
    }
    let taken = config.pages.keys().any(|path| path.trim().trim_start_matches("./") == "index.md")
        || sources.guides.as_ref().is_some_and(|guides| {
            let index = format!("{guides}/index.md");
            sources.texts.contains_key(&index) && !config.pages.values().any(|page| page.source() == index)
        });
    if taken {
        return None;
    }
    let readme = READMES.iter().find(|name| sources.texts.contains_key(**name))?;
    let used = config.pages.values().any(|page| page.source() == *readme);
    (!used).then(|| (*readme).to_owned())
}

/// A README with the parts Moonwave's `<!--moonwave-hide-before-this-line-->` and
/// `<!--moonwave-hide-after-this-line-->` markers hide taken out; `None` when it has none.
fn moonwave_hide(text: &str) -> Option<String> {
    const BEFORE: &str = "<!--moonwave-hide-before-this-line-->";
    const AFTER: &str = "<!--moonwave-hide-after-this-line-->";
    if !text.contains(BEFORE) && !text.contains(AFTER) {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut hiding = false;
    for line in text.split_inclusive('\n') {
        match line.trim() {
            BEFORE if hiding => hiding = false,
            BEFORE => out.clear(),
            AFTER => hiding = true,
            _ if !hiding => out.push_str(line),
            _ => {}
        }
    }
    Some(out)
}

/// The file a route is written to.
fn page_file(location: &str) -> String {
    if location.is_empty() { "index.html".to_owned() } else { format!("{location}/index.html") }
}

/// A route as a URL from the site's root.
fn route_url(location: &str) -> String {
    if location.is_empty() { "./".to_owned() } else { format!("{location}/") }
}

/// The path of a URL: `/lib/` for `https://me.github.io/lib`.
fn url_path(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = rest.find('/').map_or("", |at| &rest[at..]);
    let path = path.trim_end_matches('/');
    format!("{path}/")
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The member headings of a page by anchor, with each member's source link.
fn member_sources(builder: &Builder, page: usize, source_url: Option<&str>) -> BTreeMap<String, Option<String>> {
    let mut out = BTreeMap::new();
    for (_, package, id) in &builder.pages[page].items {
        let Some(anchor) = builder.anchor_of(*package, id) else { continue };
        let item = builder.plans[*package].model.get(id);
        out.insert(anchor, item.and_then(|item| source_link(item, source_url)));
    }
    out
}

/// `source-url`, the item's file and `#L<line>`.
fn source_link(item: &Item, source_url: Option<&str>) -> Option<String> {
    let url = source_url?;
    let code = item.code.as_ref()?;
    if is_absolute(&code.file) {
        return None;
    }
    Some(format!("{url}{}#L{}", code.file, code.line))
}

/// The linked type names in a signature on page `from`: each name's range and destination.
fn signature_links(builder: &Builder, from: usize, code: &str, head: &str, own: &str) -> Vec<(Range<usize>, String)> {
    let package = builder.pages[from].package;
    let Some(plan) = builder.plans.get(package) else { return Vec::new() };
    let mut hrefs: BTreeMap<&str, String> = BTreeMap::new();
    for item in plan.type_refs(code, head, own) {
        if let Some((page, anchor)) = builder.place_of(package, &item.id) {
            hrefs.entry(item.name.as_str()).or_insert_with(|| builder.href(from, page, "", anchor));
        }
    }
    if hrefs.is_empty() {
        return Vec::new();
    }
    let offset = if code.starts_with(head) { head.len() } else { 0 };
    api::word_ranges(&code[offset..])
        .into_iter()
        .filter_map(|range| {
            let range = offset + range.start..offset + range.end;
            hrefs.get(&code[range.clone()]).map(|href| (range, href.clone()))
        })
        .collect()
}

/// The copy that puts a media file an image or link shows into the site: `dest` as written on
/// the page at `location`, when it goes into the media folder.
fn media_copy(dir: &str, location: &str, dest: &str) -> Option<(String, String)> {
    if has_scheme(dest) || dest.starts_with('/') || dest.starts_with('#') {
        return None;
    }
    let (path, _, _) = site::split_dest(dest);
    let site_path = text::join(location, path)?;
    let file = site_path.strip_prefix(&format!("{MEDIA_FOLDER}/"))?;
    Some((format!("{dir}/{site_path}"), file.to_owned()))
}

/// Every container, member and type the API pages show, for search.
fn members(builder: &Builder) -> Vec<search::MemberEntry> {
    let mut out = Vec::new();
    for (index, page) in builder.pages.iter().enumerate() {
        let Some(plan) = builder.plans.get(page.package) else { continue };
        let url = route_url(&page.location);
        match page.kind {
            PageKind::Api => {
                let Some(container) = builder.container(index) else { continue };
                out.push(search::MemberEntry {
                    name: container.name.clone(),
                    path: String::new(),
                    kind: search::kind_name(container.kind),
                    summary: summary(plan.model.docs_of(container)),
                    url: url.clone(),
                });
                for member in plan.members(container) {
                    let anchor = builder.anchor_of(page.package, &member.item.id);
                    let path = match member.path.rsplit_once('.') {
                        Some((parent, _)) => format!("{}.{parent}", container.name),
                        None => container.name.clone(),
                    };
                    out.push(search::MemberEntry {
                        name: member.item.name.clone(),
                        path,
                        kind: search::kind_name(member.item.kind),
                        summary: summary(plan.model.docs_of(member.item)),
                        url: anchor.map_or_else(|| url.clone(), |anchor| format!("{url}#{anchor}")),
                    });
                }
            }
            PageKind::Types => {
                for item in &plan.types {
                    let anchor = builder.anchor_of(page.package, &item.id);
                    out.push(search::MemberEntry {
                        name: plan.type_title(item),
                        path: String::new(),
                        kind: "type",
                        summary: summary(item),
                        url: anchor.map_or_else(|| url.clone(), |anchor| format!("{url}#{anchor}")),
                    });
                }
            }
            PageKind::Source => {}
        }
    }
    out
}

/// An item's summary as one plain sentence.
fn summary(item: &Item) -> String {
    item.summary.as_deref().map(plain_sentence).unwrap_or_default()
}

/// The first sentence of Markdown text, without its marks.
fn plain_sentence(markdown: &str) -> String {
    let mut out = String::new();
    for event in Parser::new(&llms::plain(markdown)) {
        match event {
            Event::Text(text) | Event::Code(text) => out.push_str(&text),
            Event::SoftBreak | Event::HardBreak => out.push(' '),
            _ => {}
        }
    }
    out
}

/// `sitemap.xml`: every page, with its source's date when `last-updated` is on.
fn sitemap(builder: &Builder, base: &str, sources: &Sources, dates: bool) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n");
    for page in builder.pages.iter().filter(|page| page.write) {
        let url = if page.location.is_empty() { format!("{base}/") } else { format!("{base}/{}/", page.location) };
        out.push_str(&format!("<url><loc>{}</loc>", text::html_escape(&url)));
        if dates && let Some(date) = page.source.as_ref().and_then(|source| sources.dates.get(source)) {
            out.push_str(&format!("<lastmod>{}</lastmod>", text::html_escape(date.get(..10).unwrap_or(date))));
        }
        out.push_str("</url>\n");
    }
    out.push_str("</urlset>\n");
    out
}

#[cfg(test)]
mod tests;
