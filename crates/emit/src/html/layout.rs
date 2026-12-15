//! The page around the content: header, sidebar, table of contents and footers.

use std::collections::BTreeSet;

use super::nav::{Href, NavItem};
use super::render::Heading;
use crate::text::{self, html_escape as esc};

/// What every page of the site shares.
pub(crate) struct Shell {
    pub title: String,
    pub description: Option<String>,
    /// The published URL, without a trailing `/`.
    pub base_url: Option<String>,
    /// A path from the site's root, or a URL.
    pub logo: Option<String>,
    pub favicon: Option<String>,
    pub accent_css: String,
    /// Extra stylesheets: paths from the site's root.
    pub css: Vec<String>,
    pub head: Option<String>,
    pub repo: Option<String>,
    pub nav: Vec<NavItem>,
    /// For each `nav` link, the pages besides its own where it shows as current.
    pub nav_pages: Vec<BTreeSet<usize>>,
    pub sidebar: Vec<NavItem>,
    /// Each page's location, by builder index.
    pub locations: Vec<String>,
    /// The footer's HTML.
    pub footer: Option<String>,
    pub credit: bool,
}

/// One page.
#[derive(Default)]
pub(crate) struct View {
    /// The page's route: empty for the home page.
    pub location: String,
    /// For `404.html`, which is served at any path: the root every link starts from.
    pub base: Option<String>,
    /// The page's title, for `<title>` and its heading.
    pub title: String,
    pub description: Option<String>,
    /// The page's builder index, for the sidebar.
    pub current: Option<usize>,
    pub body: String,
    pub toc: Vec<Heading>,
    /// The sidebar group the page is in.
    pub eyebrow: Option<String>,
    /// The source link of an API page's container.
    pub source: Option<String>,
    pub edit: Option<String>,
    /// The date of the last commit that touched the page's source, as git prints it.
    pub updated: Option<String>,
    /// Label and destination of the previous and next pages.
    pub prev: Option<(String, String)>,
    pub next: Option<(String, String)>,
    /// A home page's hero; the page then has no sidebar or table of contents.
    pub hero: Option<Hero>,
    /// Whether the page is a splash page with no sidebar or table of contents.
    pub splash: bool,
}

/// The top of the home page.
pub(crate) struct Hero {
    pub title: String,
    /// HTML.
    pub tagline: Option<String>,
    /// Whether the logo shows above the title.
    pub logo: bool,
    /// Label and destination; the first is the main action.
    pub actions: Vec<(String, String)>,
    /// Title and HTML text.
    pub features: Vec<(String, String)>,
}

/// The link from one route to another.
pub(crate) fn href(from: &str, to: &str) -> String {
    let out = text::relative(to, from);
    if out == "." { "./".to_owned() } else { format!("{out}/") }
}

/// The path from a route to the site's root: `../../` for `api/server`.
pub(crate) fn root(location: &str) -> String {
    if location.is_empty() { String::new() } else { "../".repeat(location.split('/').count()) }
}

const ICON_MENU: &str = r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 6h16M4 12h16M4 18h16"/></svg>"#;
const ICON_SEARCH: &str =
    r#"<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>"#;
const ICON_SUN: &str = r#"<svg class="icon-sun" viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/></svg>"#;
const ICON_MOON: &str =
    r#"<svg class="icon-moon" viewBox="0 0 24 24" aria-hidden="true"><path d="M20.5 14.1A8.5 8.5 0 0 1 9.9 3.5a8.5 8.5 0 1 0 10.6 10.6Z"/></svg>"#;
const ICON_GITHUB: &str = r#"<svg class="icon-fill" viewBox="0 0 16 16" aria-hidden="true"><path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0 0 16 8c0-4.42-3.58-8-8-8Z"/></svg>"#;
const ICON_REPO: &str =
    r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="m8 7-5 5 5 5M16 7l5 5-5 5"/></svg>"#;
const ICON_EDIT: &str =
    r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 20h4L19 9l-4-4L4 16v4ZM13.5 6.5l4 4"/></svg>"#;

