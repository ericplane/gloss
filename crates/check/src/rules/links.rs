//! `broken-link`: a symbol link in prose, `[Server.GetRank]`, that resolves to nothing, and
//! with [`site_links`], a broken link in guides or a broken page link.

use std::collections::BTreeSet;

use gloss_doc::TagKind;
use gloss_model::{DocSource, Item, Link, PackageModel};

use super::symbol;
use crate::{Diagnostic, Rule, suggest};

/// What every link in a package is checked against.
pub(super) struct Links<'m> {
    model: &'m PackageModel,
    /// Names a link's first segment can start with: containers, types and the root.
    known: BTreeSet<&'m str>,
    /// Names declared with `@external`.
    external: BTreeSet<&'m str>,
    /// Every item, as a link would name it.
    candidates: Vec<&'m str>,
}

impl<'m> Links<'m> {
    pub(super) fn new(model: &'m PackageModel) -> Self {
        let mut known = BTreeSet::from([model.root.as_str()]);
        let mut external = BTreeSet::new();
        let mut candidates = Vec::new();
        for (id, item) in &model.items {
            let path = id.strip_prefix("type ").unwrap_or(id.as_str());
            if item.is_container() || item.kind.is_type() {
                known.insert(item.name.as_str());
                known.insert(path);
            }
            candidates.push(path);
            for doc in [&item.doc, &item.summary_comment].into_iter().flatten() {
                for tag in &doc.block.tags {
                    if let TagKind::External { name, .. } = &tag.kind {
                        external.insert(name.as_str());
                    }
                }
            }
        }
        candidates.sort_unstable();
        candidates.dedup();
        Links {
            model,
            known,
            external,
            candidates,
        }
    }

    pub(super) fn check(&self, item: &Item, out: &mut Vec<Diagnostic>) {
        for link in &item.links {
            if link.target.is_some() {
                continue;
            }
            let text = link.text.trim().trim_matches('`').trim();
            let Some(path) = symbol_path(text) else {
                continue;
            };
            if self.model.resolve_link(text).is_some() || self.model.resolve_link(path).is_some() {
                continue;
            }
            let first = path.split(['.', ':']).next().unwrap_or(path);
            if self.external.contains(first) {
                continue;
            }
            if !path.contains(['.', ':']) && !self.known.contains(first) {
                continue;
            }
            let Some((file, at)) = location(item, link) else {
                continue;
            };
            let mut diagnostic = Diagnostic::new(
                Rule::BrokenLink,
                file,
                at,
                format!("link `{text}` does not resolve"),
            )
            .with_symbol(symbol(self.model, item));
            if let Some(guess) = suggest(path, &self.candidates) {
                diagnostic = diagnostic.with_help(format!("did you mean `{guess}`?"));
            }
            out.push(diagnostic);
        }
    }
}

/// A page of the docs site, for [`site_links`].
#[derive(Debug, Clone, Copy)]
pub struct SitePage<'a> {
    /// The page's path in the site: `api/server.md`.
    pub page: &'a str,
    /// The file it is made from, if any.
    pub source: Option<&'a str>,
    /// Every anchor on the page.
    pub anchors: &'a [String],
}

/// A guide link or docs page link as `gloss emit` resolved it, for [`site_links`].
#[derive(Debug, Clone, Copy)]
pub struct SiteLink<'a> {
    /// The file the link is written in, relative to the project root.
    pub file: &'a str,
    /// Its line, from 1.
    pub line: u32,
    /// The destination, or the symbol, as written.
    pub written: &'a str,
    /// What it resolved to.
    pub target: SiteTarget<'a>,
}

/// What a site link resolved to.
#[derive(Debug, Clone, Copy)]
pub enum SiteTarget<'a> {
    /// A page, and the anchor asked for.
    Page {
        /// The page's path in the site.
        page: &'a str,
        /// The anchor, as the page would have it.
        anchor: Option<&'a str>,
    },
    /// A repository file that is not a page.
    File {
        /// Relative to the project root.
        path: &'a str,
    },
    /// Nothing the site has.
    Missing {
        /// The path the link names.
        path: &'a str,
    },
    /// A symbol link that names no item.
    Symbol {
        /// The symbol, without brackets or backticks.
        text: &'a str,
    },
}

