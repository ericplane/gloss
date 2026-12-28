use std::collections::BTreeMap;

use gloss_model::{Item, PackageModel};
use serde_json::json;

use super::*;
use crate::config::{OrderEntry, PageOptions, PageSource, Section, StarlightConfig};
use crate::{LinkTarget, Sources, markdown, MarkdownConfig};

fn item(value: serde_json::Value) -> Item {
    let mut value = value;
    let object = value.as_object_mut().unwrap();
    object.entry("declared").or_insert(json!("code"));
    let id = object["id"].as_str().unwrap().to_owned();
    let name = id.rsplit(['.', ':', ' ']).next().unwrap().to_owned();
    object.entry("name").or_insert(json!(name));
    serde_json::from_value(value).unwrap()
}

/// `Net` holds documented `Server`, holding undocumented `Exchange`; also a class and two types.
fn model() -> PackageModel {
    let items = vec![
        item(json!({ "id": "Net", "kind": "namespace", "members": ["Net.Server", "Net.Define"],
            "summary": "Networking.", "description": "Networking. See [Net.Define]." })),
        item(json!({ "id": "Net.Server", "kind": "property", "parent": "Net", "ty": "Server",
            "summary": "The server API.", "description": "The server API." })),
        item(json!({ "id": "Net.Define", "kind": "function", "parent": "Net",
            "signature": { "text": "Net.Define(name: string): Connection", "params": [], "returns": [] },
            "summary": "Declares things.", "description": "Declares things.\n\n> [!NOTE]\n> Twice is an error." })),
        item(json!({ "id": "Server", "kind": "namespace",
            "members": ["Server.WaitReady", "Server.OnReady", "Server.Exchange", "Server._Hidden"],
            "summary": "The server lifecycle API.", "description": "The server lifecycle API. Use [Server.WaitReady]." })),
        item(json!({ "id": "Server.WaitReady", "kind": "function", "parent": "Server",
            "signature": { "text": "Server.WaitReady(player: Player, info: ReadyInfo?): boolean", "params": [], "returns": [] },
            "attrs": { "realm": ["server"], "yields": true, "tags": ["Lifecycle"] },
            "summary": "Waits.", "description": "Waits for the handshake; see [Server.OnReady]." })),
        item(json!({ "id": "Server.OnReady", "kind": "function", "parent": "Server",
            "signature": { "text": "Server.OnReady(callback: () -> ()): Connection", "params": [], "returns": [] },
            "attrs": { "tags": ["Lifecycle"] }, "summary": "Calls back.", "description": "Calls back." })),
        item(json!({ "id": "Server.Exchange", "kind": "property", "parent": "Server", "ty": "Exchange" })),
        item(json!({ "id": "Server._Hidden", "kind": "function", "parent": "Server" })),
        item(json!({ "id": "Exchange", "kind": "namespace", "members": ["Exchange.Attempt"] })),
        item(json!({ "id": "Exchange.Attempt", "kind": "function", "parent": "Exchange",
            "signature": { "text": "Exchange.Attempt(a: Player): boolean", "params": [], "returns": [] },
            "attrs": { "tags": ["Exchange"] }, "summary": "Trades.", "description": "Trades." })),
        item(json!({ "id": "Connection", "kind": "class", "members": ["Connection:Disconnect"],
            "summary": "A subscription.", "description": "A subscription." })),
        item(json!({ "id": "Connection:Disconnect", "kind": "method", "parent": "Connection",
            "signature": { "text": "Connection:Disconnect()", "params": [], "returns": [] } })),
        item(json!({ "id": "type Net.Connection", "kind": "type", "parent": "Net", "ty": "{ Connected: boolean }",
            "public_path": "Net.Connection" })),
        item(json!({ "id": "type Net.ReadyInfo", "kind": "type", "parent": "Net", "public_path": "Net.ReadyInfo",
            "ty": "{ Player: Player, Server: Server? }",
            "fields": [
                { "name": "Player", "ty": "Player", "desc": "who `a | b` is" },
                { "name": "Server", "ty": "Server?", "desc": "where" }
            ],
            "attrs": { "tags": ["Definitions"] },
            "summary": "What [Server.OnReady] reports.", "description": "What [Server.OnReady] reports." })),
        item(json!({ "id": "type Net.Delivery", "kind": "type", "parent": "Net", "public_path": "Net.Delivery",
            "ty": "\"Reliable\" | \"Unreliable\"", "attrs": { "tags": ["Delivery"] },
            "summary": "How a message travels.", "description": "How a message travels." })),
    ];
    PackageModel {
        name: "me/signet".to_owned(),
        version: Some("1.2.3".to_owned()),
        entry: "src/init.luau".to_owned(),
        root: "Net".to_owned(),
        containers: vec!["Net".into(), "Server".into(), "Exchange".into(), "Connection".into()],
        items: items.into_iter().map(|item| (item.id.clone(), item)).collect(),
        aliases: BTreeMap::from([
            ("Net.Server".to_owned(), "Server".to_owned()),
            ("Server.Exchange".to_owned(), "Exchange".to_owned()),
        ]),
        class_types: BTreeMap::from([("Connection".to_owned(), "type Net.Connection".to_owned())]),
        ..PackageModel::default()
    }
}