/// The script that sets the theme before the page paints.
const THEME_SCRIPT: &str = r#"<script>(function(){var t;try{t=localStorage.getItem("gloss-theme")}catch(e){}if(t!=="light"&&t!=="dark")t=matchMedia("(prefers-color-scheme: dark)").matches?"dark":"light";document.documentElement.setAttribute("data-theme",t)})()</script>"#;

/// A whole page.
pub(crate) fn page(shell: &Shell, view: &View) -> String {
    let root = match &view.base {
        Some(_) => String::new(),
        None => root(&view.location),
    };
    let mut out = String::with_capacity(view.body.len() + 16 * 1024);
    out.push_str("<!doctype html>\n");
    out.push_str(&format!("<html lang=\"en\" data-root=\"{}\">\n<head>\n", esc(&root)));
    out.push_str("<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    if let Some(base) = &view.base {
        out.push_str(&format!("<base href=\"{}\">\n", esc(base)));
    }
    let title = if view.title.is_empty() || view.title == shell.title {
        shell.title.clone()
    } else {
        format!("{} | {}", view.title, shell.title)
    };
    out.push_str(&format!("<title>{}</title>\n", esc(&title)));
    if let Some(description) = view.description.as_ref().or(shell.description.as_ref()) {
        out.push_str(&format!("<meta name=\"description\" content=\"{}\">\n", esc(description)));
    }
    if let Some(base) = &shell.base_url
        && view.base.is_none()
    {
        let url = if view.location.is_empty() { format!("{base}/") } else { format!("{base}/{}/", view.location) };
        out.push_str(&format!("<link rel=\"canonical\" href=\"{}\">\n", esc(&url)));
    }
    out.push_str(&format!("<meta property=\"og:title\" content=\"{}\">\n", esc(&title)));
    if let Some(favicon) = shell.favicon.as_ref().or(shell.logo.as_ref()) {
        out.push_str(&format!("<link rel=\"icon\" href=\"{}\">\n", esc(&asset(&root, favicon))));
    }
    out.push_str(THEME_SCRIPT);
    out.push('\n');
    out.push_str(&format!("<link rel=\"stylesheet\" href=\"{root}_gloss/site.css\">\n"));
    out.push_str(&format!("<style>{}</style>\n", shell.accent_css));
    for css in &shell.css {
        out.push_str(&format!("<link rel=\"stylesheet\" href=\"{}\">\n", esc(&asset(&root, css))));
    }
    out.push_str(&format!("<script src=\"{root}_gloss/site.js\" defer></script>\n"));
    if let Some(head) = &shell.head {
        out.push_str(head.trim_end());
        out.push('\n');
    }
    out.push_str("</head>\n");
    let class = if view.splash { "splash" } else { "doc-page" };
    out.push_str(&format!("<body class=\"{class}\">\n"));
    out.push_str("<a class=\"skip-link\" href=\"#content\">Skip to content</a>\n");
    header(&mut out, shell, view, &root);
    out.push_str("<div class=\"page\">\n");
    sidebar(&mut out, shell, view);
    out.push_str("<main id=\"content\" class=\"main\" tabindex=\"-1\">\n");
    if let Some(hero) = &view.hero {
        hero_html(&mut out, shell, hero, &root);
        if !view.body.trim().is_empty() {
            out.push_str("<div class=\"home-content prose\">\n");
            out.push_str(&view.body);
            out.push_str("</div>\n");
        }
    } else {
        out.push_str("<div class=\"content\">\n<article class=\"doc\">\n<header class=\"doc-header\">\n");
        if let Some(eyebrow) = &view.eyebrow {
            out.push_str(&format!("<p class=\"eyebrow\">{}</p>\n", esc(eyebrow)));
        }
        out.push_str(&format!("<div class=\"title-row\"><h1>{}</h1>", esc(&view.title)));
        if let Some(source) = &view.source {
            out.push_str(&format!("<a class=\"source-link\" href=\"{}\" title=\"View the source\">Source</a>", esc(source)));
        }
        out.push_str("</div>\n</header>\n<div class=\"prose\">\n");
        out.push_str(&view.body);
        out.push_str("</div>\n</article>\n");
        doc_footer(&mut out, view);
        out.push_str("</div>\n");
    }
    out.push_str("</main>\n");
    if !view.splash {
        toc(&mut out, view);
    }
    out.push_str("</div>\n");
    site_footer(&mut out, shell);
    out.push_str("</body>\n</html>\n");
    out
}