/// `broken-link` for links in guides and page links in docs; `exists` checks a project file.
pub fn site_links(
    models: &[&PackageModel],
    pages: &[SitePage],
    links: &[SiteLink],
    exists: &dyn Fn(&str) -> bool,
) -> Vec<Diagnostic> {
    let checkers: Vec<Links> = models.iter().map(|model| Links::new(model)).collect();
    let page_names: Vec<&str> = pages.iter().map(|page| page.page).collect();
    let mut out = Vec::new();
    for link in links {
        let report = |message: String, help: Option<String>| {
            let diagnostic = Diagnostic::new(Rule::BrokenLink, link.file, link.line, message);
            match help {
                Some(help) => diagnostic.with_help(help),
                None => diagnostic,
            }
        };
        match link.target {
            SiteTarget::Page { page, anchor: Some(anchor) } => {
                let Some(found) = pages.iter().find(|candidate| candidate.page == page) else {
                    continue;
                };
                if found.anchors.iter().any(|known| known == anchor) {
                    continue;
                }
                let help = suggest(anchor, found.anchors).map(|guess| format!("did you mean `#{guess}`?"));
                out.push(report(format!("link `{}`: {page} has no heading `#{anchor}`", link.written), help));
            }
            SiteTarget::Page { .. } => {}
            SiteTarget::File { path } => {
                if exists(path) {
                    continue;
                }
                out.push(report(format!("link `{}` points to {path}, which does not exist", link.written), None));
            }
            SiteTarget::Missing { path } => {
                let help = suggest(path, &page_names).map(|guess| format!("did you mean the page `{guess}`?"));
                out.push(report(format!("link `{}` names no page of the site", link.written), help));
            }
            SiteTarget::Symbol { text } => {
                let Some(path) = symbol_path(text) else { continue };
                let first = path.split(['.', ':']).next().unwrap_or(path);
                let meant = checkers.iter().any(|links| path.contains(['.', ':']) || links.known.contains(first));
                let external = checkers.iter().any(|links| links.external.contains(first));
                let resolves = checkers.iter().any(|links| {
                    links.model.resolve_link(text).is_some() || links.model.resolve_link(path).is_some()
                });
                if !meant || external || resolves {
                    continue;
                }
                let help = checkers
                    .iter()
                    .find_map(|links| suggest(path, &links.candidates))
                    .map(|guess| format!("did you mean `{guess}`?"));
                out.push(report(format!("link `{text}` does not resolve"), help));
            }
        }
    }
    out
}

/// The path a link names, without `type ` or `()`, when it is names joined by `.` or `:`.
fn symbol_path(text: &str) -> Option<&str> {
    let path = text.strip_prefix("type ").unwrap_or(text).trim();
    let path = path.strip_suffix("()").unwrap_or(path);
    let is_name = |segment: &str| {
        segment.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && segment.chars().all(|c| c.is_alphanumeric() || c == '_')
    };
    path.split(['.', ':']).all(is_name).then_some(path)
}

/// The file and line of a link, else the first line of its doc comment.
fn location<'i>(item: &'i Item, link: &'i Link) -> Option<(&'i str, u32)> {
    if let (Some(file), Some(at)) = (link.file.as_deref(), link.line) {
        return Some((file, at));
    }
    // Without a file, the comment whose lines hold the link.
    let comments: Vec<&DocSource> = [&item.summary_comment, &item.doc]
        .into_iter()
        .flatten()
        .collect();
    let Some(at) = link.line else {
        let doc = item.doc.as_ref().or(item.summary_comment.as_ref())?;
        return Some((&doc.file, doc.line));
    };
    let holder = comments
        .iter()
        .find(|doc| (doc.line..=doc.end_line).contains(&at))
        .or(comments.last())
        .map(|doc| doc.file.as_str())
        .or(item.code.as_ref().map(|code| code.file.as_str()))?;
    Some((holder, at))
}

#[cfg(test)]
mod tests {
    use gloss_model::Kind;

    use super::super::fixture::*;
    use super::super::run;
    use super::symbol_path;
    use crate::{Level, Rule};

    fn findings(model: &gloss_model::PackageModel) -> Vec<String> {
        lines_of(&run(model), Rule::BrokenLink)
    }

    fn server() -> [ItemBuilder; 3] {
        [
            container("Server", Kind::Namespace)
                .code(1)
                .doc(0, &["Server."]),
            function("Server.GetMyRank", &[])
                .code(10)
                .doc(5, &["Gets the rank."]),
            item("type Net.Group", Kind::Type)
                .code(20)
                .doc(15, &["A group."]),
        ]
    }