fn sources() -> Sources {
    let mut texts = BTreeMap::new();
    texts.insert(
        "docs/guide/index.md".to_owned(),
        "---\ntitle: x\n---\n# The Guide\n\nRead [delivery](delivery.md#ordering) and [the log](../../CHANGELOG.md).\n".to_owned(),
    );
    texts.insert(
        "docs/guide/delivery.md".to_owned(),
        "# Delivery & Order\n\nVersion {{version}}. Call [Server.WaitReady] first, or [Server.Nope].\n\n\
         > [!WARNING]\n> **Mind the gap.**\n> It drops.\n\n## Ordering\n\n## Ordering\n\n\
         See [the top](#delivery-order), [API](/api/Server#WaitReady), [src](../../src/init.luau), \
         [gone](missing.md) and [play](playground.md?x=1).\n\n```lua\n-- [Server.WaitReady](x.md)\n```\n"
            .to_owned(),
    );
    texts.insert(
        "CHANGELOG.md".to_owned(),
        "# Changelog\n\n## 0.1.0\n\nSee [delivery](docs/guide/delivery.md) and [DELIVERY.md](DELIVERY.md).\n".to_owned(),
    );
    texts.insert(
        "docs/api-index.md".to_owned(),
        "# Using the API\n\n| Page | What |\n| --- | --- |\n<!-- gloss:api-pages -->\n| [Types](types.md) | Types. |\n".to_owned(),
    );
    Sources {
        guides: Some("docs/guide".to_owned()),
        texts,
        dates: BTreeMap::from([("CHANGELOG.md".to_owned(), "2026-01-02T03:04:05+00:00".to_owned())]),
        ..Sources::default()
    }
}

fn config() -> StarlightConfig {
    StarlightConfig {
        dir: "site/docs".to_owned(),
        api: "api".to_owned(),
        sidebar: Some("site/sidebar.json".to_owned()),
        llms: Some("site/llms.txt".to_owned()),
        site: Some("https://example.dev".to_owned()),
        edit_url: Some("https://github.com/me/signet/edit/main/".to_owned()),
        source_url: Some("https://github.com/me/signet/blob/main/".to_owned()),
        last_updated: true,
        clean: true,
        routes: vec!["playground".to_owned()],
        order: vec![
            OrderEntry::Page("Server".to_owned()),
            OrderEntry::Section(Section {
                section: "Objects".to_owned(),
                classes: vec!["Connection".to_owned()],
                collapsed: true,
                summary: Some("What calls return:".to_owned()),
            }),
        ],
        pages: BTreeMap::from([
            ("guide.md".to_owned(), PageSource::Path("docs/guide/index.md".to_owned())),
            (
                "changelog.md".to_owned(),
                PageSource::Options(PageOptions { source: "CHANGELOG.md".to_owned(), toc: Some(2), edit: None }),
            ),
            (
                "api/index.md".to_owned(),
                PageSource::Options(PageOptions { source: "docs/api-index.md".to_owned(), toc: None, edit: Some(false) }),
            ),
        ]),
        ..StarlightConfig::default()
    }
}

fn file<'a>(output: &'a crate::Output, path: &str) -> &'a str {
    &output.files.iter().find(|file| file.path == path).unwrap_or_else(|| panic!("no file {path}")).content
}

