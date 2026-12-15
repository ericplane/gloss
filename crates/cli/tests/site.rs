//! End-to-end tests of the `[output.site]` target and of what `gloss init` writes for it.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The `site` fixture's config: guides, a renamed guide index, a changelog and a hero.
const CONFIG: &str = r#"[docs]
guides = "docs/guide"

[output.site]
dir = "site"
logo = "docs/assets/logo.svg"
repo = "https://github.com/me/lantern"
site = "https://me.github.io/lantern"
edit-url = "https://github.com/me/lantern/edit/main/"
source-url = "https://github.com/me/lantern/blob/main/"
llms = true
clean = true
footer = "MIT licensed."

[output.site.home]
tagline = "Warm light for **Roblox** games."
features = [{ title = "Typed", text = "Every API has types." }]

[output.site.pages]
"guide.md" = "docs/guide/index.md"
"changelog.md" = { source = "CHANGELOG.md", toc = 2 }
"#;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

/// A fixture in a fresh temporary directory, with `config` as its `gloss.toml`.
fn project(name: &str, test: &str, config: Option<&str>) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gloss-cli-site-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    copy_dir(&fixture(name), &dir);
    if let Some(config) = config {
        fs::write(dir.join("gloss.toml"), config).unwrap();
    }
    dir
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn gloss(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gloss")).args(args).current_dir(dir).env("NO_COLOR", "1").output().unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

/// Every file below `dir`, relative to it, with `/` separators.
fn files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else { continue };
        for entry in entries.flatten() {
            if entry.file_type().unwrap().is_dir() {
                stack.push(entry.path());
            } else {
                out.push(entry.path().strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out.sort();
    out
}

fn read(dir: &Path, path: &str) -> String {
    fs::read_to_string(dir.join(path)).unwrap_or_else(|error| panic!("reading {path}: {error}"))
}

/// The values of every `name="..."` attribute in `html`, unescaped.
fn attributes(html: &str, name: &str) -> Vec<String> {
    let pattern = format!(" {name}=\"");
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find(&pattern) {
        rest = &rest[at + pattern.len()..];
        let end = rest.find('"').unwrap_or(rest.len());
        out.push(rest[..end].replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&"));
        rest = &rest[end..];
    }
    out
}

/// `%xx` escapes decoded.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(byte) = text.get(i + 1..i + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The site file a link from the folder `from` names: `None` when it climbs above the root.
fn resolve(from: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = from.split('/').filter(|part| !part.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    let mut out = parts.join("/");
    if path.is_empty() || path.ends_with('/') || path.ends_with("/.") || path == "." {
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str("index.html");
    }
    Some(percent_decode(&out))
}

/// Every broken local link of a built site: an `href` or `src` that names no written file, or
/// a `#fragment` that names no `id` on its page. The search index's URLs are checked too.
fn broken_links(site: &Path) -> Vec<String> {
    let written: BTreeSet<String> = files(site).into_iter().collect();
    let mut ids: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut ids_of = |file: &str| -> BTreeSet<String> {
        ids.entry(file.to_owned())
            .or_insert_with(|| attributes(&read(site, file), "id").into_iter().collect())
            .clone()
    };
    let mut out = Vec::new();
    let mut check = |from_file: &str, from_dir: &str, link: &str, out: &mut Vec<String>| {
        if link.is_empty() || link.contains("://") || link.starts_with("//") || link.starts_with("mailto:") || link.starts_with("data:") {
            return;
        }
        let (path, fragment) = match link.split_once('#') {
            Some((path, fragment)) => (path, Some(fragment)),
            None => (link, None),
        };
        let path = path.split('?').next().unwrap_or("");
        let target = if path.is_empty() { Some(from_file.to_owned()) } else { resolve(from_dir, path) };
        let Some(target) = target.filter(|target| written.contains(target)) else {
            out.push(format!("{from_file}: `{link}` names no file"));
            return;
        };
        if let Some(fragment) = fragment.filter(|fragment| !fragment.is_empty())
            && target.ends_with(".html")
            && !ids_of(&target).contains(&percent_decode(fragment))
        {
            out.push(format!("{from_file}: `{link}`: {target} has no id `{fragment}`"));
        }
    };
    for file in written.iter().filter(|file| file.ends_with(".html")) {
        let html = read(site, file);
        // 404.html is served at any path; its `<base>` makes its links start at the root.
        let dir = if html.contains("<base href=") {
            String::new()
        } else {
            file.rsplit_once('/').map(|(dir, _)| dir.to_owned()).unwrap_or_default()
        };
        for link in attributes(&html, "href").into_iter().chain(attributes(&html, "src")) {
            if link.starts_with('/') && html.contains(&format!("<base href=\"{link}\">")) {
                continue;
            }
            check(file, &dir, &link, &mut out);
        }
    }
    if written.contains("_gloss/search.json") {
        let index: serde_json::Value = serde_json::from_str(&read(site, "_gloss/search.json")).unwrap();
        let mut urls: Vec<String> = Vec::new();
        for page in index["pages"].as_array().into_iter().flatten() {
            urls.extend(page["url"].as_str().map(str::to_owned));
            for heading in page["headings"].as_array().into_iter().flatten() {
                urls.extend(heading["url"].as_str().map(str::to_owned));
            }
        }
        for member in index["members"].as_array().into_iter().flatten() {
            urls.extend(member["url"].as_str().map(str::to_owned));
        }
        for url in urls {
            check("_gloss/search.json", "", &url, &mut out);
        }
    }
    out
}

#[test]
fn the_site_has_every_page_and_no_broken_link() {
    let dir = project("site", "pages", Some(CONFIG));
    let output = gloss(&dir, &["emit"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let site = dir.join("site");
    assert_eq!(
        files(&site),
        [
            ".nojekyll",
            "404.html",
            "_gloss/files/docs/assets/diagram.svg",
            "_gloss/logo.svg",
            "_gloss/search.json",
            "_gloss/site.css",
            "_gloss/site.js",
            "advanced/events/index.html",
            "advanced/index.html",
            "api/lantern/index.html",
            "api/types/index.html",
            "changelog/index.html",
            "guide/index.html",
            "index.html",
            "install/index.html",
            "llms.txt",
            "sitemap.xml",
        ]
    );
    assert_eq!(broken_links(&site), Vec::<String>::new());

    // The home page is the README, without what Moonwave's markers hide, under a hero.
    let home = read(&site, "index.html");
    assert!(home.contains("<h1 class=\"hero-title\">Lantern</h1>"), "{home}");
    assert!(home.contains("Warm light for <strong>Roblox</strong> games."), "{home}");
    assert!(home.contains("<div class=\"feature\"><h2>Typed</h2>"), "{home}");
    assert!(home.contains("<a href=\"guide/\">guide</a>"), "{home}");
    assert!(!home.contains("badge.svg") && !home.contains("only for the repository page"), "{home}");

    // Guides: the frontmatter title names the page; code, asides, tables and media render.
    let guide = read(&site, "guide/index.html");
    assert!(guide.contains("<title>Lantern guide | Lantern</title>"), "{guide}");
    assert!(guide.contains("<h1>Lantern guide</h1>"), "{guide}");
    assert!(guide.contains("<aside class=\"aside aside-tip\" aria-label=\"Tip\">"), "{guide}");
    assert!(guide.contains("href=\"https://github.com/me/lantern/edit/main/docs/guide/index.md\""), "{guide}");
    assert!(guide.contains("<a href=\"../api/lantern/#new\"><code>Lantern.new</code></a>"), "{guide}");
    let install = read(&site, "install/index.html");
    assert!(install.contains("<div class=\"code-title\">wally.toml</div>"), "{install}");
    assert!(install.contains("<span class=\"hl-keyword\">local</span>"), "{install}");
    assert!(install.contains("<img src=\"../_gloss/files/docs/assets/diagram.svg\" alt=\"How a lantern works\""), "{install}");
    assert!(install.contains("<div class=\"table-wrap\"><table>"), "{install}");
    assert!(install.contains("<input disabled=\"\" type=\"checkbox\" checked=\"\"/>"), "{install}");
    assert!(install.contains("<section class=\"footnotes\""), "{install}");
    assert!(install.contains("aside-caution"), "a GitHub warning is a caution aside: {install}");
    assert!(install.contains("<h2 id=\"next\">"), "{install}");
    assert!(install.contains("href=\"../advanced/events/#order\""), "{install}");
    assert!(install.contains("rel=\"prev\"") && install.contains("rel=\"next\""), "{install}");
    let events = read(&site, "advanced/events/index.html");
    assert!(events.contains("<h1>Events</h1>") && events.contains("Good to know"), "{events}");

    // API pages: badges, linked signature types, deprecation and source links.
    let api = read(&site, "api/lantern/index.html");
    assert!(api.contains("<div class=\"code-block signature\">"), "{api}");
    assert!(api.contains("<a href=\"../types/#options\">Options</a>"), "{api}");
    assert!(api.contains("badge--server") && api.contains("badge--yields") && api.contains("badge--client"), "{api}");
    assert!(api.contains("aside-caution") && api.contains("<code>Lantern:TurnOn</code>"), "{api}");
    assert!(api.contains("href=\"https://github.com/me/lantern/blob/main/src/init.luau#L"), "{api}");
    assert!(api.contains("class=\"toc-level-1 toc-member\""), "{api}");

    // The search index has the pages, their headings and every member.
    let index: serde_json::Value = serde_json::from_str(&read(&site, "_gloss/search.json")).unwrap();
    let titles: Vec<&str> = index["pages"].as_array().unwrap().iter().filter_map(|page| page["title"].as_str()).collect();
    assert!(titles.contains(&"Install") && titles.contains(&"Lantern guide") && titles.contains(&"Events"), "{titles:?}");
    let members: Vec<(String, String)> = index["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|member| (member["name"].as_str().unwrap().to_owned(), member["url"].as_str().unwrap().to_owned()))
        .collect();
    for (name, url) in [("new", "api/lantern/#new"), ("TurnOn", "api/lantern/#turnon"), ("Color", "api/types/#color")] {
        assert!(members.contains(&(name.to_owned(), url.to_owned())), "{name}: {members:?}");
    }
    let install_entry = index["pages"].as_array().unwrap().iter().find(|page| page["title"] == "Install").unwrap();
    assert!(install_entry["headings"].as_array().unwrap().iter().any(|heading| heading["url"] == "install/#next"), "{install_entry}");

    // The extras: 404 page, sitemap, llms.txt.
    assert!(read(&site, "404.html").contains("<base href=\"/lantern/\">"));
    assert!(read(&site, "sitemap.xml").contains("<loc>https://me.github.io/lantern/install/</loc>"));
    assert!(read(&site, "llms.txt").contains("https://me.github.io/lantern/api/lantern/"));

    // A second run writes nothing, and --check agrees.
    let again = gloss(&dir, &["emit"]);
    assert_eq!(again.status.code(), Some(0), "{}", stderr(&again));
    assert!(stderr(&again).starts_with("wrote 0 of 17 files, 17 unchanged"), "{}", stderr(&again));
    let check = gloss(&dir, &["emit", "--check"]);
    assert_eq!(check.status.code(), Some(0), "{}", stderr(&check));
    assert_eq!(stdout(&check), "");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_site_is_the_same_on_every_run() {
    let first = project("site", "same-a", Some(CONFIG));
    let second = project("site", "same-b", Some(CONFIG));
    for dir in [&first, &second] {
        let output = gloss(dir, &["emit"]);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    }
    let written = files(&first.join("site"));
    assert_eq!(written, files(&second.join("site")));
    for file in &written {
        assert!(fs::read(first.join("site").join(file)).unwrap() == fs::read(second.join("site").join(file)).unwrap(), "{file} differs");
    }
    let _ = fs::remove_dir_all(&first);
    let _ = fs::remove_dir_all(&second);
}

#[test]
fn the_site_leaves_the_other_targets_alone() {
    let others = "[output.starlight]\ndir = \"starlight\"\nclean = true\n\n[output.markdown]\ndir = \"markdown\"\n";
    let alone = project("site", "alone", Some(&format!("[docs]\nguides = \"docs/guide\"\n\n{others}")));
    let together = project("site", "together", Some(&format!("{CONFIG}\n{others}")));
    for dir in [&alone, &together] {
        let output = gloss(dir, &["emit"]);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    }
    for folder in ["starlight", "markdown"] {
        let written = files(&alone.join(folder));
        assert!(!written.is_empty(), "{folder}");
        assert_eq!(written, files(&together.join(folder)), "{folder}");
        for file in &written {
            assert_eq!(read(&alone.join(folder), file), read(&together.join(folder), file), "{folder}/{file}");
        }
    }
    let _ = fs::remove_dir_all(&alone);
    let _ = fs::remove_dir_all(&together);
}

#[test]
fn init_sets_up_a_site_that_builds() {
    let dir = project("site", "init", None);
    let output = gloss(&dir, &["init"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let config = read(&dir, "gloss.toml");
    assert!(config.contains("\n[output.site]\ndir = \"site\"\ntitle = \"Lantern\"\n"), "{config}");
    assert!(config.contains("\nguides = \"docs/guide\"\n"), "{config}");
    assert!(config.contains("\"changelog.md\" = { source = \"CHANGELOG.md\", toc = 2 }"), "{config}");
    let output = gloss(&dir, &["emit"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let site = dir.join("site");
    // The guides folder's index.md is the home page, so the README is not used.
    assert!(read(&site, "index.html").contains("<h1>Lantern guide</h1>"), "{}", read(&site, "index.html"));
    assert_eq!(broken_links(&site), Vec::<String>::new());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn init_maps_moonwave_toml() {
    let dir = project("site", "moonwave", None);
    fs::write(
        dir.join("moonwave.toml"),
        r#"title = "Lantern Docs"
gitRepoUrl = "https://github.com/me/lantern"
gitSourceBranch = "main"
classOrder = [{ section = "Lights", classes = ["Lantern"] }]

[docusaurus]
url = "https://me.github.io"
baseUrl = "/lantern/"
tagline = "Warm light."

[[navbar.items]]
href = "https://discord.gg/example"
label = "Discord"

[home]
enabled = true
includeReadme = true

[[home.features]]
title = "Typed"
description = "Every API has types."

[footer]
style = "dark"
copyright = "Copyright 2026 Lantern authors"

[[footer.links]]
title = "Community"

[[footer.links.items]]
label = "Discord"
href = "https://discord.gg/example"
"#,
    )
    .unwrap();
    fs::create_dir_all(dir.join(".moonwave/static/img")).unwrap();
    fs::write(dir.join(".moonwave/static/img/card.svg"), "<svg xmlns=\"http://www.w3.org/2000/svg\"/>").unwrap();
    fs::write(dir.join(".moonwave/custom.css"), ":root { --ifm-color-primary: #f2c14e; }\n").unwrap();
    let output = gloss(&dir, &["init"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let text = read(&dir, "gloss.toml");
    let config: toml::Table = text.parse().unwrap();
    let site = &config["output"]["site"];
    let expected = r#"
title = "Lantern Docs"
repo = "https://github.com/me/lantern"
edit-url = "https://github.com/me/lantern/edit/main/"
source-url = "https://github.com/me/lantern/blob/main/"
site = "https://me.github.io/lantern"
css = [".moonwave/custom.css"]
footer = "Copyright 2026 Lantern authors\n\nCommunity: [Discord](https://discord.gg/example)"
nav = [{ label = "Discord", link = "https://discord.gg/example" }]
order = [{ section = "Lights", collapsed = true, classes = ["Lantern"] }]
home = { tagline = "Warm light.", features = [{ title = "Typed", text = "Every API has types." }] }
copy = { "site" = ".moonwave/static" }
"#;
    for (key, value) in expected.parse::<toml::Table>().unwrap() {
        assert_eq!(site.get(&key), Some(&value), "{key}\n{text}");
    }
    let output = gloss(&dir, &["emit"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let site = dir.join("site");
    assert!(site.join("img/card.svg").is_file());
    assert!(read(&site, "index.html").contains("_gloss/css/custom.css"));
    let _ = fs::remove_dir_all(&dir);
}

/// Checks a site built elsewhere: `GLOSS_SITE_DIR=<folder> cargo test --test site -- --ignored`.
#[test]
#[ignore]
fn a_built_site_has_no_broken_link() {
    let Ok(dir) = std::env::var("GLOSS_SITE_DIR") else { return };
    let broken = broken_links(Path::new(&dir));
    assert!(broken.is_empty(), "{} broken links:\n{}", broken.len(), broken.join("\n"));
}
