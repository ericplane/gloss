use std::collections::BTreeMap;

use gloss_model::{Item, PackageModel};
use serde_json::json;

use super::*;
use crate::config::{OrderEntry, PageSource, Section};

fn item(value: serde_json::Value) -> Item {
    let mut value = value;
    let object = value.as_object_mut().unwrap();
    object.entry("declared").or_insert(json!("code"));
    let id = object["id"].as_str().unwrap().to_owned();
    let name = id.rsplit(['.', ':', ' ']).next().unwrap().to_owned();
    object.entry("name").or_insert(json!(name));
    serde_json::from_value(value).unwrap()
}

/// `Net`, which holds `Server`; a class `Connection` with a method; a table type.
fn model() -> PackageModel {
    let items = vec![
        item(json!({ "id": "Net", "kind": "namespace", "members": ["Net.Server", "Net.Define"],
            "summary": "Networking.", "description": "Networking. See [Net.Define] and [the guide](../delivery.md#ordering)." })),
        item(json!({ "id": "Net.Server", "kind": "property", "parent": "Net", "ty": "Server" })),
        item(json!({ "id": "Net.Define", "kind": "function", "parent": "Net",
            "signature": { "text": "Net.Define(name: string): Connection", "params": [], "returns": [] },
            "summary": "Declares things.",
            "description": "Declares things. Call Connection:Disconnect when done.\n\n!!! warning \"Twice\"\n    Twice is an error." })),
        item(json!({ "id": "Server", "kind": "namespace", "members": ["Server.WaitReady"],
            "summary": "The server API.", "description": "The server API. Limits are in [limits](../reference/limits.md)." })),
        item(json!({ "id": "Server.WaitReady", "kind": "function", "parent": "Server",
            "signature": { "text": "Server.WaitReady(player: Player, info: ReadyInfo?): boolean", "params": [], "returns": [] },
            "attrs": { "realm": ["server"], "yields": true },
            "summary": "Waits.", "description": "Waits; see [Connection:Disconnect]." })),
        item(json!({ "id": "Connection", "kind": "class", "members": ["Connection:Disconnect"],
            "summary": "A subscription.", "description": "A subscription." })),
        item(json!({ "id": "Connection:Disconnect", "kind": "method", "parent": "Connection",
            "signature": { "text": "Connection:Disconnect()", "params": [], "returns": [] },
            "summary": "Stops it.", "description": "Stops it." })),
        item(json!({ "id": "type Net.ReadyInfo", "kind": "type", "parent": "Net", "public_path": "Net.ReadyInfo",
            "ty": "{ Player: Player }", "fields": [{ "name": "Player", "ty": "Player", "desc": "who" }],
            "summary": "What is reported.", "description": "What is reported." })),
    ];
    PackageModel {
        name: "me/signet".to_owned(),
        version: Some("1.2.3".to_owned()),
        entry: "src/init.luau".to_owned(),
        root: "Net".to_owned(),
        containers: vec!["Net".into(), "Server".into(), "Connection".into()],
        items: items.into_iter().map(|item| (item.id.clone(), item)).collect(),
        aliases: BTreeMap::from([("Net.Server".to_owned(), "Server".to_owned())]),
        ..PackageModel::default()
    }
}

fn sources() -> Sources {
    let mut texts = BTreeMap::new();
    texts.insert(
        "docs/guide/index.md".to_owned(),
        "# The `Signet` Guide\n\nStart with [delivery](delivery.md#Ordering), then [limits](reference/limits.md) \
         and [the FAQ](faq.md). See [the log](../../CHANGELOG.md) and [Server.WaitReady].\n"
            .to_owned(),
    );
    texts.insert(
        "docs/guide/delivery.md".to_owned(),
        "# Delivery\n\nVersion {{version}}. Call Server:WaitReady first.\n\n:::tip Fast path\nUse `Fire`.\n:::\n\n\
         ## Ordering\n\nBack to [the guide](index.md).\n"
            .to_owned(),
    );
    texts.insert("docs/guide/faq.md".to_owned(), "# FAQ\n\n## Why\n".to_owned());
    texts.insert("docs/guide/reference/limits.md".to_owned(), "# Limits\n\nSee [delivery](../delivery.md).\n".to_owned());
    texts.insert("CHANGELOG.md".to_owned(), "# Changelog\n".to_owned());
    Sources { guides: Some("docs/guide".to_owned()), texts, ..Sources::default() }
}

