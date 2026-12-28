//! The Starlight target, and the page building every target shares.
//!
//! Pass 1 writes pages with `gloss:N` item-link placeholders; pass 2, after anchoring, links.

use std::collections::{BTreeMap, BTreeSet};

use gloss_doc::TagKind;
use gloss_model::{DocSource, Item, PackageModel};

use crate::api::{self, Member, Plan};
use crate::config::{OrderEntry, PageSource, StarlightConfig};
use crate::convert::{self, AnchorStyle};
use crate::md::{self, Fences};
use crate::text;
use crate::{LinkFact, LinkTarget, OutFile, Output, PageFact, Sources, llms};

/// The line in a page source that becomes the overview rows of the API pages.
pub const API_PAGES_MARKER: &str = "<!-- gloss:api-pages -->";

/// The word in a code fence's info string that marks an API signature for the built-in site.
pub(crate) const SIGNATURE_MARK: &str = "gloss-signature";

/// The folder of the built-in site that holds the repository's media files its pages show.
pub(crate) const MEDIA_FOLDER: &str = "_gloss/files";

/// Whether a file is an image, video, sound or PDF, which the built-in site copies.
pub(crate) fn is_media(path: &str) -> bool {
    let Some((_, extension)) = path.rsplit_once('.') else { return false };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "avif" | "ico" | "bmp" | "mp4" | "webm" | "mov" | "mp3" | "ogg" | "wav" | "pdf"
    )
}

/// How pages are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Style {
    /// Starlight: explicit `{#id}` anchors, routes, asides.
    Starlight,
    /// GitHub: GitHub's anchors, relative `.md` links, alerts.
    Github,
    /// The pesde registry: as GitHub, with `luau` signatures and converted admonitions.
    Pesde,
    /// The built-in site: as Starlight, with signature blocks marked for type links and
    /// deprecation notes as asides.
    Html,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PageKind {
    /// A container's page, by package index and container ID.
    Api,
    /// The Types page of a package.
    Types,
    /// A guide or another page made from a source file.
    Source,
}

/// A page being built.
pub(crate) struct Page {
    /// The page's path in the site: `api/server.md`.
    pub path: String,
    /// What links are computed from: the route for Starlight, the file path for GitHub.
    pub location: String,
    pub kind: PageKind,
    /// The package of an API or Types page.
    pub package: usize,
    /// The container of an API page.
    pub container: Option<String>,
    /// The file the page is made from; for an API page, the file of the container's docs.
    pub source: Option<String>,
    pub lines: Vec<String>,
    pub title: Option<String>,
    pub anchors: Vec<String>,
    /// Line index of each item heading, with the item's package and ID.
    pub items: Vec<(usize, usize, String)>,
    pub edit: bool,
    pub toc: Option<u8>,
    /// Whether the target writes the page (the Markdown target only links to guides).
    pub write: bool,
}

/// Targets of the `gloss:N` placeholders.
#[derive(Default)]
pub(crate) struct Pending {
    targets: Vec<(usize, String)>,
}

impl Pending {
    /// A placeholder for a link to an item; `fragment` gives `#anchor` instead of a route.
    fn link(&mut self, package: usize, id: &str, fragment: bool) -> String {
        let n = self.targets.len();
        self.targets.push((package, id.to_owned()));
        if fragment { format!("gloss:#{n}") } else { format!("gloss:{n}") }
    }
}

/// What a written destination resolves to.
pub(crate) struct Resolution {
    /// The new destination, or `None` to keep it as written.
    pub href: Option<String>,
    pub target: Option<LinkTarget>,
}

impl Resolution {
    fn keep() -> Resolution {
        Resolution { href: None, target: None }
    }
}

/// Everything about the pages of one site.
pub(crate) struct Builder<'m> {
    pub style: Style,
    pub plans: Vec<Plan<'m>>,
    pub pages: Vec<Page>,
    by_path: BTreeMap<String, usize>,
    by_lower: BTreeMap<String, usize>,
    by_source: BTreeMap<String, usize>,
    /// Where each shown item is: its page, and its anchor unless it is the page's container.
    item_at: BTreeMap<(usize, String), (usize, Option<String>)>,
    pending: Pending,
    pub routes: BTreeSet<String>,
    pub guides: Option<String>,
    pub source_url: Option<String>,
    pub version: Option<String>,
    pub details: String,
    pub links: Vec<LinkFact>,
}

