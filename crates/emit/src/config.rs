//! The `[output.starlight]`, `[output.markdown]` and `[output.pesde]` tables of `gloss.toml`.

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
