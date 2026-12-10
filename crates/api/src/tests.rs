use std::collections::BTreeMap;

use gloss_model::{Item, PackageModel};
use serde_json::json;

use super::*;

fn item(value: serde_json::Value) -> Item {
    let mut value = value;
    let object = value.as_object_mut().unwrap();
    object.entry("declared").or_insert(json!("code"));
    let id = object["id"].as_str().unwrap().to_owned();
    let name = id.rsplit(['.', ':', ' ']).next().unwrap().to_owned();
    object.entry("name").or_insert(json!(name));
    serde_json::from_value(value).unwrap()
}

fn signature(text: &str) -> serde_json::Value {
    json!({ "text": text, "params": [], "returns": [] })
}

fn code(extra: serde_json::Value) -> serde_json::Value {
    let mut value = json!({ "file": "src/init.luau", "line": 1, "end_line": 1, "public": true });
    value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    value
}

/// A model with nested containers, classes, hidden items and types of every shape.
fn model() -> PackageModel {
    let items = vec![
        item(json!({ "id": "Net", "kind": "namespace", "summary": "Networking.",
            "members": ["Net.Version", "Net.Server", "Net.Define", "Net._Private"] })),
        item(json!({ "id": "Net.Server", "kind": "property", "parent": "Net", "ty": "Server" })),
        item(json!({ "id": "Net.Define", "kind": "function", "parent": "Net",
            "signature": signature("Net.Define<D>(\n\tname: string,\n\tdefs: D\n): Bundle<D>") })),
        item(json!({ "id": "Net.Version", "kind": "property", "parent": "Net", "ty": "string" })),
        item(json!({ "id": "Net._Private", "kind": "function", "parent": "Net", "signature": signature("Net._Private()") })),
        item(json!({ "id": "Server", "kind": "namespace", "summary": "The server half.",
            "members": ["Server.WaitReady", "Server.Exchange", "Server.Old"] })),
        item(json!({ "id": "Server.WaitReady", "kind": "function", "parent": "Server",
            "signature": signature("Server.WaitReady(player: Player, timeout: number?): boolean"),
            "attrs": { "realm": ["server"], "yields": true } })),
        item(json!({ "id": "Server.Exchange", "kind": "property", "parent": "Server", "ty": "Exchange" })),
        item(json!({ "id": "Server.Old", "kind": "function", "parent": "Server", "declared": "docs",
            "signature": signature("Server.Old()"),
            "attrs": { "deprecated": { "version": "2.0" }, "unreleased": true } })),
        item(json!({ "id": "Exchange", "kind": "namespace", "members": ["Exchange.Attempt"] })),
        item(json!({ "id": "Exchange.Attempt", "kind": "function", "parent": "Exchange",
            "signature": signature("Exchange.Attempt(a: Player): boolean") })),
        item(json!({ "id": "Connection", "kind": "class", "summary": "A subscription.",
            "members": ["Connection:Disconnect", "Connection.Connected"] })),
        item(json!({ "id": "Connection:Disconnect", "kind": "method", "parent": "Connection",
            "signature": signature("Connection:Disconnect()") })),
        item(json!({ "id": "Connection.Connected", "kind": "property", "parent": "Connection", "ty": "boolean",
            "attrs": { "readonly": true } })),
        item(json!({ "id": "Remote", "kind": "class", "summary": "A remote.", "members": ["Remote.__call"],
            "attrs": { "realm": ["client", "server"] } })),
        item(json!({ "id": "Remote.__call", "kind": "callable", "parent": "Remote",
            "signature": signature("Remote(name: string): Remote"), "attrs": { "realm": ["client", "server"] } })),
        item(json!({ "id": "type Net.Connection", "kind": "type", "parent": "Net", "public_path": "Net.Connection",
            "ty": "{ Connected: boolean }", "fields": [{ "name": "Connected", "ty": "boolean" }] })),
        item(json!({ "id": "type Net.Mode", "kind": "type", "parent": "Net", "public_path": "Net.Mode",
            "ty": "\"a\" | \"b\"" })),
        item(json!({ "id": "type Net.Options", "kind": "type", "parent": "Net", "public_path": "Net.Options",
            "code": code(json!({ "generics": ["T"] })),
            "ty": "{ Template: T, read Verbose: boolean? }",
            "fields": [
                { "name": "Verbose", "ty": "boolean?", "access": "read" },
                { "name": "Template", "ty": "T" }
            ] })),
        item(json!({ "id": "type Net.Map", "kind": "type", "parent": "Net", "public_path": "Net.Map",
            "ty": "{ [string]: number }" })),
        item(json!({ "id": "type Net.Mixed", "kind": "type", "parent": "Net", "public_path": "Net.Mixed",
            "ty": "{ Name: string, [string]: any }", "fields": [{ "name": "Name", "ty": "string" }],
            "attrs": { "deprecated": {} } })),
        item(json!({ "id": "type Net.NetSide", "kind": "type_function", "parent": "Net", "public_path": "Net.NetSide",
            "code": code(json!({ "declaration": "export type function NetSide(defs: type, side: type): type" })) })),
        item(json!({ "id": "type Net.Shape", "kind": "type", "parent": "Net", "declared": "docs",
            "summary": "Declared in docs.", "fields": [{ "name": "Size", "ty": "number" }, { "name": "Kind" }] })),
        item(json!({ "id": "type Net.Internal", "kind": "type", "parent": "Net", "ty": "number" })),
    ];
    PackageModel {
        name: "me/net".into(),
        entry: "src/init.luau".into(),
        root: "Net".into(),
        containers: ["Net", "Server", "Exchange", "Connection", "Remote"].map(String::from).to_vec(),
        items: items.into_iter().map(|item| (item.id.clone(), item)).collect(),
        aliases: BTreeMap::from([
            ("Net.Server".to_owned(), "Server".to_owned()),
            ("Server.Exchange".to_owned(), "Exchange".to_owned()),
        ]),
        class_types: BTreeMap::from([("Connection".to_owned(), "type Net.Connection".to_owned())]),
        ..PackageModel::default()
    }
}