/// A path from the site's root as seen from a page, or a URL as it is.
fn asset(root: &str, path: &str) -> String {
    if crate::site::has_scheme(path) || path.starts_with("//") || path.starts_with('/') {
        path.to_owned()
    } else {
        format!("{root}{path}")
    }
}

fn header(out: &mut String, shell: &Shell, view: &View, root: &str) {
    out.push_str("<header class=\"site-header\">\n<div class=\"header-inner\">\n");
    out.push_str(&format!(
        "<button class=\"icon-button menu-button\" type=\"button\" data-menu-toggle aria-label=\"Menu\" aria-expanded=\"false\" aria-controls=\"sidebar\">{ICON_MENU}</button>\n"
    ));
    let home = if root.is_empty() { "./".to_owned() } else { root.to_owned() };
    out.push_str(&format!("<a class=\"brand\" href=\"{}\">", esc(&home)));
    if let Some(logo) = &shell.logo {
        out.push_str(&format!("<img class=\"brand-logo\" src=\"{}\" alt=\"\">", esc(&asset(root, logo))));
    }
    out.push_str(&format!("<span class=\"brand-title\">{}</span></a>\n", esc(&shell.title)));
    if !shell.nav.is_empty() {
        out.push_str("<nav class=\"header-nav\" aria-label=\"Main\">");
        header_links(out, shell, view);
        out.push_str("</nav>\n");
    }
    out.push_str("<div class=\"header-actions\">\n");
    out.push_str(&format!(
        "<button class=\"search-button\" type=\"button\" data-search-open aria-label=\"Search\" aria-keyshortcuts=\"Control+K\">{ICON_SEARCH}<span class=\"search-label\">Search</span><kbd class=\"search-key\">Ctrl K</kbd></button>\n"
    ));
    out.push_str(&format!(
        "<button class=\"icon-button theme-button\" type=\"button\" data-theme-toggle aria-label=\"Dark theme\" aria-pressed=\"false\">{ICON_SUN}{ICON_MOON}</button>\n"
    ));
    if let Some(repo) = &shell.repo {
        let (icon, label) = if repo.contains("github.com") { (ICON_GITHUB, "GitHub repository") } else { (ICON_REPO, "Repository") };
        out.push_str(&format!("<a class=\"icon-button repo-link\" href=\"{}\" aria-label=\"{label}\">{icon}</a>\n", esc(repo)));
    }
    out.push_str("</div>\n</div>\n</header>\n");
}

/// The header links, marked current on their pages.
fn header_links(out: &mut String, shell: &Shell, view: &View) {
    for (n, item) in shell.nav.iter().enumerate() {
        let section = shell.nav_pages.get(n).is_some_and(|pages| view.current.is_some_and(|page| pages.contains(&page)));
        out.push_str(&nav_link(shell, view, item, section));
    }
}

/// A link to a page or URL; `section` marks it as the link of the current page's section.
fn nav_link(shell: &Shell, view: &View, item: &NavItem, section: bool) -> String {
    let Some(target) = item_href(shell, &view.location, item) else { return String::new() };
    match item {
        NavItem::Page { page, label } => {
            let current = if view.current == Some(*page) {
                " aria-current=\"page\""
            } else if section {
                " aria-current=\"true\""
            } else {
                ""
            };
            format!("<a href=\"{}\"{current}>{}</a>", esc(&target), esc(label))
        }
        NavItem::Link { label, .. } => format!("<a href=\"{}\">{}</a>", esc(&target), esc(label)),
        NavItem::Group { .. } => String::new(),
    }
}

/// Where a page or link goes, from the page at `location`.
pub(crate) fn item_href(shell: &Shell, location: &str, item: &NavItem) -> Option<String> {
    match item {
        NavItem::Page { page, .. } => Some(href(location, &shell.locations[*page])),
        NavItem::Link { href: target, .. } => Some(link_href(location, target)),
        NavItem::Group { .. } => None,
    }
}