#[test]
fn routes() {
    assert_eq!(route("api/server.md"), "api/server");
    assert_eq!(route("guide.md"), "guide");
    assert_eq!(route("recipes/index.md"), "recipes");
    assert_eq!(route("index.md"), "");
}

#[test]
fn writes_every_page_once() {
    let model = model();
    let output = starlight(&config(), &[&model], &sources()).unwrap();
    let paths: Vec<&str> = output.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "site/docs/api/net.md",
            "site/docs/api/server.md",
            "site/docs/api/connection.md",
            "site/docs/api/types.md",
            "site/docs/api/index.md",
            "site/docs/changelog.md",
            "site/docs/guide.md",
            "site/docs/delivery.md",
            "site/sidebar.json",
            "site/llms.txt",
        ]
    );
}

#[test]
fn api_pages_match_the_old_generator() {
    let model = model();
    let output = starlight(&config(), &[&model], &sources()).unwrap();
    let server = file(&output, "site/docs/api/server.md");
    assert!(server.starts_with(
        "---\ntitle: \"Server\"\neditUrl: false\ntableOfContents: { minHeadingLevel: 2, maxHeadingLevel: 2 }\n---\n\
         <span id=\"server\"></span>\n\nThe server lifecycle API. Use [`Server.WaitReady`](./#waitready).\n\n## Lifecycle {#lifecycle}\n"
    ), "{server}");
    assert!(server.contains(
        "### .WaitReady {#waitready}\n\n\
         <div class=\"badges\"><span class=\"badge badge--server\">server</span> <span class=\"badge badge--yields\">yields</span></div>\n\n\
         <div class=\"api-signature\">\n\n```lua wrap\nServer.WaitReady(player: Player, info: ReadyInfo?): boolean\n```\n\n</div>\n\n\
         Types: [`ReadyInfo`](../types/#readyinfo)\n\nWaits for the handshake; see [`Server.OnReady`](./#onready).\n"
    ), "{server}");
    // The undocumented container held by `Server.Exchange` is shown inside, after the property.
    assert!(server.contains("## Exchange {#exchange}\n\n### .Exchange {#exchange_1}\n"), "{server}");
    assert!(server.contains("Server.Exchange: Exchange\n```\n\n</div>\n\n### .Exchange.Attempt {#exchange-attempt}\n"), "{server}");
    assert!(server.contains("Server.Exchange.Attempt(a: Player): boolean"), "{server}");
    assert!(!server.contains("_Hidden"));
    // Types behind a class link to the class page.
    let net = file(&output, "site/docs/api/net.md");
    assert!(net.contains("Types: [`Connection`](../connection/)"), "{net}");
    assert!(net.contains(":::note[Note]\nTwice is an error.\n:::"), "{net}");
    assert!(net.contains("Networking. See [`Net.Define`](./#define)."), "{net}");
    let connection = file(&output, "site/docs/api/connection.md");
    assert!(connection.contains("### :Disconnect {#disconnect}"), "{connection}");
}

#[test]
fn the_types_page_numbers_repeated_anchors() {
    let model = model();
    let output = starlight(&config(), &[&model], &sources()).unwrap();
    let types = file(&output, "site/docs/api/types.md");
    assert!(types.contains("## Delivery {#delivery}\n\n### Delivery {#delivery_1}\n"), "{types}");
    assert!(types.contains(
        "| Field | Type | What it is |\n| --- | --- | --- |\n| `Player` | `Player` | who `a \\| b` is |\n\
         | `Server` | [`Server?`](../server/) | where |\n"
    ), "{types}");
    assert!(types.contains("type Delivery = \"Reliable\" | \"Unreliable\""), "{types}");
    assert!(!types.contains("### Connection"), "a type behind a class is documented by the class");
}