const EXPECTED: &[&str] = &[
    "class Connection",
    "property Connection.Connected: boolean [read-only]",
    "method Connection:Disconnect()",
    "namespace Net",
    "function Net.Define<D>(name: string, defs: D): Bundle<D>",
    "property Net.Server: Server",
    "property Net.Version: string",
    "class Remote [server] [client]",
    "call Remote(name: string): Remote [server] [client]",
    "namespace Server",
    "property Server.Exchange: Exchange",
    "function Server.Exchange.Attempt(a: Player): boolean",
    "function Server.Old() [deprecated] [unreleased]",
    "function Server.WaitReady(player: Player, timeout: number?): boolean [server] [yields]",
    "type Map = { [string]: number }",
    "type Mixed = { Name: string, [string]: any } [deprecated]",
    "type Mode = \"a\" | \"b\"",
    "type function NetSide(defs: type, side: type): type",
    "type Options<T>",
    "field Options.Template: T",
    "field Options.Verbose: boolean? [read]",
    "type Shape",
    "field Shape.Kind",
    "field Shape.Size: number",
];

#[test]
fn the_file_has_a_header_and_a_final_newline() {
    let text = render(&model());
    let mut expected = String::from(
        "# The public API of me/net, one name per line.\n\
         # Generated by `gloss api --write`; edit the code, not this file.\n",
    );
    for line in EXPECTED {
        expected.push_str(line);
        expected.push('\n');
    }
    assert_eq!(text, expected);
    assert!(!text.contains('\r'));
}

#[test]
fn reordering_source_does_not_change_the_file() {
    let before = render(&model());
    let mut shuffled = model();
    shuffled.containers.reverse();
    for item in shuffled.items.values_mut() {
        item.members.reverse();
        item.fields.reverse();
    }
    // Doc comments in another order change the site's member order, not the snapshot's.
    for (index, id) in ["Server.WaitReady", "Server.Old", "Net.Define"].iter().enumerate() {
        let item = shuffled.items.get_mut(*id).unwrap();
        item.doc = Some(serde_json::from_value(json!({
            "file": "src/init.luau", "line": 100 - index, "end_line": 100 - index, "form": "triple_dash", "attached": true
        })).unwrap());
    }
    assert_eq!(render(&shuffled), before);
}

#[test]
fn whitespace_is_normalized_to_one_line() {
    let mut model = model();
    let define = model.items.get_mut("Net.Define").unwrap();
    define.signature.as_mut().unwrap().text = "Net.Define<D>(  name: string,\r\n    defs: D ): Bundle<D>".into();
    let mode = model.items.get_mut("type Net.Mode").unwrap();
    mode.ty = Some("{\n\tName: string,\n\tSize: number\n}".into());
    let lines = lines(&model);
    assert!(lines.contains(&"function Net.Define<D>(name: string, defs: D): Bundle<D>".to_owned()), "{lines:#?}");
    // A table whose fields the model doesn't list is one line.
    assert!(lines.contains(&"type Mode = { Name: string, Size: number }".to_owned()), "{lines:#?}");
}

