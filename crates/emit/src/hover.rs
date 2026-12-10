//! Links in docs rewritten for hover text, such as the summary lines `gloss pack` writes.
//!
//! With the site's address they become absolute URLs; without one, or to nothing, plain text.

use std::ops::Range;

use gloss_model::PackageModel;

use crate::config::StarlightConfig;
use crate::site::{self, Builder};
use crate::{LinkTarget, Sources, api, md, text};

/// Rewrites the links in docs for reading away from the site.
pub struct HoverLinks<'m> {
    /// Every package, for symbol links.
    models: Vec<&'m PackageModel>,
    /// The site and its address, without a trailing `/`.
    site: Option<(Builder<'m>, String)>,
}

impl<'m> HoverLinks<'m> {
    /// Links as plain text. `models` are every package's, for symbol links.
    pub fn plain(models: &[&'m PackageModel]) -> HoverLinks<'m> {
        HoverLinks { models: models.to_vec(), site: None }
    }

    /// Links to the site `config` describes, or plain text when it has no address.
    /// `models` are every package's, not only the site's.
    pub fn new(
        config: &StarlightConfig,
        models: &[&'m PackageModel],
        sources: &Sources,
    ) -> Result<HoverLinks<'m>, String> {
        let address = config.site.as_deref().map(|site| site.trim().trim_end_matches('/')).unwrap_or_default();
        if address.is_empty() {
            return Ok(HoverLinks::plain(models));
        }
        let builder = site::site(config, models, sources)?;
        Ok(HoverLinks { models: models.to_vec(), site: Some((builder, address.to_owned())) })
    }

    /// The site's address, when links go there.
    pub fn address(&self) -> Option<&str> {
        self.site.as_ref().map(|(_, address)| address.as_str())
    }

    /// `text`, from the docs of item `id` in `package`, on one line with its links rewritten.
    /// Relative links resolve from the item's page; without one, only site-absolute links do.
    pub fn summary(&self, package: &str, id: Option<&str>, text: &str) -> String {
        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !line.contains('[') {
            return line;
        }
        let own = self.models.iter().position(|model| model.name == package);
        let from = self.site.as_ref().and_then(|(builder, _)| {
            let plan = builder.plans.iter().position(|plan| plan.model.name == package)?;
            builder.place_of(plan, id?).map(|(page, _)| page)
        });

        let mut pieces: Vec<(Range<usize>, String)> = Vec::new();
        for link in md::inline_links(&line) {
            let Some(open) = link.label.start.checked_sub(1) else { continue };
            // No `[` to start a label, or an image.
            if line.as_bytes()[open] != b'[' || line[..open].ends_with('!') {
                continue;
            }
            let (label, dest) = (&line[link.label.clone()], &line[link.dest.clone()]);
            let new = match self.url(dest, from) {
                Some(url) if url == dest => continue,
                Some(url) => format!("[{label}]({url})"),
                None => label.to_owned(),
            };
            pieces.push((open..link.dest.end + 1, new));
        }
        for link in md::symbol_links(&line) {
            let Some((name, url)) = self.symbol(&link.text, own) else { continue };
            let new = match url {
                Some(url) => format!("[`{name}`]({url})"),
                None => format!("`{name}`"),
            };
            pieces.push((link.range, new));
        }
        pieces.sort_by_key(|(range, _)| range.start);

        let mut out = String::with_capacity(line.len() + 64);
        let mut copied = 0;
        for (range, new) in pieces {
            if range.start < copied {
                continue;
            }
            out.push_str(&line[copied..range.start]);
            out.push_str(&new);
            copied = range.end;
        }
        out.push_str(&line[copied..]);
        out
    }

    /// A destination as an absolute URL, or `None` when it names nothing or there is no site.
    fn url(&self, dest: &str, from: Option<usize>) -> Option<String> {
        if site::has_scheme(dest) || dest.starts_with("//") {
            return Some(dest.to_owned());
        }
        let (builder, address) = self.site.as_ref()?;
        // A site-absolute link needs no page to start from.
        let from = from.or_else(|| (dest.starts_with('/') && !builder.pages.is_empty()).then_some(0))?;
        let (path, query, fragment) = site::split_dest(dest);
        let resolution = builder.resolve(from, dest);
        match resolution.target {
            Some(LinkTarget::Page { page, anchor }) => {
                let page = builder.page_at(&page)?;
                Some(page_url(address, &builder.pages[page].location, query, anchor.as_deref()))
            }
            Some(LinkTarget::File { .. }) => resolution.href.filter(|href| site::has_scheme(href)),
            Some(LinkTarget::Missing { .. } | LinkTarget::Symbol { .. }) => None,
            // Kept as written: the site's root, or a route the config lists.
            None if path.starts_with('/') => Some(format!("{address}{dest}")),
            None if path.is_empty() => Some(page_url(address, &builder.pages[from].location, query, fragment)),
            None => {
                let resolved = text::join(text::parent(&builder.pages[from].path), path)?;
                let route = resolved.trim_end_matches('/');
                Some(page_url(address, route.strip_suffix(".md").unwrap_or(route), query, fragment))
            }
        }
    }

    /// A symbol link's name and site URL; items the site shows win, then the link's own package.
    fn symbol(&self, written: &str, own: Option<usize>) -> Option<(String, Option<String>)> {
        let name = md::symbol_text(written);
        let order = own.into_iter().chain((0..self.models.len()).filter(|&package| Some(package) != own));
        let mut first = None;
        for package in order {
            let model = self.models[package];
            let Some(item) = model.resolve_link(name).and_then(|id| model.get(id)) else { continue };
            let shown = api::link_display(written, item);
            if let Some(url) = self.item_url(&model.name, &item.id) {
                return Some((shown, Some(url)));
            }
            first.get_or_insert((shown, None));
        }
        first
    }

    /// The URL of an item the site shows: its page, at its anchor.
    fn item_url(&self, package: &str, id: &str) -> Option<String> {
        let (builder, address) = self.site.as_ref()?;
        let plan = builder.plans.iter().position(|plan| plan.model.name == package)?;
        let (page, anchor) = builder.place_of(plan, id)?;
        Some(page_url(address, &builder.pages[page].location, "", anchor))
    }
}

/// The URL of the page at route `location` (empty for the root), with a trailing `/`.
fn page_url(address: &str, location: &str, query: &str, anchor: Option<&str>) -> String {
    let mut url = format!("{address}/");
    if !location.is_empty() {
        url.push_str(location);
        url.push('/');
    }
    url.push_str(query);
    if let Some(anchor) = anchor {
        url.push('#');
        url.push_str(anchor);
    }
    url
}
