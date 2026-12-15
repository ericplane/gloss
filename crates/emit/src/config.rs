//! The `[output.site]`, `[output.starlight]`, `[output.markdown]` and `[output.pesde]` tables of
//! `gloss.toml`.

use std::collections::BTreeMap;

use serde::Deserialize;

/// `[output.starlight]`: pages for an Astro Starlight site.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct StarlightConfig {
    /// Starlight's content folder: guides at its top, API pages under [`api`](Self::api).
    pub dir: String,
    /// The folder for API pages inside `dir`. Default `api`.
    #[serde(default = "default_api")]
    pub api: String,
    /// Packages that get API pages, by full or short name (default all); several get a folder each.
    #[serde(default)]
    pub packages: Vec<String>,
    /// Where to write the API sidebar as JSON, for `astro.config.mjs`.
    pub sidebar: Option<String>,
    /// Where to write `llms.txt`, an index of the pages and API members.
    pub llms: Option<String>,
    /// The published origin; when set, `llms.txt` links are absolute.
    pub site: Option<String>,
    /// The prefix of each page's edit link; the page's source path is appended.
    pub edit_url: Option<String>,
    /// The prefix for links from guides to repository files that are not pages.
    pub source_url: Option<String>,
    /// Stamp each page with the date of the last commit that touched its source.
    #[serde(default)]
    pub last_updated: bool,
    /// The class of collapsible notes (`??? note`). Default `gloss-details`.
    pub details_class: Option<String>,
    /// gloss owns `dir`: files there that it did not write are deleted.
    #[serde(default)]
    pub clean: bool,
    /// Site routes outside the content folder that guides may link to, such as `playground`.
    #[serde(default)]
    pub routes: Vec<String>,
    /// Sources whose pages get no edit link: a file, or a folder ending in `/`.
    #[serde(default)]
    pub no_edit: Vec<String>,
    /// The sidebar label of the API overview page, `api/index.md`. Default: its title.
    pub index_label: Option<String>,
    /// The introduction of the Types page, in Markdown.
    pub types_intro: Option<String>,
    /// API page order in the sidebar and overview, by container name, with optional sections.
    /// Unlisted pages follow in the model's order; Types is last.
    #[serde(default)]
    pub order: Vec<OrderEntry>,
    /// Extra pages and renamed guides: page path in `dir` = source file.
    #[serde(default)]
    pub pages: BTreeMap<String, PageSource>,
    /// Folders copied into the site as they are: destination = source.
    #[serde(default)]
    pub copy: BTreeMap<String, String>,
}

fn default_api() -> String {
    "api".to_owned()
}

/// One entry of [`StarlightConfig::order`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum OrderEntry {
    /// A container, by name.
    Page(String),
    /// A sidebar group of containers.
    Section(Section),
}

/// A sidebar group: `{ section = "Faces", collapsed = true, classes = [...] }`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub section: String,
    pub classes: Vec<String>,
    #[serde(default)]
    pub collapsed: bool,
    /// The section's line in the overview table, before its links.
    pub summary: Option<String>,
}

/// One entry of [`StarlightConfig::pages`]: a source path, or a table with options.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum PageSource {
    Path(String),
    Options(PageOptions),
}

/// `{ source = "CHANGELOG.md", toc = 2, edit = false }`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageOptions {
    pub source: String,
    /// The deepest heading level in the page's table of contents.
    pub toc: Option<u8>,
    /// Whether the page gets an edit link. Default true.
    pub edit: Option<bool>,
}

impl PageSource {
    pub fn source(&self) -> &str {
        match self {
            PageSource::Path(path) => path,
            PageSource::Options(options) => &options.source,
        }
    }

    pub fn toc(&self) -> Option<u8> {
        match self {
            PageSource::Path(_) => None,
            PageSource::Options(options) => options.toc,
        }
    }

    pub fn edit(&self) -> bool {
        match self {
            PageSource::Path(_) => true,
            PageSource::Options(options) => options.edit.unwrap_or(true),
        }
    }
}