#[test]
fn flags_keep_their_order() {
    let attrs: Attrs = serde_json::from_value(json!({
        "realm": ["plugin", "client", "server"], "yields": true, "readonly": true,
        "deprecated": {}, "unreleased": true, "tags": ["Lifecycle"], "since": "1.0"
    }))
    .unwrap();
    assert_eq!(flags(&attrs, Some("write")), ["server", "client", "plugin", "yields", "read-only", "write", "deprecated", "unreleased"]);
    assert_eq!(flags(&Attrs::default(), Some("read")), ["read"]);
    assert!(flags(&Attrs::default(), None).is_empty());
    let all: Vec<&str> = flags(&attrs, Some("read"));
    assert!(all.iter().all(|flag| FLAGS.contains(flag)));
}

#[test]
fn hidden_items_and_types_behind_a_class_are_left_out() {
    let lines = lines(&model());
    for absent in ["_Private", "Internal", "type Connection", "field Connection"] {
        assert!(!lines.iter().any(|line| line.contains(absent)), "{absent}: {lines:#?}");
    }
    // `Exchange` is shown on `Server`'s page, so it has no line of its own.
    assert!(!lines.iter().any(|line| line.starts_with("namespace Exchange") || line.starts_with("function Exchange")));
}

#[test]
fn docs_on_the_property_holding_a_container_change_no_line() {
    let mut model = model();
    let before = lines(&model);
    model.items.get_mut("Server.Exchange").unwrap().summary = Some("Trading between players.".to_owned());
    assert_eq!(lines(&model), before);
}

#[test]
fn parsing_reads_entries_back_by_key() {
    let text = render(&model()).replace('\n', "\r\n") + "\r\n\r\n# a note\r\n";
    let entries = parse(&text);
    assert_eq!(entries.len(), EXPECTED.len());
    let keys: Vec<&str> = entries.keys().collect();
    assert_eq!(
        keys,
        [
            "class Connection",
            "property Connection.Connected",
            "method Connection:Disconnect",
            "namespace Net",
            "function Net.Define",
            "property Net.Server",
            "property Net.Version",
            "class Remote",
            "call Remote",
            "namespace Server",
            "property Server.Exchange",
            "function Server.Exchange.Attempt",
            "function Server.Old",
            "function Server.WaitReady",
            "type Map",
            "type Mixed",
            "type Mode",
            "type function NetSide",
            "type Options",
            "field Options.Template",
            "field Options.Verbose",
            "type Shape",
            "field Shape.Kind",
            "field Shape.Size",
        ]
    );
    assert_eq!(entries.get("field Options.Verbose"), Some(&["field Options.Verbose: boolean? [read]".to_owned()][..]));
    assert_eq!(parse(&render(&model())), entries);
}

#[test]
fn keys_stop_at_generics_parameters_types_definitions_and_flags() {
    assert_eq!(key("namespace Net"), "namespace Net");
    assert_eq!(key("class Remote [server]"), "class Remote");
    assert_eq!(key("call Scribe<T>(options: ScribeOptions<T>): Bundle<T>"), "call Scribe");
    assert_eq!(key("property Net.Version"), "property Net.Version");
    assert_eq!(key("property Net.Version [read-only]"), "property Net.Version");
    assert_eq!(key("method Connection:Disconnect()"), "method Connection:Disconnect");
    assert_eq!(key("function Server.Exchange.Attempt(a: Player)"), "function Server.Exchange.Attempt");
    assert_eq!(key("type Bundle<T, S = any> = BuildBundleType<T, S>"), "type Bundle");
    assert_eq!(key("type Transport.Stats"), "type Transport.Stats");
    assert_eq!(key("type function Ids"), "type function Ids");
    assert_eq!(key("type functional = number"), "type functional");
    assert_eq!(key("  field Shape.Kind  "), "field Shape.Kind");
}

#[test]
fn names_that_print_alike_share_a_key() {
    let entries = Entries::from_lines(["type Options = number", "type Options = string"]);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries.keys().count(), 1);
    let swapped = Entries::from_lines(["type Options = string", "type Options = number"]);
    assert!(compare(&entries, &swapped).is_empty());
}

fn diff(old: &[&str], new: &[&str]) -> Diff {
    compare(&Entries::from_lines(old), &Entries::from_lines(new))
}