impl<'m> Builder<'m> {
    pub fn new(style: Style, models: &[&'m PackageModel], api_folder: &str) -> Builder<'m> {
        let api_folder = api_folder.trim_matches('/');
        let plans: Vec<Plan<'m>> = models
            .iter()
            .map(|model| {
                let folder = if models.len() > 1 {
                    format!("{api_folder}/{}", text::slug(short_name(&model.name)))
                } else {
                    api_folder.to_owned()
                };
                Plan::new(model, folder)
            })
            .collect();
        let version = models.iter().find_map(|model| model.version.clone());
        Builder {
            style,
            plans,
            pages: Vec::new(),
            by_path: BTreeMap::new(),
            by_lower: BTreeMap::new(),
            by_source: BTreeMap::new(),
            item_at: BTreeMap::new(),
            pending: Pending::default(),
            routes: BTreeSet::new(),
            guides: None,
            source_url: None,
            version,
            details: "gloss-details".to_owned(),
            links: Vec::new(),
        }
    }

    /// Adds a page; an error when its path is taken.
    pub fn add(&mut self, page: Page) -> Result<usize, String> {
        if let Some(&existing) = self.by_path.get(&page.path) {
            let other = &self.pages[existing];
            return Err(format!(
                "two pages would be written to `{}`: {} and {}",
                page.path,
                describe(other),
                describe(&page)
            ));
        }
        let index = self.pages.len();
        self.by_path.insert(page.path.clone(), index);
        self.by_lower.entry(page.path.to_lowercase()).or_insert(index);
        if page.kind == PageKind::Source
            && let Some(source) = &page.source
        {
            self.by_source.insert(source.clone(), index);
        }
        self.pages.push(page);
        Ok(index)
    }

    /// Registers the API and Types pages of every package.
    pub fn add_api_pages(&mut self, location: &dyn Fn(&str) -> String) -> Result<(), String> {
        let mut new = Vec::new();
        for (package, plan) in self.plans.iter().enumerate() {
            for (item, path) in &plan.pages {
                new.push(Page {
                    location: location(path),
                    path: path.clone(),
                    kind: PageKind::Api,
                    package,
                    container: Some(item.id.clone()),
                    source: api::source_of(item).map(str::to_owned),
                    lines: Vec::new(),
                    title: None,
                    anchors: Vec::new(),
                    items: Vec::new(),
                    edit: true,
                    toc: Some(2),
                    write: true,
                });
            }
            if let Some(path) = &plan.types_page {
                new.push(Page {
                    location: location(path),
                    path: path.clone(),
                    kind: PageKind::Types,
                    package,
                    container: None,
                    source: plan.types.first().and_then(|item| api::source_of(item)).map(str::to_owned),
                    lines: Vec::new(),
                    title: None,
                    anchors: Vec::new(),
                    items: Vec::new(),
                    edit: true,
                    toc: Some(2),
                    write: true,
                });
            }
        }
        for page in new {
            self.add(page)?;
        }
        Ok(())
    }

    /// Registers the guides and the configured `pages`; a renamed guide keeps only its new name.
    pub fn add_source_pages(
        &mut self,
        pages: &BTreeMap<String, PageSource>,
        sources: &Sources,
        no_edit: &[String],
        write: bool,
        location: &dyn Fn(&str, &str) -> String,
    ) -> Result<(), String> {
        let renamed: BTreeSet<&str> = pages.values().map(PageSource::source).collect();
        for (path, page) in pages {
            let path = page_path(path)?;
            let source = page.source().replace('\\', "/");
            if !sources.texts.contains_key(&source) {
                return Err(format!("the source of page `{path}`, {source}, was not read"));
            }
            let edit = page.edit() && !edit_blocked(&source, no_edit);
            self.add(Page {
                location: location(&path, &source),
                path: path.clone(),
                kind: PageKind::Source,
                package: 0,
                container: None,
                source: Some(source),
                lines: Vec::new(),
                title: None,
                anchors: Vec::new(),
                items: Vec::new(),
                edit,
                toc: page.toc(),
                write,
            })?;
        }
        if let Some(guides) = &self.guides.clone() {
            let prefix = format!("{guides}/");
            for source in sources.texts.keys() {
                let Some(path) = source.strip_prefix(&prefix) else { continue };
                if !path.ends_with(".md") || renamed.contains(source.as_str()) {
                    continue;
                }
                let edit = !edit_blocked(source, no_edit);
                self.add(Page {
                    location: location(path, source),
                    path: path.to_owned(),
                    kind: PageKind::Source,
                    package: 0,
                    container: None,
                    source: Some(source.clone()),
                    lines: Vec::new(),
                    title: None,
                    anchors: Vec::new(),
                    items: Vec::new(),
                    edit,
                    toc: None,
                    write,
                })?;
            }
        }
        Ok(())
    }

    /// Pass 1 for API and Types pages.
    pub fn render_api(&mut self, types_intro: Option<&str>, index_page: Option<&str>) {
        for index in 0..self.pages.len() {
            let page = &self.pages[index];
            if page.kind == PageKind::Source {
                continue;
            }
            let package = page.package;
            let plan = &self.plans[package];
            let mut writer = ApiWriter {
                style: self.style,
                details: &self.details,
                plans: &self.plans,
                package,
                pending: &mut self.pending,
                lines: Vec::new(),
                items: Vec::new(),
            };
            match page.kind {
                PageKind::Api => {
                    let Some(container) = page.container.as_deref().and_then(|id| plan.model.get(id)) else {
                        continue;
                    };
                    let index_link = index_page.map(|index| text::relative(index, text::parent(&page.path)));
                    writer.container_page(container, index_link.as_deref());
                }
                PageKind::Types => writer.types_page(types_intro),
                PageKind::Source => {}
            }
            let (lines, items) = (writer.lines, writer.items);
            self.pages[index].lines = lines;
            self.pages[index].items = items;
        }
    }

    /// Pass 1 for pages made from source files.
    pub fn render_sources(&mut self, sources: &Sources, overview: &[String]) {
        for index in 0..self.pages.len() {
            if self.pages[index].kind != PageKind::Source {
                continue;
            }
            let Some(source) = self.pages[index].source.clone() else { continue };
            let Some(raw) = sources.texts.get(&source) else { continue };
            let mut body = text::normalize_newlines(raw);
            if let Some(version) = &self.version {
                body = body.replace("{{version}}", version);
            }
            let body = convert::strip_frontmatter(&body);
            let mut lines: Vec<String> = Vec::new();
            for line in body.split('\n') {
                if line.trim() == API_PAGES_MARKER {
                    lines.extend(overview.iter().cloned());
                } else {
                    lines.push(line.to_owned());
                }
            }
            let body = convert::drop_hidden_lines(&lines.join("\n"));
            let body = match self.style {
                Style::Starlight | Style::Html => convert::admonitions(&body, &self.details),
                Style::Github => body,
                Style::Pesde => convert::github_admonitions(&body),
            };
            let body = convert::unescape_code_pipes(&body);
            self.pages[index].lines = body.split('\n').map(str::to_owned).collect();
        }
    }

    /// Gives every heading its anchor and records where each item is.
    pub fn anchor(&mut self) {
        let style = match self.style {
            Style::Starlight | Style::Html => AnchorStyle::Starlight,
            Style::Github | Style::Pesde => AnchorStyle::Github,
        };
        for index in 0..self.pages.len() {
            let page = &mut self.pages[index];
            let headings = convert::anchor_headings(&mut page.lines, style);
            page.title = headings.title.clone();
            let mut anchors = headings.anchors.clone();
            for id in convert::html_ids(&page.lines) {
                if !anchors.contains(&id) {
                    anchors.push(id);
                }
            }
            page.anchors = anchors;
            let by_line: BTreeMap<usize, &String> = headings.by_line.iter().map(|(line, id)| (*line, id)).collect();
            for (line, package, id) in &page.items {
                if let Some(anchor) = by_line.get(line) {
                    self.item_at.insert((*package, id.clone()), (index, Some((*anchor).clone())));
                }
            }
            if page.kind == PageKind::Api
                && let Some(container) = &page.container
            {
                self.item_at.insert((page.package, container.clone()), (index, None));
            }
        }
        // Types behind a class, and containers shown inside another page.
        for (package, plan) in self.plans.iter().enumerate() {
            for (class, ty) in &plan.model.class_types {
                if let Some(at) = self.item_at.get(&(package, class.clone())).cloned() {
                    self.item_at.entry((package, ty.clone())).or_insert(at);
                }
            }
            for (inner, (host, _)) in &plan.inlined {
                let mut host = *host;
                for _ in 0..16 {
                    match plan.inlined.get(host) {
                        Some((next, _)) => host = next,
                        None => break,
                    }
                }
                if let Some(&(page, _)) = self.item_at.get(&(package, host.to_owned())) {
                    self.item_at.entry((package, (*inner).to_owned())).or_insert((page, None));
                }
            }
        }
    }

    /// Pass 2: links.
    pub fn link(&mut self) {
        for index in 0..self.pages.len() {
            if !self.pages[index].write {
                continue;
            }
            let mut lines = std::mem::take(&mut self.pages[index].lines);
            convert::rewrite_links(&mut lines, &mut |dest, _| self.resolve(index, dest).href);
            if self.pages[index].kind == PageKind::Source {
                let mut fences = Fences::default();
                for line in lines.iter_mut() {
                    if fences.line(line) {
                        continue;
                    }
                    if let Some(new) = self.symbol_line(index, line) {
                        *line = new;
                    }
                }
            }
            convert::table_pipes(&mut lines);
            self.pages[index].lines = lines;
        }
    }

    /// The links written in each page source, resolved, for `gloss check`.
    pub fn collect_links(&mut self, sources: &Sources) {
        let mut found = Vec::new();
        for (index, page) in self.pages.iter().enumerate() {
            if page.kind != PageKind::Source {
                continue;
            }
            let Some(source) = &page.source else { continue };
            if is_absolute(source) {
                continue;
            }
            let Some(raw) = sources.texts.get(source) else { continue };
            let body = text::normalize_newlines(raw);
            let skip = body.len() - convert::strip_frontmatter(&body).len();
            let first = body[..skip].matches('\n').count();
            let mut fences = Fences::default();
            for (n, line) in body[skip..].split('\n').enumerate() {
                if fences.line(line) {
                    continue;
                }
                let line_number = (first + n + 1) as u32;
                for link in md::inline_links(line) {
                    let written = &line[link.dest.clone()];
                    if let Some(target) = self.resolve(index, written).target {
                        found.push(LinkFact { file: source.clone(), line: line_number, written: written.to_owned(), target });
                    }
                }
                for link in md::symbol_links(line) {
                    let target = match self.find_symbol(&link.text) {
                        Some((package, item)) => match self.item_at.get(&(package, item.id.clone())) {
                            Some((page, anchor)) => {
                                LinkTarget::Page { page: self.pages[*page].path.clone(), anchor: anchor.clone() }
                            }
                            None => continue,
                        },
                        None => LinkTarget::Symbol { text: md::symbol_text(&link.text).to_owned() },
                    };
                    found.push(LinkFact { file: source.clone(), line: line_number, written: link.text.clone(), target });
                }
            }
        }
        // Page links in shown docs, resolved from their page; the model checks symbol links.
        for (index, page) in self.pages.iter().enumerate() {
            if !page.write || page.kind == PageKind::Source {
                continue;
            }
            let mut shown: Vec<(usize, &str, bool)> =
                page.items.iter().map(|(_, package, id)| (*package, id.as_str(), false)).collect();
            if page.kind == PageKind::Api
                && let Some(container) = &page.container
            {
                shown.push((page.package, container.as_str(), true));
            }
            for (package, id, is_container) in shown {
                let Some(plan) = self.plans.get(package) else { continue };
                // A class with no docs of its own shows its type's, which hold the links.
                let Some(item) = plan.model.get(id).map(|item| plan.model.docs_of(item)) else { continue };
                for text in shown_texts(item, page.kind, is_container) {
                    for written in page_links(text) {
                        let Some(target) = self.resolve(index, &written).target else { continue };
                        let Some((file, line)) = link_origin(item, &written) else { continue };
                        found.push(LinkFact { file, line, written, target });
                    }
                }
            }
        }
        self.links = found;
    }

    /// Replaces the symbol links on a guide line that name a shown item.
    fn symbol_line(&self, from: usize, line: &str) -> Option<String> {
        self.symbols_in(line, &|page, anchor| self.href(from, page, "", anchor))
    }

    /// Replaces the symbol links in a line that name a shown item; `None` when there are none.
    /// `href` makes each destination from a page and an anchor.
    pub(crate) fn symbols_in(&self, line: &str, href: &dyn Fn(usize, Option<&str>) -> String) -> Option<String> {
        if !line.contains('[') {
            return None;
        }
        let links = md::symbol_links(line);
        let mut out = String::with_capacity(line.len() + 32);
        let mut copied = 0;
        for link in links {
            let Some((package, item)) = self.find_symbol(&link.text) else { continue };
            let Some((page, anchor)) = self.item_at.get(&(package, item.id.clone())) else { continue };
            let href = href(*page, anchor.as_deref());
            out.push_str(&line[copied..link.range.start]);
            out.push_str(&format!("[`{}`]({href})", api::link_display(&link.text, item)));
            copied = link.range.end;
        }
        if copied == 0 {
            return None;
        }
        out.push_str(&line[copied..]);
        Some(out)
    }

    /// The item a symbol link names, in the first package that has it.
    fn find_symbol(&self, written: &str) -> Option<(usize, &'m Item)> {
        let text = md::symbol_text(written);
        self.plans.iter().enumerate().find_map(|(package, plan)| {
            let id = plan.model.resolve_link(text)?;
            Some((package, plan.model.get(id)?))
        })
    }

    /// Where a destination written on page `from` goes.
    pub fn resolve(&self, from: usize, dest: &str) -> Resolution {
        if let Some(rest) = dest.strip_prefix("gloss:") {
            let (fragment, n) = match rest.strip_prefix('#') {
                Some(n) => (true, n),
                None => (false, rest),
            };
            let Some((package, id)) = n.parse::<usize>().ok().and_then(|n| self.pending.targets.get(n)) else {
                return Resolution::keep();
            };
            let href = match self.item_at.get(&(*package, id.clone())) {
                Some((_, anchor)) if fragment => format!("#{}", anchor.clone().unwrap_or_default()),
                Some((page, anchor)) => self.href(from, *page, "", anchor.as_deref()),
                // Not shown anywhere: the top of the page.
                None => "#".to_owned(),
            };
            return Resolution { href: Some(href), target: None };
        }
        if has_scheme(dest) || dest.starts_with("//") {
            return Resolution::keep();
        }
        let (path, query, fragment) = split_dest(dest);
        let page = &self.pages[from];
        if path.is_empty() {
            // `#anchor` stays as written unless the anchor is there only in another case.
            let Some(fragment) = fragment else { return Resolution::keep() };
            let anchor = self.match_anchor(from, fragment);
            let href = (anchor != fragment).then(|| format!("{query}#{anchor}"));
            let target = Some(LinkTarget::Page { page: page.path.clone(), anchor: Some(anchor) });
            return Resolution { href, target };
        }
        if let Some(absolute) = path.strip_prefix('/') {
            // Made relative, so the site also works under a base path.
            if let Some(target) = self.page_named(absolute, true) {
                return self.to_page(from, target, query, fragment);
            }
            let route = absolute.trim_end_matches('/');
            if self.routes.contains(route) || absolute.is_empty() {
                if self.style == Style::Html {
                    let mut href = text::relative(route, &page.location);
                    href.push('/');
                    return Resolution { href: Some(with_tail(href, query, fragment)), target: None };
                }
                return Resolution::keep();
            }
            return Resolution { href: None, target: Some(LinkTarget::Missing { path: path.to_owned() }) };
        }
        // From a page source: relative to the source file first.
        let mut in_repo = None;
        if page.kind == PageKind::Source
            && let Some(source) = &page.source
            && !is_absolute(source)
            && let Some(resolved) = text::join(text::parent(source), path)
        {
            if let Some(target) = self.source_page(&resolved) {
                return self.to_page(from, target, query, fragment);
            }
            in_repo = Some(resolved);
        }
        // Then relative to the page.
        let resolved = text::join(text::parent(&page.path), path);
        if let Some(resolved) = &resolved {
            if let Some(target) = self.page_named(resolved, false) {
                return self.to_page(from, target, query, fragment);
            }
            let bare = resolved.trim_end_matches('/');
            let bare = bare.strip_suffix(".md").unwrap_or(bare);
            if self.routes.contains(bare) {
                let href = match self.style {
                    Style::Starlight | Style::Html => {
                        let mut href = text::relative(bare, &page.location);
                        href.push('/');
                        href
                    }
                    Style::Github | Style::Pesde => return Resolution::keep(),
                };
                return Resolution { href: Some(with_tail(href, query, fragment)), target: None };
            }
        }
        if let Some(file) = in_repo {
            let in_guides = self.guides.as_deref().is_some_and(|guides| file.starts_with(&format!("{guides}/")));
            // A guide link to a `.md` file that is not a guide names a missing page.
            let target = if in_guides && file.ends_with(".md") {
                Some(LinkTarget::Missing { path: resolved.clone().unwrap_or_else(|| path.to_owned()) })
            } else {
                Some(LinkTarget::File { path: file.clone() })
            };
            // The built-in site copies images and other media it links to.
            if self.style == Style::Html && is_media(&file) {
                let href = text::relative(&format!("{MEDIA_FOLDER}/{file}"), &page.location);
                return Resolution { href: Some(with_tail(href, query, fragment)), target };
            }
            if !in_guides && let Some(url) = &self.source_url {
                return Resolution { href: Some(with_tail(format!("{url}{file}"), query, fragment)), target };
            }
            if self.style == Style::Github {
                let href = text::relative(&file, text::parent(&page.location));
                return Resolution { href: Some(with_tail(href, query, fragment)), target };
            }
            return Resolution { href: self.unresolved_href(from, path, query, fragment), target };
        }
        let target = Some(LinkTarget::Missing { path: resolved.unwrap_or_else(|| path.to_owned()) });
        Resolution { href: self.unresolved_href(from, path, query, fragment), target }
    }

    /// A link to a page, with its anchor matched to the page's anchors.
    fn to_page(&self, from: usize, target: usize, query: &str, fragment: Option<&str>) -> Resolution {
        let anchor = fragment.map(|written| self.match_anchor(target, written));
        let target_fact = LinkTarget::Page { page: self.pages[target].path.clone(), anchor: anchor.clone() };
        if self.style == Style::Pesde && !self.pages[target].write {
            // Not in the docs: its source at `source-url`, else as written.
            let href = match (&self.source_url, &self.pages[target].source) {
                (Some(url), Some(source)) if !is_absolute(source) => {
                    Some(with_tail(format!("{url}{source}"), query, anchor.as_deref()))
                }
                _ => None,
            };
            return Resolution { href, target: Some(target_fact) };
        }
        let href = if from == target && query.is_empty() {
            match (self.style, &anchor) {
                (Style::Github | Style::Pesde | Style::Html, Some(anchor)) => format!("#{anchor}"),
                _ => self.href(from, target, query, anchor.as_deref()),
            }
        } else {
            self.href(from, target, query, anchor.as_deref())
        };
        Resolution { href: Some(href), target: Some(target_fact) }
    }

    /// The anchor on page `target` a fragment means: as written, lowercased or slugged.
    fn match_anchor(&self, target: usize, written: &str) -> String {
        let anchors = &self.pages[target].anchors;
        if anchors.iter().any(|anchor| anchor == written) {
            return written.to_owned();
        }
        for candidate in [written.to_lowercase(), text::slug(written), text::heading_slug(written)] {
            if anchors.contains(&candidate) {
                return candidate;
            }
        }
        written.to_owned()
    }

    /// The destination of a link from page `from` to page `to`.
    pub fn href(&self, from: usize, to: usize, query: &str, anchor: Option<&str>) -> String {
        let from_page = &self.pages[from];
        let to_page = &self.pages[to];
        let base = match self.style {
            // A link to an anchor on the same page is the anchor alone.
            Style::Html if from == to && query.is_empty() && anchor.is_some() => String::new(),
            Style::Starlight | Style::Html => {
                let mut href = text::relative(&to_page.location, &from_page.location);
                if !href.ends_with('/') {
                    href.push('/');
                }
                href
            }
            Style::Github | Style::Pesde if from == to => String::new(),
            Style::Github | Style::Pesde => text::relative(&to_page.location, text::parent(&from_page.location)),
        };
        with_tail(base, query, anchor)
    }

    /// A relative destination that names no page, made relative to the page's route.
    fn unresolved_href(&self, from: usize, path: &str, query: &str, fragment: Option<&str>) -> Option<String> {
        if !matches!(self.style, Style::Starlight | Style::Html) {
            return None;
        }
        let page = &self.pages[from];
        let original = text::join(text::parent(&page.path), path)?;
        let mut href = text::relative(&original, &page.location);
        if path.ends_with('/') && !href.ends_with('/') {
            href.push('/');
        }
        Some(with_tail(href, query, fragment))
    }

    /// The page made from a source file: the file, `<path>.md`, or `<path>/index.md`.
    fn source_page(&self, path: &str) -> Option<usize> {
        let bare = path.trim_end_matches('/');
        [bare.to_owned(), format!("{bare}.md"), format!("{bare}/index.md")]
            .iter()
            .find_map(|candidate| self.by_source.get(candidate).copied())
    }

    /// The page at a site path, `<path>.md` or `<path>/index.md`, in any case with `ignore_case`.
    /// Relative links match case: `SECURITY.md` is a repo file, not the page `security.md`.
    fn page_named(&self, path: &str, ignore_case: bool) -> Option<usize> {
        let bare = path.trim_end_matches('/');
        let candidates = if bare.is_empty() {
            vec!["index.md".to_owned()]
        } else {
            vec![bare.to_owned(), format!("{bare}.md"), format!("{bare}/index.md")]
        };
        candidates
            .iter()
            .find_map(|candidate| self.by_path.get(candidate).copied())
            .or_else(|| {
                ignore_case
                    .then(|| candidates.iter().find_map(|candidate| self.by_lower.get(&candidate.to_lowercase()).copied()))
                    .flatten()
            })
    }

    /// The facts `gloss check` reads.
    pub fn page_facts(&self) -> Vec<PageFact> {
        self.pages
            .iter()
            .map(|page| PageFact { page: page.path.clone(), source: page.source.clone(), anchors: page.anchors.clone() })
            .collect()
    }

    /// The API pages, not Types, in sidebar order: `order`'s entries, then the rest.
    pub fn ordered(&self, order: &[OrderEntry]) -> Vec<Entry> {
        let api: Vec<usize> =
            (0..self.pages.len()).filter(|&index| self.pages[index].kind == PageKind::Api).collect();
        let mut used: BTreeSet<usize> = BTreeSet::new();
        let find = |name: &str, used: &mut BTreeSet<usize>| -> Option<usize> {
            let found = api.iter().copied().find(|&index| {
                let page = &self.pages[index];
                !used.contains(&index)
                    && page.container.as_deref().is_some_and(|id| {
                        id == name || self.plans[page.package].model.get(id).is_some_and(|item| item.name == name)
                    })
            })?;
            used.insert(found);
            Some(found)
        };
        let mut out = Vec::new();
        for entry in order {
            match entry {
                OrderEntry::Page(name) => {
                    if let Some(index) = find(name, &mut used) {
                        out.push(Entry::Page(index));
                    }
                }
                OrderEntry::Section(section) => {
                    let pages: Vec<usize> = section.classes.iter().filter_map(|name| find(name, &mut used)).collect();
                    if !pages.is_empty() {
                        out.push(Entry::Section {
                            label: section.section.clone(),
                            collapsed: section.collapsed,
                            summary: section.summary.clone(),
                            pages,
                        });
                    }
                }
            }
        }
        for index in api {
            if !used.contains(&index) {
                out.push(Entry::Page(index));
            }
        }
        out
    }

    /// A container page's label: its container's name.
    pub fn label(&self, index: usize) -> String {
        self.container(index)
            .map(|item| item.name.clone())
            .or_else(|| self.pages[index].title.clone())
            .unwrap_or_else(|| self.pages[index].path.clone())
    }

    /// The container of an API page.
    pub fn container(&self, index: usize) -> Option<&'m Item> {
        let page = &self.pages[index];
        page.container.as_deref().and_then(|id| self.plans[page.package].model.get(id))
    }

    /// The item whose docs a page's container shows ([`PackageModel::docs_of`]).
    pub fn container_docs(&self, index: usize) -> Option<&'m Item> {
        let model = self.plans[self.pages[index].package].model;
        self.container(index).map(|container| model.docs_of(container))
    }