fn config() -> PesdeConfig {
    PesdeConfig {
        dir: "dist/docs".to_owned(),
        guides: vec!["delivery.md".to_owned(), "reference/limits".to_owned()],
        source_url: Some("https://github.com/me/signet/blob/main/".to_owned()),
        ..PesdeConfig::default()
    }
}

fn site() -> StarlightConfig {
    StarlightConfig {
        dir: "site".to_owned(),
        api: "api".to_owned(),
        order: vec![
            OrderEntry::Page("Server".to_owned()),
            OrderEntry::Section(Section {
                section: "Objects".to_owned(),
                classes: vec!["Connection".to_owned()],
                collapsed: true,
                summary: None,
            }),
        ],
        pages: BTreeMap::from([("changelog.md".to_owned(), PageSource::Path("CHANGELOG.md".to_owned()))]),
        ..StarlightConfig::default()
    }
}

fn file<'a>(output: &'a Output, path: &str) -> &'a str {
    &output.files.iter().find(|file| file.path == path).unwrap_or_else(|| panic!("no file {path}")).content
}

#[test]
fn writes_a_docs_folder() {
    let model = model();
    let output = pesde(&config(), Some(&site()), &[&model], &sources()).unwrap();
    let paths: Vec<&str> = output.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "dist/docs/api/_category_.json",
            "dist/docs/api/net.md",
            "dist/docs/api/objects/_category_.json",
            "dist/docs/api/objects/connection.md",
            "dist/docs/api/server.md",
            "dist/docs/api/types.md",
            "dist/docs/delivery.md",
            "dist/docs/intro.md",
            "dist/docs/reference/_category_.json",
            "dist/docs/reference/limits.md",
        ]
    );
    // Sidebar: intro, delivery, reference/, api/; in api: Server, Objects/, Net, Types.
    assert!(file(&output, "dist/docs/intro.md").starts_with("---\nlabel: \"Overview\"\nsidebar_position: 1\n---\n\n# Signet\n"));
    assert!(file(&output, "dist/docs/delivery.md").starts_with("---\nlabel: \"Delivery\"\nsidebar_position: 2\n---\n\n# Delivery\n"));
    assert_eq!(file(&output, "dist/docs/reference/_category_.json"), "{\n  \"label\": \"Reference\",\n  \"position\": 3\n}\n");
    assert_eq!(file(&output, "dist/docs/api/_category_.json"), "{\n  \"label\": \"API\",\n  \"position\": 4\n}\n");
    assert!(file(&output, "dist/docs/api/server.md").starts_with("---\nlabel: \"Server\"\nsidebar_position: 1\n---\n"));
    assert_eq!(
        file(&output, "dist/docs/api/objects/_category_.json"),
        "{\n  \"label\": \"Objects\",\n  \"position\": 2,\n  \"collapsed\": true\n}\n"
    );
    assert!(file(&output, "dist/docs/api/net.md").contains("sidebar_position: 3\n"));
    assert!(file(&output, "dist/docs/api/types.md").starts_with("---\nlabel: \"Types\"\nsidebar_position: 4\n---\n"));
}

