//! `_gloss/search.json`: what the search dialog looks through.

use serde::Serialize;

/// The search index. URLs are relative to the site's root.
#[derive(Debug, Default, Serialize)]
pub(crate) struct Index {
    pub pages: Vec<PageEntry>,
    pub members: Vec<MemberEntry>,
}

/// A page: its title, the start of its text, and its headings.
#[derive(Debug, Serialize)]
pub(crate) struct PageEntry {
    pub title: String,
    pub url: String,
    pub excerpt: String,
    pub headings: Vec<HeadingEntry>,
}

#[derive(Debug, Serialize)]
pub(crate) struct HeadingEntry {
    pub text: String,
    pub url: String,
    pub excerpt: String,
}

/// An API container, member or type.
#[derive(Debug, Serialize)]
pub(crate) struct MemberEntry {
    pub name: String,
    /// The path of what holds it: `Server`, `Server.Exchange`; empty for a container or type.
    pub path: String,
    /// `namespace`, `class`, `function`, `method`, `callable`, `property`, `type`.
    pub kind: &'static str,
    pub summary: String,
    pub url: String,
}

impl Index {
    pub(crate) fn json(&self) -> String {
        let mut out = serde_json::to_string(self).unwrap_or_else(|_| "{}".to_owned());
        out.push('\n');
        out
    }
}

/// A kind's name in the index.
pub(crate) fn kind_name(kind: gloss_model::Kind) -> &'static str {
    use gloss_model::Kind;
    match kind {
        Kind::Namespace => "namespace",
        Kind::Class => "class",
        Kind::Function => "function",
        Kind::Method => "method",
        Kind::Callable => "callable",
        Kind::Property => "property",
        Kind::Type | Kind::TypeFunction => "type",
    }
}