#[test]
fn guides_are_converted() {
    let model = model();
    let output = starlight(&config(), &[&model], &sources()).unwrap();
    let delivery = file(&output, "site/docs/delivery.md");
    assert!(delivery.starts_with(
        "---\ntitle: \"Delivery & Order\"\neditUrl: \"https://github.com/me/signet/edit/main/docs/guide/delivery.md\"\n---\n\
         <span id=\"delivery-order\"></span>\n\nVersion 1.2.3. Call [`Server.WaitReady`](../api/server/#waitready) first, or [Server.Nope].\n\n\
         :::caution[Mind the gap]\nIt drops.\n:::\n\n\n## Ordering {#ordering}\n\n## Ordering {#ordering_1}\n"
    ), "{delivery}");
    assert!(delivery.contains(
        "See [the top](#delivery-order), [API](../api/server/#waitready), \
         [src](https://github.com/me/signet/blob/main/src/init.luau), [gone](../missing.md) and [play](../playground/?x=1)."
    ), "{delivery}");
    assert!(delivery.contains("```lua\n-- [Server.WaitReady](x.md)\n```"), "code is left alone");
    let guide = file(&output, "site/docs/guide.md");
    assert!(guide.contains("Read [delivery](../delivery/#ordering) and [the log](../changelog/)."), "{guide}");
    let changelog = file(&output, "site/docs/changelog.md");
    assert!(changelog.contains("lastUpdated: 2026-01-02T03:04:05+00:00\n"), "{changelog}");
    assert!(changelog.contains("tableOfContents: { minHeadingLevel: 2, maxHeadingLevel: 2 }"), "{changelog}");
    assert!(changelog.contains("## 0.1.0 {#010}"), "{changelog}");
    // A relative link names a page only in the page's own case: this one is a repo file.
    assert!(
        changelog.contains("See [delivery](../delivery/) and [DELIVERY.md](https://github.com/me/signet/blob/main/DELIVERY.md)."),
        "{changelog}"
    );
}

#[test]
fn hidden_example_lines_are_left_out_of_pages() {
    let model = model();
    let mut sources = sources();
    sources.texts.insert(
        "docs/guide/setup.md".to_owned(),
        "# Setup\n\n```lua\n--# local Net = require(script.Net)\n\nNet.Define(\"Ping\")\n--# Net.Server.WaitReady(player)\n```\n\n\
         ```text\n--# kept\n```\n"
            .to_owned(),
    );
    let output = starlight(&config(), &[&model], &sources).unwrap();
    let setup = file(&output, "site/docs/setup.md");
    assert!(setup.contains("```lua\nNet.Define(\"Ping\")\n```\n\n```text\n--# kept\n```\n"), "{setup}");
}

#[test]
fn the_overview_and_sidebar_follow_the_order() {
    let model = model();
    let output = starlight(&config(), &[&model], &sources()).unwrap();
    let index = file(&output, "site/docs/api/index.md");
    assert!(index.contains(
        "| [Server](server/) | The server lifecycle API. |\n\
         | Objects | What calls return: [Connection](connection/). |\n\
         | [Net](net/) | Networking. |\n| [Types](types/) | Types. |"
    ), "{index}");
    assert!(index.contains("editUrl: false"));
    let sidebar = file(&output, "site/sidebar.json");
    assert_eq!(
        sidebar,
        r#"{
  "version": "1.2.3",
  "api": [
    {
      "label": "Using the API",
      "slug": "api"
    },
    {
      "label": "Server",
      "slug": "api/server"
    },
    {
      "label": "Objects",
      "collapsed": true,
      "items": [
        {
          "label": "Connection",
          "slug": "api/connection"
        }
      ]
    },
    {
      "label": "Net",
      "slug": "api/net"
    },
    {
      "label": "Types",
      "slug": "api/types"
    }
  ]
}
"#
    );
}

#[test]
fn links_are_reported_for_checks() {
    let model = model();
    let output = starlight(&config(), &[&model], &sources()).unwrap();
    let delivery: Vec<(u32, &str, &LinkTarget)> = output
        .links
        .iter()
        .filter(|link| link.file == "docs/guide/delivery.md")
        .map(|link| (link.line, link.written.as_str(), &link.target))
        .collect();
    let page = |page: &str, anchor: Option<&str>| LinkTarget::Page { page: page.to_owned(), anchor: anchor.map(str::to_owned) };
    assert_eq!(
        delivery,
        [
            (3, "Server.WaitReady", &page("api/server.md", Some("waitready"))),
            (3, "Server.Nope", &LinkTarget::Symbol { text: "Server.Nope".to_owned() }),
            (13, "#delivery-order", &page("delivery.md", Some("delivery-order"))),
            (13, "/api/Server#WaitReady", &page("api/server.md", Some("waitready"))),
            (13, "../../src/init.luau", &LinkTarget::File { path: "src/init.luau".to_owned() }),
            (13, "missing.md", &LinkTarget::Missing { path: "missing.md".to_owned() }),
        ]
    );
    let anchors = &output.pages.iter().find(|page| page.page == "delivery.md").unwrap().anchors;
    assert_eq!(anchors, &["delivery-order", "ordering", "ordering_1"]);
}