    #[test]
    fn an_unresolved_symbol_link_is_reported_with_a_suggestion() {
        let mut items = Vec::from(server());
        items.push(
            function("Server.Start", &[])
                .code(40)
                .doc(30, &["Starts.", "See [Server.GetRank]."])
                .link("Server.GetRank", None, Some(32)),
        );
        let found = only(run(&package(items)), Rule::BrokenLink);
        assert_eq!(
            lines_of(&found, Rule::BrokenLink),
            ["src/init.luau:32 link `Server.GetRank` does not resolve [Server.Start]"]
        );
        assert_eq!(
            found[0].help.as_deref(),
            Some("did you mean `Server.GetMyRank`?")
        );
        assert_eq!(found[0].level, Level::Deny);
    }

    #[test]
    fn a_link_is_reported_in_the_file_it_is_written_in() {
        // Source and docs-folder comments can share line numbers.
        let mut items = Vec::from(server());
        items.push(
            function("Server.Start", &[])
                .code(40)
                .summary_comment(39, "Starts; see [Server.GetRank].")
                .link("Server.GetRank", None, Some(39)),
        );
        let mut model = package(items);
        assert_eq!(
            findings(&model),
            ["src/init.luau:39 link `Server.GetRank` does not resolve [Server.Start]"],
            "without a file, the comment whose lines hold the link"
        );
        model.items.get_mut("Server.Start").unwrap().links[0].file = Some("docs/api/Server.md".into());
        assert_eq!(
            findings(&model),
            ["docs/api/Server.md:39 link `Server.GetRank` does not resolve [Server.Start]"]
        );
    }

    #[test]
    fn resolved_links_and_prose_in_brackets_are_fine() {
        let mut items = Vec::from(server());
        items.push(
            function("Server.Start", &[])
                .code(40)
                .doc(30, &["Starts."])
                .link("Server.GetMyRank", Some("Server.GetMyRank"), Some(31))
                .link("x", None, Some(31))
                .link("note", None, Some(31))
                .link("e.g. this", None, Some(31))
                .link("1.2.0", None, Some(31))
                .link("!NOTE", None, Some(31))
                // Resolvable, though the builder left it unresolved.
                .link("`Server.GetMyRank`", None, Some(31))
                .link("Server.GetMyRank()", None, Some(31))
                .link("type Net.Group", None, Some(31))
                .link("Group", None, Some(31)),
        );
        assert!(findings(&package(items)).is_empty());
    }

    #[test]
    fn single_names_are_links_only_when_known() {
        // `Servr` could be prose; `Net` is the root, so `[Net.Nope]` is a link either way.
        let mut items = Vec::from(server());
        items.push(
            function("Server.Start", &[])
                .code(40)
                .doc(30, &["Starts."])
                .link("Servr", None, Some(31))
                .link("Net.Nope", None, Some(32)),
        );
        assert_eq!(
            findings(&package(items)),
            ["src/init.luau:32 link `Net.Nope` does not resolve [Server.Start]"]
        );
    }

    #[test]
    fn externals_are_left_alone() {
        let mut items = Vec::from(server());
        items.push(container("Types", Kind::Namespace).code(50).doc(45, &["@external Instance https://create.roblox.com/docs/reference/engine/classes/Instance", "Types."]));
        items.push(
            function("Server.Start", &[])
                .code(70)
                .doc(60, &["See [Instance.new]."])
                .link("Instance.new", None, Some(61)),
        );
        assert!(findings(&package(items)).is_empty());
    }

    #[test]
    fn the_location_falls_back_to_the_comment_holding_the_link() {
        let mut items = Vec::from(server());
        items.push(
            function("Server.Start", &[])
                .code(40)
                .doc(30, &["Starts."])
                .summary_comment(39, "Starts [Server.Stop].")
                .link("Server.Stop", None, Some(39))
                .link("Server.Halt", None, None),
        );
        assert_eq!(
            findings(&package(items)),
            [
                "src/init.luau:30 link `Server.Halt` does not resolve [Server.Start]",
                "src/init.luau:39 link `Server.Stop` does not resolve [Server.Start]",
            ]
        );
    }

    #[test]
    fn paths_of_names() {
        assert_eq!(symbol_path("Server.GetRank"), Some("Server.GetRank"));
        assert_eq!(symbol_path("Signal:Connect"), Some("Signal:Connect"));
        assert_eq!(symbol_path("type Net.Group"), Some("Net.Group"));
        assert_eq!(symbol_path("Server.Start()"), Some("Server.Start"));
        assert_eq!(symbol_path("_private.x1"), Some("_private.x1"));
        for prose in [
            "e.g. this",
            "1.2.0",
            "!NOTE",
            "a..b",
            "",
            "Server.",
            "see: this",
        ] {
            assert_eq!(symbol_path(prose), None, "{prose}");
        }
    }
}