    /// The anchor of a shown item, when it has a heading of its own.
    pub fn anchor_of(&self, package: usize, id: &str) -> Option<String> {
        self.item_at.get(&(package, id.to_owned())).and_then(|(_, anchor)| anchor.clone())
    }

    /// Where a shown item is: its page, and its anchor unless it is the page's container.
    pub fn place_of(&self, package: usize, id: &str) -> Option<(usize, Option<&str>)> {
        self.item_at.get(&(package, id.to_owned())).map(|(page, anchor)| (*page, anchor.as_deref()))
    }

    /// The page at a site path, as the pages name it: `api/server.md`.
    pub fn page_at(&self, path: &str) -> Option<usize> {
        self.by_path.get(path).copied()
    }

    /// The overview rows for [`API_PAGES_MARKER`], linked from `from` (a page path).
    pub fn overview(&self, from: &str, order: &[OrderEntry]) -> Vec<String> {
        let link = |index: usize| {
            let page = &self.pages[index];
            format!("[{}]({})", self.label(index), text::relative(&page.path, text::parent(from)))
        };
        let mut rows = Vec::new();
        for entry in self.ordered(order) {
            match entry {
                Entry::Page(index) => {
                    let page = &self.pages[index];
                    let plan = &self.plans[page.package];
                    let summary = page
                        .container
                        .as_deref()
                        .and_then(|id| plan.model.get(id))
                        .map(|container| summary_cell(plan.model.docs_of(container)))
                        .unwrap_or_default();
                    let summary = if summary.is_empty() { " ".to_owned() } else { summary };
                    rows.push(format!("| {} | {summary} |", link(index)));
                }
                Entry::Section { label, summary, pages, .. } => {
                    let links: Vec<String> = pages.iter().map(|&index| link(index)).collect();
                    let lead = summary.map(|summary| format!("{summary} ")).unwrap_or_default();
                    rows.push(format!("| {label} | {lead}{}. |", links.join(", ")));
                }
            }
        }
        rows
    }
}