/// A doc comment whose description starts on `first` and is `text`, one file line per line.
fn doc(file: &str, first: u32, text: &str, tags: Vec<gloss_doc::Tag>) -> gloss_model::DocSource {
    let count = text.split('\n').count();
    let block = gloss_doc::DocBlock {
        description: text.to_owned(),
        description_lines: (0..count).map(|i| first as usize + i).collect(),
        tags,
        ..gloss_doc::DocBlock::default()
    };
    gloss_model::DocSource {
        file: file.to_owned(),
        line: first - 1,
        end_line: first + count as u32,
        form: gloss_model::DocForm::Block,
        attached: true,
        block,
        signature: None,
        review: None,
        signature_line: None,
        review_line: None,
    }
}

#[test]
fn page_links_in_docs_are_reported_where_they_are_written() {
    let mut model = model();
    let text = "Waits for the handshake.\n\nSee [ordering](../delivery.md#ordering), [the top](/delivery/), \
                [gone](../nope.md), [here](#nope) and [mail](mailto:me@example.dev).\n\n```lua\n-- [x](../code.md)\n```";
    let wait = model.items.get_mut("Server.WaitReady").unwrap();
    wait.description = Some(text.to_owned());
    wait.attrs.deprecated =
        Some(gloss_model::Deprecated { version: None, desc: Some("Use [the guide](../guide.md) instead.".to_owned()) });
    let deprecated = gloss_doc::Tag {
        line: 30,
        kind: gloss_doc::TagKind::Deprecated { version: None, desc: Some("Use [the guide](../guide.md) instead.".to_owned()) },
    };
    wait.doc = Some(doc("src/Server.luau", 20, text, vec![deprecated]));
    // A field documented by a `---` comment of its own, and a container whose docs have no lines.
    let info = model.items.get_mut("type Net.ReadyInfo").unwrap();
    info.fields[1].desc = Some("where, see [nowhere](../void.md)".to_owned());
    info.fields[1].line = Some(44);
    info.code = Some(gloss_model::CodeSource { file: "src/Types.luau".to_owned(), line: 40, end_line: 46, ..Default::default() });
    let server = model.items.get_mut("Server").unwrap();
    server.description = Some("The server lifecycle API, after [the guide](../missing.md).".to_owned());
    server.doc = Some(doc("src/Server.luau", 3, "", Vec::new()));

    let output = starlight(&config(), &[&model], &sources()).unwrap();
    let from_docs: Vec<(&str, u32, &str, &LinkTarget)> = output
        .links
        .iter()
        .filter(|link| link.file.starts_with("src/"))
        .map(|link| (link.file.as_str(), link.line, link.written.as_str(), &link.target))
        .collect();
    let page = |page: &str, anchor: Option<&str>| LinkTarget::Page { page: page.to_owned(), anchor: anchor.map(str::to_owned) };
    let missing = |path: &str| LinkTarget::Missing { path: path.to_owned() };
    assert_eq!(
        from_docs,
        [
            ("src/Server.luau", 30, "../guide.md", &page("guide.md", None)),
            ("src/Server.luau", 22, "../delivery.md#ordering", &page("delivery.md", Some("ordering"))),
            ("src/Server.luau", 22, "/delivery/", &page("delivery.md", None)),
            ("src/Server.luau", 22, "../nope.md", &missing("nope.md")),
            ("src/Server.luau", 22, "#nope", &page("api/server.md", Some("nope"))),
            // No line holds it in the comment: the comment's first line.
            ("src/Server.luau", 2, "../missing.md", &missing("missing.md")),
            ("src/Types.luau", 44, "../void.md", &missing("void.md")),
        ]
    );
}