fn link_href(location: &str, target: &Href) -> String {
    match target {
        Href::Url(url) => url.clone(),
        Href::Site(path) => {
            let (path, query, fragment) = crate::site::split_dest(path);
            let bare = path.trim_end_matches('/');
            let file = !path.ends_with('/') && bare.rsplit('/').next().is_some_and(|name| name.contains('.'));
            let mut out = if file { format!("{}{bare}", root(location)) } else { href(location, bare) };
            out.push_str(query);
            if let Some(fragment) = fragment {
                out.push('#');
                out.push_str(fragment);
            }
            out
        }
    }
}

fn sidebar(out: &mut String, shell: &Shell, view: &View) {
    out.push_str("<aside class=\"sidebar\" id=\"sidebar\">\n<div class=\"sidebar-inner\">\n");
    if !shell.nav.is_empty() {
        out.push_str("<nav class=\"sidebar-header-nav\" aria-label=\"Main\">");
        header_links(out, shell, view);
        out.push_str("</nav>\n");
    }
    out.push_str("<nav class=\"sidebar-nav\" aria-label=\"Pages\">\n");
    list(out, shell, view, &shell.sidebar, 0);
    out.push_str("</nav>\n</div>\n</aside>\n<div class=\"sidebar-backdrop\" data-menu-close></div>\n");
}

fn list(out: &mut String, shell: &Shell, view: &View, items: &[NavItem], depth: usize) {
    out.push_str("<ul>\n");
    for item in items {
        match item {
            NavItem::Page { .. } | NavItem::Link { .. } => {
                out.push_str("<li>");
                out.push_str(&nav_link(shell, view, item, false));
                out.push_str("</li>\n");
            }
            NavItem::Group { label, collapsed, items } => {
                let open = !collapsed || view.current.is_some_and(|page| holds(items, page));
                out.push_str(&format!(
                    "<li class=\"nav-group depth-{}\"><details{}><summary>{}</summary>\n",
                    depth.min(2),
                    if open { " open" } else { "" },
                    esc(label)
                ));
                list(out, shell, view, items, depth + 1);
                out.push_str("</details></li>\n");
            }
        }
    }
    out.push_str("</ul>\n");
}

fn holds(items: &[NavItem], page: usize) -> bool {
    items.iter().any(|item| match item {
        NavItem::Page { page: found, .. } => *found == page,
        NavItem::Group { items, .. } => holds(items, page),
        NavItem::Link { .. } => false,
    })
}

fn toc(out: &mut String, view: &View) {
    if view.toc.is_empty() {
        out.push_str("<aside class=\"toc\" aria-hidden=\"true\"></aside>\n");
        return;
    }
    out.push_str("<aside class=\"toc\" aria-labelledby=\"gloss-toc-title\">\n<div class=\"toc-inner\">\n");
    out.push_str("<h2 class=\"toc-title\" id=\"gloss-toc-title\">On this page</h2>\n<ul>\n");
    let top = view.toc.iter().map(|heading| heading.level).min().unwrap_or(2);
    for heading in &view.toc {
        let class = format!(
            "toc-level-{}{}",
            (heading.level - top).min(2),
            if heading.member { " toc-member" } else { "" }
        );
        out.push_str(&format!(
            "<li class=\"{class}\"><a href=\"#{}\">{}</a></li>\n",
            esc(&heading.id),
            esc(&heading.text)
        ));
    }
    out.push_str("</ul>\n</div>\n</aside>\n");
}