/// One sidebar entry.
pub(crate) enum Entry {
    Page(usize),
    Section { label: String, collapsed: bool, summary: Option<String>, pages: Vec<usize> },
}

/// Writes the lines of API and Types pages.
struct ApiWriter<'a, 'm> {
    style: Style,
    /// The class of collapsible notes.
    details: &'a str,
    plans: &'a [Plan<'m>],
    package: usize,
    pending: &'a mut Pending,
    lines: Vec<String>,
    items: Vec<(usize, usize, String)>,
}

impl<'m> ApiWriter<'_, 'm> {
    fn plan(&self) -> &Plan<'m> {
        &self.plans[self.package]
    }

    fn push(&mut self, line: impl Into<String>) {
        self.lines.push(line.into());
    }

    fn blank(&mut self) {
        self.lines.push(String::new());
    }

    /// A heading for an item, with its anchor for Starlight.
    fn item_heading(&mut self, level: usize, label: &str, anchor: &str, id: &str) {
        let hashes = "#".repeat(level);
        let line = match self.style {
            Style::Starlight | Style::Html => format!("{hashes} {label} {{#{anchor}}}"),
            Style::Github | Style::Pesde => format!("{hashes} {label}"),
        };
        self.items.push((self.lines.len(), self.package, id.to_owned()));
        self.push(line);
    }

    /// Pushes text that may hold several lines.
    fn push_text(&mut self, text: &str) {
        for line in text.split('\n') {
            self.lines.push(line.to_owned());
        }
    }

    fn container_page(&mut self, container: &'m Item, index_link: Option<&str>) {
        let plans = self.plans;
        let plan = &plans[self.package];
        let members = plan.members(container);
        self.push(format!("# {}", container.name));
        self.blank();
        if let Some(text) = prose_of(plan.model.docs_of(container)) {
            let text = self.prose(text);
            self.push_text(&text);
            self.blank();
        }
        let groups = api::group(&members);
        if members.len() >= 8 {
            self.push("## Find a member");
            self.blank();
            self.push("Choose a group, then follow a member link for its signature and behavior.");
            self.blank();
            for (name, list) in &groups {
                self.push(format!("**{name}**"));
                self.blank();
                let links: Vec<String> = list
                    .iter()
                    .map(|member| {
                        let href = self.pending.link(self.package, &member.item.id, true);
                        format!("[`{}`]({href})", member.path)
                    })
                    .collect();
                self.push(links.join(" · "));
                self.blank();
            }
        }
        if members.is_empty() {
            let line = match index_link {
                Some(index) => format!(
                    "`{}` has no members of its own. The [API overview]({index}) links the other pages.",
                    container.name
                ),
                None => format!("`{}` has no members of its own.", container.name),
            };
            self.push(line);
            self.blank();
        }
        for (name, list) in groups {
            self.push(format!("## {name}"));
            self.blank();
            for member in list {
                self.member(container, member);
            }
        }
    }

    fn member(&mut self, container: &'m Item, member: &Member<'m>) {
        let plans = self.plans;
        let plan = &plans[self.package];
        self.item_heading(3, &member.heading(), &member.anchor(), &member.item.id);
        self.blank();
        let badges = api::badges(member.item);
        if !badges.is_empty() {
            let line = match self.style {
                Style::Starlight | Style::Html => {
                    let pills: Vec<String> =
                        badges.iter().map(|badge| format!(r#"<span class="badge badge--{badge}">{badge}</span>"#)).collect();
                    format!(r#"<div class="badges">{}</div>"#, pills.join(" "))
                }
                Style::Github | Style::Pesde => {
                    badges.iter().map(|badge| format!("`{badge}`")).collect::<Vec<_>>().join(" ")
                }
            };
            self.push(line);
            self.blank();
        }
        let signature = plan.signature(container, member);
        let head = format!("{}{}{}", container.name, member.sep, member.path);
        if self.style == Style::Html {
            self.marked_signature(&signature, &head, &container.name);
        } else {
            self.signature_block(&signature);
            let refs = plan.type_refs(&signature, &head, &container.name);
            self.type_links(&refs);
        }
        if let Some(deprecated) = &member.item.attrs.deprecated {
            let mut note = "Deprecated".to_owned();
            if let Some(version) = &deprecated.version {
                note.push_str(&format!(" since {version}"));
            }
            let desc = deprecated.desc.as_deref().map(str::trim).filter(|desc| !desc.is_empty());
            if self.style == Style::Html {
                self.push(format!(":::caution[{note}]"));
                if let Some(desc) = desc {
                    let desc = self.prose(desc);
                    self.push_text(&desc);
                }
                self.push(":::");
                self.blank();
            } else {
                match desc {
                    Some(desc) => note = format!("**{note}.** {}", self.prose(desc)),
                    None => note = format!("**{note}.**"),
                }
                self.push_text(&note);
                self.blank();
            }
        }
        // A property holding a container with no docs of its own shows the container's.
        if let Some(text) = prose_of(plan.model.docs_of(member.item)) {
            let text = self.prose(text);
            self.push_text(&text);
            self.blank();
        }
    }

    /// A signature block for the built-in site, which links the type names in it: `head` is
    /// the text before the types, and types named `own` are the page's own.
    fn marked_signature(&mut self, signature: &str, head: &str, own: &str) {
        self.push(format!("```luau {SIGNATURE_MARK} head=\"{head}\" own=\"{own}\""));
        self.push(signature);
        self.push("```");
        self.blank();
    }

    fn signature_block(&mut self, signature: &str) {
        match self.style {
            Style::Starlight => {
                self.push(r#"<div class="api-signature">"#);
                self.blank();
                self.push("```lua wrap");
                self.push(signature);
                self.push("```");
                self.blank();
                self.push("</div>");
            }
            Style::Github => {
                self.push("```lua");
                self.push(signature);
                self.push("```");
            }
            Style::Pesde | Style::Html => {
                self.push("```luau");
                self.push(signature);
                self.push("```");
            }
        }
        self.blank();
    }

    fn type_links(&mut self, refs: &[&'m Item]) {
        if refs.is_empty() {
            return;
        }
        let links: Vec<String> = refs
            .iter()
            .map(|item| {
                let href = self.pending.link(self.package, &item.id, false);
                format!("[`{}`]({href})", item.name)
            })
            .collect();
        self.push(format!("Types: {}", links.join(", ")));
        self.blank();
    }

    fn types_page(&mut self, intro: Option<&str>) {
        self.push("# Types");
        self.blank();
        let intro = intro.unwrap_or("The named types that the signatures on the other API pages use.");
        self.push(intro.trim_end());
        self.blank();
        let groups = self.plan().type_groups();
        for (name, items) in groups {
            self.push(format!("## {name}"));
            self.blank();
            for item in items {
                self.type_entry(item);
            }
        }
    }

    fn type_entry(&mut self, item: &'m Item) {
        let plans = self.plans;
        let plan = &plans[self.package];
        let title = text::html_escape_text(&plan.type_title(item));
        self.item_heading(3, &title, &text::slug(&item.name), &item.id);
        self.blank();
        let described = item.fields.iter().any(|field| field.desc.as_deref().is_some_and(|desc| !desc.trim().is_empty()));
        if described {
            self.push("| Field | Type | What it is |");
            self.push("| --- | --- | --- |");
            for field in &item.fields {
                let cell = match field.ty.as_deref() {
                    Some(ty) => match plan.type_target(ty) {
                        Some(target) => {
                            let href = self.pending.link(self.package, &target.id, false);
                            format!("[`{ty}`]({href})")
                        }
                        None => format!("`{ty}`"),
                    },
                    None => " ".to_owned(),
                };
                let desc = field.desc.as_deref().unwrap_or("").trim();
                let desc = self.prose(&desc.split_whitespace().collect::<Vec<_>>().join(" "));
                self.push(format!("| `{}` | {cell} | {} |", field.name, desc.replace('|', "\\|")));
            }
            self.blank();
        } else if let Some(declaration) = plan.type_declaration(item) {
            let head = format!("type {}", plan.type_title(item));
            if self.style == Style::Html {
                self.marked_signature(&declaration, &head, &item.name);
            } else {
                self.signature_block(&declaration);
                let refs = plan.type_refs(&declaration, &head, &item.name);
                self.type_links(&refs);
            }
        }
        if let Some(text) = prose_of(item) {
            let text = self.prose(text);
            self.push_text(&text);
            self.blank();
        }
    }

    /// Doc text for a page, with symbol links to shown items as placeholder links.
    fn prose(&mut self, text: &str) -> String {
        let text = text::normalize_newlines(text);
        let text = match self.style {
            Style::Starlight | Style::Html => convert::admonitions(&text, self.details),
            Style::Github | Style::Pesde => convert::github_admonitions(&text),
        };
        let mut fences = Fences::default();
        let mut out: Vec<String> = Vec::new();
        for line in text.split('\n') {
            if fences.line(line) || !line.contains('[') {
                out.push(md::unescape_code_pipes(line));
                continue;
            }
            let mut converted = String::with_capacity(line.len() + 16);
            let mut copied = 0;
            for link in md::symbol_links(line) {
                let Some((package, item)) = self.find(&link.text) else { continue };
                let href = self.pending.link(package, &item.id, false);
                converted.push_str(&line[copied..link.range.start]);
                converted.push_str(&format!("[`{}`]({href})", api::link_display(&link.text, item)));
                copied = link.range.end;
            }
            converted.push_str(&line[copied..]);
            out.push(md::unescape_code_pipes(&converted));
        }
        out.join("\n")
    }

    /// A shown item a symbol link names: this package first, then the others.
    fn find(&self, written: &str) -> Option<(usize, &'m Item)> {
        let text = md::symbol_text(written);
        let order = std::iter::once(self.package).chain((0..self.plans.len()).filter(|&p| p != self.package));
        for package in order {
            let plan = &self.plans[package];
            let Some(item) = plan.model.resolve_link(text).and_then(|id| plan.model.get(id)) else { continue };
            if plan.shows(item) {
                return Some((package, item));
            }
        }
        None
    }
}

/// An item's docs for its page: the description, else the summary.
fn prose_of(item: &Item) -> Option<&str> {
    item.description
        .as_deref()
        .filter(|text| !text.trim().is_empty())
        .or_else(|| item.summary.as_deref().filter(|text| !text.trim().is_empty()))
}

/// The texts an API page shows for an item: its docs, deprecation note or field descriptions.
fn shown_texts(item: &Item, kind: PageKind, is_container: bool) -> Vec<&str> {
    let mut texts = Vec::new();
    match kind {
        PageKind::Types => texts.extend(item.fields.iter().filter_map(|field| field.desc.as_deref())),
        PageKind::Api if !is_container => {
            texts.extend(item.attrs.deprecated.as_ref().and_then(|deprecated| deprecated.desc.as_deref()));
        }
        _ => {}
    }
    texts.extend(prose_of(item));
    texts
}

/// The destinations of the inline links in Markdown text, outside code.
fn page_links(text: &str) -> Vec<String> {
    let text = text::normalize_newlines(text);
    let mut fences = Fences::default();
    let mut out = Vec::new();
    for line in text.split('\n') {
        if fences.line(line) {
            continue;
        }
        for link in md::inline_links(line) {
            out.push(line[link.dest].to_owned());
        }
    }
    out
}

/// The file and line of the comment holding a page link in an item's docs, else of its docs.
fn link_origin(item: &Item, written: &str) -> Option<(String, u32)> {
    let needle = format!("]({written})");
    let docs: Vec<&DocSource> = [&item.doc, &item.summary_comment].into_iter().flatten().collect();
    for doc in &docs {
        let block = &doc.block;
        if let Some(at) = block.description.split('\n').position(|line| line.contains(&needle)) {
            let line = block.description_lines.get(at).and_then(|&n| u32::try_from(n).ok()).unwrap_or(doc.line);
            return Some((doc.file.clone(), line));
        }
        for tag in &block.tags {
            let text = match &tag.kind {
                TagKind::Param { desc, .. }
                | TagKind::Return { desc, .. }
                | TagKind::Error { desc, .. }
                | TagKind::Field { desc, .. }
                | TagKind::Deprecated { desc, .. } => desc.as_deref(),
                _ => None,
            };
            if text.is_some_and(|text| text.contains(&needle))
                && let Ok(line) = u32::try_from(tag.line)
            {
                return Some((doc.file.clone(), line));
            }
        }
    }
    // A field documented by a comment of its own, in the type's code.
    if let Some(code) = &item.code {
        for field in &item.fields {
            if field.desc.as_deref().is_some_and(|desc| desc.contains(&needle))
                && let Some(line) = field.line
            {
                return Some((code.file.clone(), line));
            }
        }
    }
    let first = docs.first()?;
    Some((first.file.clone(), first.line))
}

/// A container's overview-table cell: the first sentence of its docs, `|` escaped.
fn summary_cell(item: &Item) -> String {
    let Some(text) = prose_of(item) else { return String::new() };
    let first = text::normalize_newlines(text);
    let first = first.split("\n\n").next().unwrap_or("");
    if first.trim_start().starts_with("```") {
        return String::new();
    }
    text::first_sentence(first).replace('|', "\\|")
}

/// Builds the Starlight pages.
pub fn starlight(config: &StarlightConfig, models: &[&PackageModel], sources: &Sources) -> Result<Output, String> {
    let dir = output_folder(&config.dir, "[output.starlight] dir")?;
    let mut builder = site(config, models, sources)?;
    let api_folder = config.api.trim_matches('/');
    let index_page = format!("{api_folder}/index.md");
    let has_index = config.pages.contains_key(&index_page);
    builder.collect_links(sources);
    builder.link();

    let mut files = Vec::new();
    for page in &builder.pages {
        let content = assemble(config, sources, page);
        files.push(OutFile { path: format!("{dir}/{}", page.path), content });
    }
    if let Some(sidebar) = &config.sidebar {
        let path = output_file(sidebar, "[output.starlight] sidebar")?;
        files.push(OutFile { path, content: sidebar_json(&builder, config, has_index.then_some(index_page.as_str())) });
    }
    if let Some(llms) = &config.llms {
        let path = output_file(llms, "[output.starlight] llms")?;
        files.push(OutFile { path, content: llms::starlight(&builder, config, &sources.descriptions) });
    }
    Ok(Output { files, pages: builder.page_facts(), links: builder.links })
}

/// The Starlight site with every page rendered and anchored, links still as written.
pub(crate) fn site<'m>(
    config: &StarlightConfig,
    models: &[&'m PackageModel],
    sources: &Sources,
) -> Result<Builder<'m>, String> {
    site_styled(Style::Starlight, config, models, sources)
}

/// [`site`] in another style that uses Starlight's routes and anchors.
pub(crate) fn site_styled<'m>(
    style: Style,
    config: &StarlightConfig,
    models: &[&'m PackageModel],
    sources: &Sources,
) -> Result<Builder<'m>, String> {
    let selected = select(models, &config.packages)?;
    let mut builder = Builder::new(style, &selected, &config.api);
    builder.guides = sources.guides.clone();
    builder.source_url = config.source_url.clone();
    builder.routes = config.routes.iter().map(|route| route.trim_matches('/').to_owned()).collect();
    if let Some(details) = &config.details_class {
        builder.details = details.clone();
    }
    builder.add_api_pages(&|path| route(path))?;
    builder.add_source_pages(&config.pages, sources, &config.no_edit, true, &|path, _| route(path))?;

    let api_folder = config.api.trim_matches('/');
    let index_page = format!("{api_folder}/index.md");
    let has_index = config.pages.contains_key(&index_page);
    builder.render_api(config.types_intro.as_deref(), has_index.then_some(index_page.as_str()));
    let overview = builder.overview(&index_page, &config.order);
    builder.render_sources(sources, &overview);
    builder.anchor();
    Ok(builder)
}

/// A page's file: front matter, then the body.
fn assemble(config: &StarlightConfig, sources: &Sources, page: &Page) -> String {
    let title = page
        .title
        .clone()
        .unwrap_or_else(|| page.path.rsplit('/').next().unwrap_or(&page.path).trim_end_matches(".md").to_owned());
    let mut out = String::from("---\n");
    out.push_str(&format!("title: {}\n", text::json_string(&text::html_unescape(&title))));
    let edit = match (&config.edit_url, &page.source) {
        (Some(prefix), Some(source)) if page.edit && !is_absolute(source) => text::json_string(&format!("{prefix}{source}")),
        _ => "false".to_owned(),
    };
    out.push_str(&format!("editUrl: {edit}\n"));
    if let Some(level) = page.toc {
        out.push_str(&format!("tableOfContents: {{ minHeadingLevel: 2, maxHeadingLevel: {level} }}\n"));
    }
    if config.last_updated
        && let Some(date) = page.source.as_ref().and_then(|source| sources.dates.get(source))
    {
        out.push_str(&format!("lastUpdated: {date}\n"));
    }
    out.push_str("---\n");
    out.push_str(page.lines.join("\n").trim());
    out.push('\n');
    out
}

/// The sidebar file, `{ "version": ..., "api": [...] }`, indented by two spaces.
fn sidebar_json(builder: &Builder, config: &StarlightConfig, index_page: Option<&str>) -> String {
    let entry = |label: &str, slug: &str, indent: &str| {
        format!(
            "{indent}{{\n{indent}  \"label\": {},\n{indent}  \"slug\": {}\n{indent}}}",
            text::json_string(label),
            text::json_string(slug)
        )
    };
    let mut items: Vec<String> = Vec::new();
    if let Some(index) = index_page
        && let Some(&page) = builder.by_path.get(index)
    {
        let label = config.index_label.clone().or_else(|| builder.pages[page].title.clone()).unwrap_or_default();
        items.push(entry(&label, &builder.pages[page].location, "    "));
    }
    for item in builder.ordered(&config.order) {
        match item {
            Entry::Page(page) => items.push(entry(&builder.label(page), &builder.pages[page].location, "    ")),
            Entry::Section { label, collapsed, pages, .. } => {
                let inner: Vec<String> = pages
                    .iter()
                    .map(|&page| entry(&builder.label(page), &builder.pages[page].location, "        "))
                    .collect();
                items.push(format!(
                    "    {{\n      \"label\": {},\n      \"collapsed\": {collapsed},\n      \"items\": [\n{}\n      ]\n    }}",
                    text::json_string(&label),
                    inner.join(",\n")
                ));
            }
        }
    }
    for page in &builder.pages {
        if page.kind == PageKind::Types {
            let label = if builder.plans.len() > 1 {
                format!("Types ({})", short_name(&builder.plans[page.package].model.name))
            } else {
                "Types".to_owned()
            };
            items.push(entry(&label, &page.location, "    "));
        }
    }
    let mut out = String::from("{\n");
    if let Some(version) = &builder.version {
        out.push_str(&format!("  \"version\": {},\n", text::json_string(version)));
    }
    if items.is_empty() {
        out.push_str("  \"api\": []\n}\n");
    } else {
        out.push_str(&format!("  \"api\": [\n{}\n  ]\n}}\n", items.join(",\n")));
    }
    out
}

/// The packages that get pages: those `wanted` names, by full or short name, else all.
pub fn select<'m>(models: &[&'m PackageModel], wanted: &[String]) -> Result<Vec<&'m PackageModel>, String> {
    if wanted.is_empty() {
        return Ok(models.to_vec());
    }
    let mut out = Vec::new();
    for name in wanted {
        let found = models.iter().find(|model| {
            model.name.eq_ignore_ascii_case(name) || short_name(&model.name).eq_ignore_ascii_case(name)
        });
        match found {
            Some(model) => out.push(*model),
            None => {
                let names: Vec<&str> = models.iter().map(|model| model.name.as_str()).collect();
                return Err(format!("no package named `{name}` to write pages for; found: {}", names.join(", ")));
            }
        }
    }
    Ok(out)
}