#[test]
fn hover_links_go_to_the_site() {
    let model = model();
    let links = crate::HoverLinks::new(&config(), &[&model], &sources()).unwrap();
    assert_eq!(links.address(), Some("https://example.dev"));
    let summary = |id: Option<&str>, text: &str| links.summary("me/signet", id, text);
    // Page links are resolved from the item's page; the text ends up on one line.
    assert_eq!(
        summary(Some("Server.WaitReady"), "Waits; see [Server.OnReady], [ordering](../delivery.md#ordering)\nand [the top](#Lifecycle)."),
        "Waits; see [`Server.OnReady`](https://example.dev/api/server/#onready), \
         [ordering](https://example.dev/delivery/#ordering) and [the top](https://example.dev/api/server/#lifecycle)."
    );
    // A method, containers, a site-absolute link and a route the config lists.
    assert_eq!(
        summary(Some("Net.Define"), "[Connection.Disconnect] on [Connection] from [Net]; [the guide](/guide/), [play](../playground/)."),
        "[`Connection:Disconnect`](https://example.dev/api/connection/#disconnect) on \
         [`Connection`](https://example.dev/api/connection/) from [`Net`](https://example.dev/api/net/); \
         [the guide](https://example.dev/guide/), [play](https://example.dev/playground/)."
    );
    // Scheme links, images and code stay; links to nothing shown become plain text.
    assert_eq!(
        summary(
            Some("Server.WaitReady"),
            "[Luau](https://luau.org), ![logo](logo.png), `[Server.OnReady]`, [gone](../nope.md), [Server.Nope], [Server._Hidden]."
        ),
        "[Luau](https://luau.org), ![logo](logo.png), `[Server.OnReady]`, gone, [Server.Nope], `Server._Hidden`."
    );
    // With no page to start from, relative page links are plain text.
    assert_eq!(
        summary(None, "See [ordering](../delivery.md#ordering), [the guide](/guide/) and [Server.OnReady]."),
        "See ordering, [the guide](https://example.dev/guide/) and [`Server.OnReady`](https://example.dev/api/server/#onready)."
    );
    assert_eq!(summary(Some("Server.WaitReady"), "No  links\nhere."), "No links here.");
}

#[test]
fn hover_links_without_a_site_are_plain_text() {
    let model = model();
    let config = StarlightConfig { site: None, ..config() };
    let links = crate::HoverLinks::new(&config, &[&model], &sources()).unwrap();
    assert_eq!(links.address(), None);
    assert_eq!(
        links.summary(
            "me/signet",
            Some("Server.WaitReady"),
            "Waits; see [Server.OnReady], [Connection.Disconnect], [ordering](../delivery.md#ordering) and [Luau](https://luau.org)."
        ),
        "Waits; see `Server.OnReady`, `Connection:Disconnect`, ordering and [Luau](https://luau.org)."
    );
}

#[test]
fn llms_lists_pages_and_members() {
    let model = model();
    let output = starlight(&config(), &[&model], &sources()).unwrap();
    let llms = file(&output, "site/llms.txt");
    assert!(llms.starts_with("# Signet\n\n> Networking.\n\n## Docs\n\n"), "{llms}");
    assert!(llms.contains("- [Delivery & Order](https://example.dev/delivery/): Version 1.2.3."), "{llms}");
    assert!(llms.contains("## API\n\n- [Server](https://example.dev/api/server/): The server lifecycle API.\n"), "{llms}");
    assert!(llms.contains("- [Server.WaitReady](https://example.dev/api/server/#waitready): Waits.\n"), "{llms}");
    assert!(llms.contains("- [Server.Exchange.Attempt](https://example.dev/api/server/#exchange-attempt): Trades.\n"), "{llms}");
    assert!(llms.contains("## Types\n\n- [Delivery](https://example.dev/api/types/#delivery_1): How a message travels.\n"), "{llms}");
}

#[test]
fn a_class_with_no_docs_shows_its_types() {
    let mut model = model();
    let connection = model.items.get_mut("Connection").unwrap();
    connection.summary = None;
    connection.description = None;
    let ty = model.items.get_mut("type Net.Connection").unwrap();
    ty.summary = Some("A live subscription.".to_owned());
    ty.description = Some("A live subscription. End it with [Connection:Disconnect].".to_owned());
    // A held container whose type has docs gets a page of its own.
    let exchange = item(json!({ "id": "type Net.Exchange", "kind": "type", "parent": "Net",
        "summary": "Trading.", "description": "Trading between players." }));
    model.items.insert(exchange.id.clone(), exchange);
    model.class_types.insert("Exchange".to_owned(), "type Net.Exchange".to_owned());
    let output = starlight(&config(), &[&model], &sources()).unwrap();
    let connection = file(&output, "site/docs/api/connection.md");
    assert!(connection.contains("A live subscription. End it with [`Connection:Disconnect`](./#disconnect)."), "{connection}");
    let llms = file(&output, "site/llms.txt");
    assert!(llms.contains("(https://example.dev/api/connection/): A live subscription.\n"), "{llms}");
    let exchange = file(&output, "site/docs/api/exchange.md");
    assert!(exchange.contains("Trading between players."), "{exchange}");
    assert!(!file(&output, "site/docs/api/server.md").contains("## Exchange"));
}