#[test]
fn api_pages_are_the_markdown_pages_in_luau() {
    let model = model();
    let output = pesde(&config(), Some(&site()), &[&model], &sources()).unwrap();
    let server = file(&output, "dist/docs/api/server.md");
    assert!(server.contains("### .WaitReady\n\n`server` `yields`\n\n```luau\nServer.WaitReady(player: Player, info: ReadyInfo?): boolean\n```\n\nTypes: [`ReadyInfo`](types.md#readyinfo)\n"), "{server}");
    // A symbol link across folders, and a guide link from a doc comment.
    assert!(server.contains("Waits; see [`Connection:Disconnect`](objects/connection.md#disconnect)."), "{server}");
    assert!(server.contains("Limits are in [limits](../reference/limits.md)."), "{server}");
    let connection = file(&output, "dist/docs/api/objects/connection.md");
    assert!(connection.contains("### \\:Disconnect\n"), "{connection}");
    let net = file(&output, "dist/docs/api/net.md");
    // Prose `:Name` is escaped; the alert is GitHub's; the delivery guide is in the docs.
    assert!(net.contains("Call Connection\\:Disconnect when done."), "{net}");
    assert!(net.contains("> [!WARNING]\n> **Twice**\n> Twice is an error."), "{net}");
    assert!(net.contains("[the guide](../delivery.md#ordering)"), "{net}");
}

#[test]
fn guides_are_converted() {
    let model = model();
    let output = pesde(&config(), Some(&site()), &[&model], &sources()).unwrap();
    let delivery = file(&output, "dist/docs/delivery.md");
    assert!(delivery.contains("Version 1.2.3. Call Server\\:WaitReady first."), "{delivery}");
    assert!(delivery.contains("> [!TIP]\n> **Fast path**\n> Use `Fire`."), "{delivery}");
    // The index guide is not in the docs: its source on GitHub.
    assert!(delivery.contains("[the guide](https://github.com/me/signet/blob/main/docs/guide/index.md)"), "{delivery}");
    let limits = file(&output, "dist/docs/reference/limits.md");
    assert!(limits.contains("See [delivery](../delivery.md)."), "{limits}");
    let intro = file(&output, "dist/docs/intro.md");
    assert!(intro.contains("## Guides\n\n- [Delivery](delivery.md)\n- [Limits](reference/limits.md)\n"), "{intro}");
    assert!(intro.contains("## API\n\n- [Server](api/server.md): The server API.\n- Objects: [Connection](api/objects/connection.md)\n- [Net](api/net.md): Networking.\n- [Types](api/types.md)"), "{intro}");
}

#[test]
fn guides_follow_the_listed_order() {
    let model = model();
    let mut config = config();
    config.guides.reverse();
    let output = pesde(&config, Some(&site()), &[&model], &sources()).unwrap();
    let intro = file(&output, "dist/docs/intro.md");
    assert!(intro.contains("## Guides\n\n- [Limits](reference/limits.md)\n- [Delivery](delivery.md)\n"), "{intro}");
    assert!(file(&output, "dist/docs/reference/_category_.json").contains("\"position\": 2"));
    assert!(file(&output, "dist/docs/delivery.md").contains("sidebar_position: 3\n"));
}

#[test]
fn a_guide_can_be_the_intro() {
    let model = model();
    let mut config = config();
    config.intro = Some("index.md".to_owned());
    config.guides.push("index.md".to_owned());
    let output = pesde(&config, Some(&site()), &[&model], &sources()).unwrap();
    let intro = file(&output, "dist/docs/intro.md");
    assert!(intro.starts_with("---\nlabel: \"The Signet Guide\"\nsidebar_position: 1\n---\n\n# The `Signet` Guide\n"), "{intro}");
    // A listed guide (anchor case matched), a guide and a page not in the docs, a symbol.
    assert!(intro.contains("Start with [delivery](delivery.md#ordering), then [limits](reference/limits.md)"), "{intro}");
    assert!(intro.contains("[the FAQ](https://github.com/me/signet/blob/main/docs/guide/faq.md)"), "{intro}");
    assert!(intro.contains("[the log](https://github.com/me/signet/blob/main/CHANGELOG.md)"), "{intro}");
    assert!(intro.contains("[`Server.WaitReady`](api/server.md#waitready)"), "{intro}");
    assert!(file(&output, "dist/docs/delivery.md").contains("[the guide](intro.md)"));
    assert!(!output.files.iter().any(|file| file.path == "dist/docs/index.md"));
}