/// `signet` for `ericplane/signet`.
pub(crate) fn short_name(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

/// A page's route: `guide` for `guide.md` or `guide/index.md`, empty for `index.md`.
pub(crate) fn route(page: &str) -> String {
    let name = page.strip_suffix(".md").unwrap_or(page);
    if name == "index" {
        return String::new();
    }
    name.strip_suffix("/index").unwrap_or(name).to_owned()
}

/// A page path from the config: relative, `/` separators, ending in `.md`.
fn page_path(path: &str) -> Result<String, String> {
    let path = path.trim().replace('\\', "/");
    let path = path.trim_start_matches("./");
    let inside = !path.is_empty()
        && !path.starts_with('/')
        && !path.contains(':')
        && path.split('/').all(|part| part != ".." && part != "." && !part.is_empty());
    if !inside || !path.ends_with(".md") {
        return Err(format!("page `{path}` must be a `.md` path inside the content folder, such as \"changelog.md\""));
    }
    Ok(path.to_owned())
}

/// An output folder or file from the config: inside the project, `/` separators.
pub(crate) fn output_folder(path: &str, what: &str) -> Result<String, String> {
    let normalized = path.trim().replace('\\', "/");
    let folder = normalized.trim_start_matches("./").trim_end_matches('/');
    let inside = !folder.is_empty()
        && folder != "."
        && !folder.starts_with('/')
        && !folder.contains(':')
        && folder.split('/').all(|part| part != ".." && !part.is_empty());
    if !inside {
        return Err(format!("{what} must be a path inside the project, not \"{path}\""));
    }
    Ok(folder.to_owned())
}

pub(crate) fn output_file(path: &str, what: &str) -> Result<String, String> {
    output_folder(path, what)
}

/// Whether a path is absolute: `/x`, `C:/x` or `C:\x`.
pub(crate) fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || path.starts_with('\\') || path.as_bytes().get(1) == Some(&b':')
}