#[test]
fn a_property_holding_a_container_shows_its_docs_when_it_has_none() {
    let mut model = model();
    let property = model.items.get_mut("Net.Server").unwrap();
    property.summary = None;
    property.description = None;
    let output = starlight(&config(), &[&model], &sources()).unwrap();
    let net = file(&output, "site/docs/api/net.md");
    let entry = net.split("### .Server").nth(1).and_then(|rest| rest.split("\n### ").next()).unwrap_or_default();
    assert!(entry.contains("The server lifecycle API."), "{net}");
    let llms = file(&output, "site/llms.txt");
    assert!(llms.contains("/api/net/#server): The server lifecycle API.\n"), "{llms}");
}

#[test]
fn llms_prefers_the_manifest_description() {
    let model = model();
    let mut sources = sources();
    sources.descriptions.insert(model.name.clone(), "Typed networking.".to_owned());
    sources.texts.insert("docs/guide/bold.md".to_owned(), "# Bold\n\n- a list\n\n**Bold** opens this [one](x.md).\n".to_owned());
    let output = starlight(&config(), &[&model], &sources).unwrap();
    let llms = file(&output, "site/llms.txt");
    assert!(llms.starts_with("# Signet\n\n> Typed networking.\n\n## Docs\n\n"), "{llms}");
    assert!(llms.contains("- [Bold](https://example.dev/bold/): **Bold** opens this one.\n"), "{llms}");
}

#[test]
fn output_is_deterministic() {
    let model = model();
    let first = starlight(&config(), &[&model], &sources()).unwrap();
    let second = starlight(&config(), &[&model], &sources()).unwrap();
    assert_eq!(first.files, second.files);
}

#[test]
fn markdown_pages_read_on_github() {
    let model = model();
    let config = MarkdownConfig { dir: "docs/reference".to_owned(), ..MarkdownConfig::default() };
    let output = markdown(&config, Some(&self::config()), &[&model], &sources()).unwrap();
    let paths: Vec<&str> = output.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "docs/reference/net.md",
            "docs/reference/server.md",
            "docs/reference/connection.md",
            "docs/reference/types.md",
            "docs/reference/README.md",
        ]
    );
    let server = file(&output, "docs/reference/server.md");
    assert!(server.starts_with("# Server\n\nThe server lifecycle API. Use [`Server.WaitReady`](#waitready).\n\n## Lifecycle\n\n### .WaitReady\n\n`server` `yields`\n\n```lua\nServer.WaitReady(player: Player, info: ReadyInfo?): boolean\n```\n\nTypes: [`ReadyInfo`](types.md#readyinfo)\n"), "{server}");
    assert!(server.contains("### .Exchange.Attempt\n"), "{server}");
    let net = file(&output, "docs/reference/net.md");
    assert!(net.contains("> [!NOTE]\n> Twice is an error."), "{net}");
    let readme = file(&output, "docs/reference/README.md");
    assert!(readme.contains("- [Server](server.md): The server lifecycle API.\n- Objects: [Connection](connection.md)\n"), "{readme}");
}

#[test]
fn page_conflicts_and_bad_paths_are_errors() {
    let model = model();
    let mut config = config();
    config.pages.insert("api/server.md".to_owned(), PageSource::Path("CHANGELOG.md".to_owned()));
    let error = starlight(&config, &[&model], &sources()).unwrap_err();
    assert!(error.contains("two pages would be written to `api/server.md`"), "{error}");
    let mut config = self::config();
    config.dir = "../outside".to_owned();
    assert!(starlight(&config, &[&model], &sources()).is_err());
    let mut config = self::config();
    config.packages = vec!["nope".to_owned()];
    assert!(starlight(&config, &[&model], &sources()).unwrap_err().contains("no package named `nope`"));
}