#[test]
fn changes_are_classified_by_key() {
    let old = [
        "namespace Net",
        "function Net.Define(name: string): Remote",
        "function Net.Old()",
        "property Net.Version: string",
        "type Options",
        "field Options.Verbose: boolean",
        "type Mode = \"a\" | \"b\"",
    ];
    let new = [
        "namespace Net",
        "function Net.Define<D>(name: string): Remote",
        "function Net.New(): Remote",
        "property Net.Version: string [deprecated]",
        "type Mode = \"a\" | \"b\"",
        "type Options",
        "field Options.Template: T",
        "field Options.Verbose: boolean",
    ];
    let diff = diff(&old, &new);
    let keys = |list: &[EntryChange]| list.iter().map(|change| change.key.clone()).collect::<Vec<_>>();
    assert_eq!(keys(&diff.removed), ["function Net.Old"]);
    // A new generic parameter and a new flag change an entry; they don't replace it.
    assert_eq!(keys(&diff.changed), ["function Net.Define", "property Net.Version"]);
    assert_eq!(keys(&diff.added), ["function Net.New", "field Options.Template"]);
    assert_eq!(diff.breaking(), 3);
    assert_eq!(diff.summary(), "1 removed, 2 changed, 2 added (3 may break callers)");
    assert_eq!(diff.changed[0].old, ["function Net.Define(name: string): Remote"]);
    assert_eq!(diff.changed[0].new, ["function Net.Define<D>(name: string): Remote"]);
    assert_eq!(
        diff.listing(),
        "Removed, may break callers:\n\
         \x20 - function Net.Old()\n\
         \n\
         Changed, may break callers:\n\
         \x20 - function Net.Define(name: string): Remote\n\
         \x20 + function Net.Define<D>(name: string): Remote\n\
         \x20 - property Net.Version: string\n\
         \x20 + property Net.Version: string [deprecated]\n\
         \n\
         Added:\n\
         \x20 + function Net.New(): Remote\n\
         \x20 + field Options.Template: T\n"
    );
}

#[test]
fn summaries_name_only_the_changes_there_are() {
    assert_eq!(diff(&["function A()"], &["function A(x: number)"]).summary(), "1 changed (1 may break callers)");
    assert_eq!(diff(&[], &["function A()", "function B()"]).summary(), "2 added");
    assert_eq!(diff(&["function A()"], &[]).summary(), "1 removed (1 may break callers)");
    let same = diff(&["function A()", "function B()"], &["function B()", "function A()"]);
    assert!(same.is_empty());
    assert_eq!(same.summary(), "no changes");
    assert_eq!(same.listing(), "");
    let many: Vec<String> = (0..1200).map(|n| format!("function F{n}()")).collect();
    assert_eq!(compare(&Entries::default(), &Entries::from_lines(&many)).summary(), "1,200 added");
}

#[test]
fn snapshot_paths_use_the_short_name() {
    assert_eq!(snapshot_path("api", "ericplane/signet"), "api/signet.api");
    assert_eq!(snapshot_path("", "Basic"), "Basic.api");
    assert_eq!(snapshot_path("docs/api-snapshots", "ScribeUIAdapters/ScribeFusion"), "docs/api-snapshots/ScribeFusion.api");
    assert_eq!(snapshot_path("api", "my lib: v2"), "api/my_lib__v2.api");
    assert_eq!(short_name("ericplane/signet"), "signet");
}

#[test]
fn the_config_table() {
    let config: ApiConfig = toml::from_str("").unwrap();
    assert_eq!(config, ApiConfig::default());
    assert_eq!(config.folder().unwrap(), "api");
    let config: ApiConfig = toml::from_str("dir = './snapshots/'\npackages = ['signet']").unwrap();
    assert_eq!(config.folder().unwrap(), "snapshots");
    assert_eq!(config.packages, ["signet"]);
    assert_eq!(ApiConfig { dir: ".".into(), ..ApiConfig::default() }.folder().unwrap(), "");
    for bad in ["", "/api", "../api", "C:/api", "api/../../x"] {
        let error = ApiConfig { dir: bad.into(), ..ApiConfig::default() }.folder().unwrap_err();
        assert!(error.contains("[api] dir must be a folder inside the project"), "{bad}: {error}");
    }
    let error = toml::from_str::<ApiConfig>("folder = 'api'").unwrap_err().to_string();
    assert!(error.contains("unknown field `folder`"), "{error}");
}