/// `[output.site]`: a complete static docs website, written by gloss alone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct SiteConfig {
    /// The folder the site is written to.
    pub dir: String,
    /// The site's name, in the header and page titles. Default: the first package's short name.
    pub title: Option<String>,
    /// One sentence about the project, for search engines and the home page.
    pub description: Option<String>,
    /// The published URL: canonical links, `sitemap.xml` and absolute `llms.txt` links.
    pub site: Option<String>,
    /// The header image: a file in the project, or a URL.
    pub logo: Option<String>,
    /// The tab icon: a file in the project, or a URL. Default: the logo.
    pub favicon: Option<String>,
    /// The accent colour, as CSS: `#2563eb`.
    pub accent: Option<String>,
    /// The repository link in the header.
    pub repo: Option<String>,
    /// Header links, after the Guide and API links.
    #[serde(default)]
    pub nav: Vec<NavLink>,
    /// The footer, in Markdown.
    pub footer: Option<String>,
    /// Extra stylesheets, copied into the site and linked after its own.
    #[serde(default)]
    pub css: Vec<String>,
    /// A file of HTML added to every page's `<head>`.
    pub head: Option<String>,
    /// A small "Built with gloss" link in the footer. Default true.
    #[serde(default = "default_true")]
    pub credit: bool,
    /// Write `llms.txt` at the site's root.
    #[serde(default)]
    pub llms: bool,
    /// gloss owns `dir`: files there that it did not write are deleted.
    #[serde(default)]
    pub clean: bool,
    /// The guides in the sidebar, in order; `"...api"` puts the API pages in place. Default: the
    /// guides folder's order, then the API pages.
    pub sidebar: Option<Vec<SidebarItem>>,
    /// The home page's hero.
    pub home: Option<HomeConfig>,
    /// The folder for API pages inside the site. Default `api`.
    #[serde(default = "default_api")]
    pub api: String,
    /// Packages that get API pages, by full or short name (default all); several get a folder each.
    #[serde(default)]
    pub packages: Vec<String>,
    /// API page order in the sidebar and overview, as under `[output.starlight]`.
    #[serde(default)]
    pub order: Vec<OrderEntry>,
    /// Extra pages and renamed guides: page path in the site = source file.
    #[serde(default)]
    pub pages: BTreeMap<String, PageSource>,
    /// Folders copied as they are: destination = source, both from the project root.
    #[serde(default)]
    pub copy: BTreeMap<String, String>,
    /// The prefix of each page's edit link; the page's source path is appended.
    pub edit_url: Option<String>,
    /// The prefix for links to repository files that are not pages, and for source links.
    pub source_url: Option<String>,
    /// Show the date of the last commit that touched each page's source.
    #[serde(default)]
    pub last_updated: bool,
    /// The introduction of the Types page, in Markdown.
    pub types_intro: Option<String>,
    /// The sidebar label of the API overview page, `api/index.md`. Default: its title.
    pub index_label: Option<String>,
    /// Site routes outside the generated pages that guides may link to.
    #[serde(default)]
    pub routes: Vec<String>,
    /// Sources whose pages get no edit link: a file, or a folder ending in `/`.
    #[serde(default)]
    pub no_edit: Vec<String>,
    /// The class of collapsible notes (`??? note`). Default `gloss-details`.
    pub details_class: Option<String>,
}

fn default_true() -> bool {
    true
}

impl SiteConfig {
    /// The keys `[output.starlight]` shares, as a Starlight config for the page builder.
    pub fn pages_config(&self) -> StarlightConfig {
        StarlightConfig {
            dir: self.dir.clone(),
            api: self.api.clone(),
            packages: self.packages.clone(),
            site: self.site.clone(),
            edit_url: self.edit_url.clone(),
            source_url: self.source_url.clone(),
            last_updated: self.last_updated,
            details_class: self.details_class.clone(),
            routes: self.routes.clone(),
            no_edit: self.no_edit.clone(),
            index_label: self.index_label.clone(),
            types_intro: self.types_intro.clone(),
            order: self.order.clone(),
            pages: self.pages.clone(),
            copy: self.copy.clone(),
            ..StarlightConfig::default()
        }
    }
}