fn doc_footer(out: &mut String, view: &View) {
    let has_meta = view.edit.is_some() || view.updated.is_some();
    if !has_meta && view.prev.is_none() && view.next.is_none() {
        return;
    }
    out.push_str("<footer class=\"doc-footer\">\n");
    if has_meta {
        out.push_str("<div class=\"doc-meta\">");
        if let Some(edit) = &view.edit {
            out.push_str(&format!("<a class=\"edit-link\" href=\"{}\">{ICON_EDIT}Edit this page</a>", esc(edit)));
        }
        if let Some(updated) = &view.updated {
            out.push_str(&format!(
                "<p class=\"updated\">Last updated <time datetime=\"{}\">{}</time></p>",
                esc(updated),
                esc(&display_date(updated))
            ));
        }
        out.push_str("</div>\n");
    }
    if view.prev.is_some() || view.next.is_some() {
        out.push_str("<nav class=\"pager\" aria-label=\"Previous and next pages\">");
        if let Some((label, target)) = &view.prev {
            out.push_str(&format!(
                "<a class=\"pager-link pager-prev\" href=\"{}\" rel=\"prev\"><span class=\"pager-label\">Previous</span><span class=\"pager-title\">{}</span></a>",
                esc(target),
                esc(label)
            ));
        }
        if let Some((label, target)) = &view.next {
            out.push_str(&format!(
                "<a class=\"pager-link pager-next\" href=\"{}\" rel=\"next\"><span class=\"pager-label\">Next</span><span class=\"pager-title\">{}</span></a>",
                esc(target),
                esc(label)
            ));
        }
        out.push_str("</nav>\n");
    }
    out.push_str("</footer>\n");
}

fn hero_html(out: &mut String, shell: &Shell, hero: &Hero, root: &str) {
    out.push_str("<section class=\"hero\">\n");
    if let Some(logo) = shell.logo.as_ref().filter(|_| hero.logo) {
        out.push_str(&format!("<img class=\"hero-logo\" src=\"{}\" alt=\"\">\n", esc(&asset(root, logo))));
    }
    out.push_str(&format!("<h1 class=\"hero-title\">{}</h1>\n", esc(&hero.title)));
    if let Some(tagline) = &hero.tagline {
        out.push_str(&format!("<p class=\"hero-tagline\">{tagline}</p>\n"));
    }
    if !hero.actions.is_empty() {
        out.push_str("<div class=\"hero-actions\">");
        for (n, (label, target)) in hero.actions.iter().enumerate() {
            let class = if n == 0 { "button button-primary" } else { "button" };
            out.push_str(&format!("<a class=\"{class}\" href=\"{}\">{}</a>", esc(target), esc(label)));
        }
        out.push_str("</div>\n");
    }
    out.push_str("</section>\n");
    if !hero.features.is_empty() {
        out.push_str("<section class=\"features\" aria-label=\"Features\">\n");
        for (title, text) in &hero.features {
            out.push_str(&format!("<div class=\"feature\"><h2>{}</h2><p>{text}</p></div>\n", esc(title)));
        }
        out.push_str("</section>\n");
    }
}

fn site_footer(out: &mut String, shell: &Shell) {
    if shell.footer.is_none() && !shell.credit {
        return;
    }
    out.push_str("<footer class=\"site-footer\">\n<div class=\"site-footer-inner\">\n");
    if let Some(footer) = &shell.footer {
        out.push_str("<div class=\"footer-text\">");
        out.push_str(footer.trim());
        out.push_str("</div>\n");
    }
    if shell.credit {
        out.push_str("<p class=\"credit\">Built with <a href=\"https://github.com/ericplane/gloss\">gloss</a></p>\n");
    }
    out.push_str("</div>\n</footer>\n");
}

/// `2026-01-02T03:04:05+00:00` as `Jan 2, 2026`.
pub(crate) fn display_date(date: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let parts: Vec<&str> = date.get(..10).unwrap_or(date).split('-').collect();
    match parts.as_slice() {
        [year, month, day] => {
            let month = month.parse::<usize>().ok().and_then(|m| MONTHS.get(m.wrapping_sub(1)));
            match (month, day.parse::<u32>()) {
                (Some(month), Ok(day)) => format!("{month} {day}, {year}"),
                _ => date.to_owned(),
            }
        }
        _ => date.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_between_routes() {
        assert_eq!(href("api/server", "api/types"), "../types/");
        assert_eq!(href("", "guide"), "guide/");
        assert_eq!(href("guide", ""), "../");
        assert_eq!(href("guide", "guide"), "./");
        assert_eq!(root("api/server"), "../../");
        assert_eq!(root(""), "");
    }

    #[test]
    fn dates() {
        assert_eq!(display_date("2026-01-02T03:04:05+00:00"), "Jan 2, 2026");
        assert_eq!(display_date("soon"), "soon");
    }
}
