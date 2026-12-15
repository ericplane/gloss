//! Site output: a static HTML site, Starlight, Markdown and pesde pages, sidebar and `llms.txt`
//! from the docs model.
//!
//! Every target is a pure function of its inputs: the same input gives the same bytes.

mod api;
pub mod config;
mod convert;
mod hover;
mod html;
mod llms;
mod md;
mod pesde;
mod plain;
mod site;
mod text;

use std::collections::BTreeMap;

/// What each API page shows; `gloss api` lists the same items.
pub use api::{Member, Plan};
pub use config::{
    Feature, HomeConfig, MarkdownConfig, NavLink, OrderEntry, PageOptions, PageSource, PesdeConfig, Section, SidebarGroup,
    SidebarItem, SiteConfig, StarlightConfig,
};
pub use hover::HoverLinks;
pub use html::{READMES, SiteFiles, SiteOutput, site};
pub use pesde::pesde;
pub use plain::markdown;
pub use site::{select, starlight};

/// What a site is made from besides the models, read by the caller.
#[derive(Debug, Clone, Default)]
pub struct Sources {
    /// The guides folder, relative to the project root: every `.md` file below it is a page.
    pub guides: Option<String>,
    /// File texts by path: every guide and every configured page source.
    pub texts: BTreeMap<String, String>,
    /// The date of the last commit that changed each source, for `last-updated`.
    pub dates: BTreeMap<String, String>,
    /// Each package's manifest description, by package name, for `llms.txt`.
    pub descriptions: BTreeMap<String, String>,
}

/// One file to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutFile {
    /// Relative to the project root.
    pub path: String,
    pub content: String,
}

/// What a target produced.
#[derive(Debug, Clone, Default)]
pub struct Output {
    /// The files, in a stable order.
    pub files: Vec<OutFile>,
    /// Every page, written or not, with its anchors.
    pub pages: Vec<PageFact>,
    /// Every link in the guides, page sources and shown docs, with what it resolved to.
    pub links: Vec<LinkFact>,
}

/// A page of the site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageFact {
    /// The page's path in the site: `api/server.md`, `delivery.md`.
    pub page: String,
    /// The file it is made from, when it is made from one.
    pub source: Option<String>,
    /// Every anchor on the page: headings, then raw HTML ids.
    pub anchors: Vec<String>,
}

/// A link in a guide, page source or item's docs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkFact {
    /// The file it is written in.
    pub file: String,
    /// Its line, from 1.
    pub line: u32,
    /// The destination or symbol as written.
    pub written: String,
    pub target: LinkTarget,
}

/// What a link resolved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    /// A page of the site, and the anchor the link asks for, matched to the page's anchors.
    Page { page: String, anchor: Option<String> },
    /// A file of the repository that is not a page.
    File { path: String },
    /// A relative or site-absolute link that names no page, route or file the site knows.
    Missing { path: String },
    /// A symbol link that names no item.
    Symbol { text: String },
}