/// A link: `{ label = "Discord", link = "https://discord.gg/x" }`, or a page path such as
/// `"guide.md"`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NavLink {
    pub label: String,
    pub link: String,
}

/// One entry of [`SiteConfig::sidebar`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum SidebarItem {
    /// A page, by its path in the site or its source file: `"getting-started.md"`; or
    /// `"...api"`, the API pages.
    Page(String),
    /// A group: `{ group = "Start here", items = [...], collapsed = true }`.
    Group(SidebarGroup),
    /// A page with its own label, or an outside link: `{ label = "Start", link = "intro.md" }`.
    Link(NavLink),
}

/// A sidebar group of pages.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SidebarGroup {
    pub group: String,
    pub items: Vec<SidebarItem>,
    #[serde(default)]
    pub collapsed: bool,
}

/// `[output.site.home]`: the hero at the top of the home page.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeConfig {
    /// One line under the title. Default: the site's `description`.
    pub tagline: Option<String>,
    /// Buttons under the tagline; the first is the main one.
    #[serde(default)]
    pub actions: Vec<NavLink>,
    /// Cards below the hero: `{ title, text }`, the text in Markdown.
    #[serde(default)]
    pub features: Vec<Feature>,
    /// Whether the README shows under the hero when no page is the home page. Default true.
    #[serde(default = "default_true")]
    pub readme: bool,
}

impl Default for HomeConfig {
    fn default() -> HomeConfig {
        HomeConfig { tagline: None, actions: Vec::new(), features: Vec::new(), readme: true }
    }
}

/// A home page card.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feature {
    pub title: String,
    pub text: String,
}

/// `[output.markdown]`: plain Markdown API pages that read well on GitHub.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct MarkdownConfig {
    /// The folder the pages are written to.
    pub dir: String,
    /// Packages that get pages. Default: every package; several get a folder each.
    #[serde(default)]
    pub packages: Vec<String>,
    /// gloss owns `dir`: files there that it did not write are deleted.
    #[serde(default)]
    pub clean: bool,
    /// Where to write an `llms.txt` that links these pages.
    pub llms: Option<String>,
}

/// `[output.pesde]`: a pesde package's `docs` folder, shown on its registry page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct PesdeConfig {
    /// The folder the docs are written to: the package's `docs` folder, or one copied there.
    pub dir: String,
    /// Packages that get docs, by full or short name (default all); several get a folder each.
    #[serde(default)]
    pub packages: Vec<String>,
    /// Guides to include, by path below the guides folder, in sidebar order. Default none.
    #[serde(default)]
    pub guides: Vec<String>,
    /// The guide written as `intro.md`, which the registry opens first. Default: a page of links.
    pub intro: Option<String>,
    /// The prefix for links to repository files not in the docs; default Starlight's `source-url`.
    pub source_url: Option<String>,
    /// gloss owns `dir`: files there that it did not write are deleted.
    #[serde(default)]
    pub clean: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_documented_example() {
        let text = r#"
            dir = "docs-site/src/content/docs"
            packages = ["signet"]
            sidebar = "docs-site/src/generated/sidebar.json"
            last-updated = true
            order = ["Net", { section = "Faces", collapsed = true, classes = ["ServerFirer"] }, "Group"]
            [pages]
            "changelog.md" = { source = "CHANGELOG.md", toc = 2 }
            "guide.md" = "docs/guide/index.md"
            [copy]
            "docs-site/public/assets" = "docgen/theme/assets"
        "#;
        let config: StarlightConfig = toml_like(text);
        assert_eq!(config.api, "api");
        assert!(config.last_updated);
        assert_eq!(config.order.len(), 3);
        assert!(matches!(&config.order[1], OrderEntry::Section(section) if section.collapsed));
        assert_eq!(config.pages["changelog.md"].toc(), Some(2));
        assert_eq!(config.pages["guide.md"].source(), "docs/guide/index.md");
    }

    fn toml_like(text: &str) -> StarlightConfig {
        toml::from_str(text).expect("valid config")
    }
}