#[test]
fn without_source_url_outside_links_stay_as_written() {
    let model = model();
    let mut config = config();
    config.source_url = None;
    let output = pesde(&config, None, &[&model], &sources()).unwrap();
    let delivery = file(&output, "dist/docs/delivery.md");
    assert!(delivery.contains("[the guide](index.md)"), "{delivery}");
    // Without the Starlight order, the API pages follow the model.
    assert!(file(&output, "dist/docs/api/net.md").contains("sidebar_position: 1\n"));
    assert!(output.files.iter().any(|file| file.path == "dist/docs/api/connection.md"));
}

#[test]
fn several_packages_get_a_folder_each() {
    let first = model();
    let mut second = model();
    second.name = "me/signet_guards".to_owned();
    let config = PesdeConfig { dir: "dist/docs".to_owned(), ..PesdeConfig::default() };
    let output = pesde(&config, None, &[&first, &second], &sources()).unwrap();
    assert!(output.files.iter().any(|file| file.path == "dist/docs/signet/intro.md"));
    assert!(output.files.iter().any(|file| file.path == "dist/docs/signet_guards/api/server.md"));
}

#[test]
fn bad_guides_are_errors() {
    let model = model();
    let mut config = config();
    config.guides = vec!["nope.md".to_owned()];
    let error = pesde(&config, None, &[&model], &sources()).unwrap_err();
    assert!(error.contains("there is no guide `nope.md` (docs/guide/nope.md)"), "{error}");
    let mut sources = sources();
    sources.guides = None;
    let error = pesde(&self::config(), None, &[&model], &sources).unwrap_err();
    assert!(error.contains("[docs] guides"), "{error}");
}

#[test]
fn output_is_deterministic() {
    let model = model();
    let first = pesde(&config(), Some(&site()), &[&model], &sources()).unwrap();
    let second = pesde(&config(), Some(&site()), &[&model], &sources()).unwrap();
    assert_eq!(first.files, second.files);
}

fn escaped(text: &str) -> String {
    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
    escape_directives(&mut lines);
    lines.join("\n")
}

#[test]
fn directive_colons_are_escaped_in_prose_only() {
    assert_eq!(escaped("Call Server:Start() then"), "Call Server\\:Start() then");
    assert_eq!(escaped("### :Connect"), "### \\:Connect");
    assert_eq!(escaped(":smile: and Note:this"), "\\:smile: and Note\\:this");
    assert_eq!(escaped("[Server:Start](x.md) and **a:b**"), "[Server\\:Start](x.md) and **a\\:b**");
    for kept in [
        "Use `Server:Start()` here",
        "std::vector, 10:30, a: b, already \\:x",
        "See https://x.dev/a:b and www.x.dev/a:b and <https://x.dev/a:b>",
        "[a](x:y \"t:z\")",
        "[x]: foo:bar",
        ":::note",
        "| :--- | ---: |",
    ] {
        assert_eq!(escaped(kept), kept);
    }
    assert_eq!(escaped("<a href=\"x:y\">t:u</a>"), "<a href=\"x:y\">t\\:u</a>");
}

#[test]
fn code_and_html_blocks_are_left_alone() {
    let text = "```lua\nx:Fire()\n```\n> ```lua\n> x:Fire()\n> ```\n> a:b\n\n<details>\n<summary>Why a:b</summary>\n\nBody a:b\n\n</details>";
    assert_eq!(
        escaped(text),
        "```lua\nx:Fire()\n```\n> ```lua\n> x:Fire()\n> ```\n> a\\:b\n\n<details>\n<summary>Why a:b</summary>\n\nBody a\\:b\n\n</details>"
    );
}

#[test]
fn labels_are_plain_text() {
    assert_eq!(plain_label("The `Signet` Guide"), "The Signet Guide");
    assert_eq!(plain_label("A \\* B &amp; C"), "A * B & C");
    assert_eq!(title_case("my-event_log"), "My Event Log");
}