/// Whether `no-edit` covers a source: the file itself, or a folder (ending in `/`) above it.
fn edit_blocked(source: &str, no_edit: &[String]) -> bool {
    no_edit.iter().any(|entry| {
        let entry = entry.replace('\\', "/");
        if entry.ends_with('/') { source.starts_with(&entry) } else { source == entry }
    })
}

/// `https:`, `mailto:` and other schemes.
pub(crate) fn has_scheme(dest: &str) -> bool {
    let Some(colon) = dest.find(':') else { return false };
    let scheme = &dest[..colon];
    scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// A destination's path, query (with its `?`) and fragment.
pub(crate) fn split_dest(dest: &str) -> (&str, &str, Option<&str>) {
    let (before, fragment) = match dest.find('#') {
        Some(at) => (&dest[..at], Some(&dest[at + 1..])),
        None => (dest, None),
    };
    match before.find('?') {
        Some(at) => (&before[..at], &before[at..], fragment),
        None => (before, "", fragment),
    }
}

fn with_tail(mut href: String, query: &str, fragment: Option<&str>) -> String {
    href.push_str(query);
    if let Some(fragment) = fragment {
        href.push('#');
        href.push_str(fragment);
    }
    href
}

fn describe(page: &Page) -> String {
    match (&page.kind, &page.source, &page.container) {
        (PageKind::Api, _, Some(container)) => format!("the API page of `{container}`"),
        (PageKind::Types, _, _) => "the Types page".to_owned(),
        (_, Some(source), _) => source.clone(),
        _ => "a page".to_owned(),
    }
}

#[cfg(test)]
mod tests;
