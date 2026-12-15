//! Parsing, mapping, the four rules and comment writing, on a small package.

use gloss_check::Rule;
use gloss_model::PackageModel;
use serde_json::{Value, json};

use crate::layout::indent_unit;
use crate::parse::{DeclKind, Ty, parse};
use crate::{DocsMode, DtsConfig, Input, Outcome, PackageConfig, check};

const FILE: &str = "types/index.d.ts";

const DTS: &str = "\
declare namespace Net {
\t/** Old text. */
\tfunction Define(name: string, opts?: unknown): void;
\tconst Version: string;
\t/** @deprecated Gone. */
\tfunction Old(): void;
\tinterface Options {
\t\tTimeout?: number;
\t\tExtra?: boolean;
\t}
\tinterface ServerApi {
\t\t/**
\t\t * Sends
\t\t * data.
\t\t * @example
\t\t *     Server.Fire(player, 1)
\t\t */
\t\treadonly Fire: (this: void, player: Player, value: unknown) => void;
\t\treadonly Ghost: () => void;
\t\t/** @hidden phantom */
\t\treadonly __T: never;
\t}
\tconst Empty: number;
\tconst Server: ServerApi;
}
export = Net;
";

fn item(id: &str, kind: &str, parent: Option<&str>, summary: &str, line: u32) -> (String, Value) {
    let name = id.rsplit(['.', ' ']).next().unwrap_or(id);
    let public_path = id.strip_prefix("type ").unwrap_or(id);
    let public_path = if public_path.starts_with("Net") { public_path.to_owned() } else { format!("Net.{public_path}") };
    let summary = (!summary.is_empty()).then_some(summary);
    let code = json!({ "file": "src/init.luau", "line": line, "end_line": line, "public": true });
    let item = json!({
        "id": id, "name": name, "kind": kind, "parent": parent, "declared": "code",
        "public_path": public_path, "summary": summary, "code": code,
    });
    (id.to_owned(), item)
}

fn with(mut item: (String, Value), key: &str, value: Value) -> (String, Value) {
    item.1[key] = value;
    item
}

fn params(names: &[&str]) -> Value {
    let params: Vec<Value> = names.iter().map(|name| json!({ "name": name })).collect();
    json!({ "text": "", "params": params, "returns": [] })
}

fn model() -> PackageModel {
    build(model_items(), &["Net", "Server"], json!({ "Net.Server": "Server" }))
}

fn model_items() -> [(String, Value); 10] {
    [
        item("Net", "namespace", None, "The package.", 1),
        with(item("Net.Define", "function", Some("Net"), "Declares events.", 2), "signature", params(&["name", "options?", "default?"])),
        item("Net.Version", "property", Some("Net"), "The version.", 3),
        with(
            item("Net.Old", "function", Some("Net"), "Old way.", 4),
            "attrs",
            json!({ "deprecated": { "version": null, "desc": "Use `Define`." } }),
        ),
        item("Net.Server", "property", Some("Net"), "", 5),
        item("Net.Empty", "property", Some("Net"), "", 6),
        item("Server", "namespace", None, "The server API.", 10),
        with(item("Server.Fire", "function", Some("Server"), "Sends data.", 11), "signature", params(&["player", "data"])),
        item("Server.Kick", "function", Some("Server"), "Kicks a player.", 12),
        with(
            item("type Net.Options", "type", Some("Net"), "Options.", 20),
            "fields",
            json!([
                { "name": "Timeout", "desc": "Seconds to wait.", "line": 21 },
                { "name": "Retries", "line": 22 },
            ]),
        ),
    ]
}

/// A model with one type, `Info`, whose fields have docs or not.
fn info_model() -> PackageModel {
    let fields = json!([
        { "name": "Name", "desc": "The name.", "line": 31 },
        { "name": "Size", "desc": "Bytes used.", "line": 32 },
        { "name": "Flags", "line": 33 },
        { "name": "Meta", "desc": "Extra data.", "line": 34 },
    ]);
    let info = with(item("type Net.Info", "type", Some("Net"), "", 30), "fields", fields);
    build([item("Net", "namespace", None, "", 1), info], &[], json!({}))
}

fn build(items: impl IntoIterator<Item = (String, Value)>, containers: &[&str], aliases: Value) -> PackageModel {
    let mut members: serde_json::Map<String, Value> = serde_json::Map::new();
    let mut all = serde_json::Map::new();
    for (id, item) in items {
        if let Some(parent) = item["parent"].as_str() {
            let list = members.entry(parent.to_owned()).or_insert_with(|| json!([]));
            list.as_array_mut().expect("a list").push(json!(id));
        }
        all.insert(id, item);
    }
    for (parent, list) in members {
        all[&parent]["members"] = list;
    }
    serde_json::from_value(json!({
        "name": "ericplane/net", "entry": "src/init.luau", "root": "Net",
        "containers": containers, "items": all, "aliases": aliases,
    }))
    .expect("a model")
}

fn config(toml: &str) -> PackageConfig {
    let config: DtsConfig = toml::from_str(&format!("[[packages]]\nfiles = [\"{FILE}\"]\n{toml}")).expect("a config");
    config.packages.into_iter().next().expect("one package")
}

fn check_with(model: &PackageModel, text: &str, config: &PackageConfig, mode: DocsMode, loose: &[String]) -> Outcome {
    let files = [parse(FILE, text).expect("parses")];
    let summary = |_: Option<&str>, text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    check(&Input { model, config, mode, files: &files, summary: &summary, loose })
}

fn run_with(text: &str, config: &PackageConfig, mode: DocsMode, loose: &[String]) -> Outcome {
    check_with(&model(), text, config, mode, loose)
}

fn run(text: &str, mode: DocsMode) -> Outcome {
    run_with(text, &config(""), mode, &[])
}

fn run_info(text: &str, mode: DocsMode) -> Outcome {
    check_with(&info_model(), text, &config(""), mode, &[])
}

/// `text` with the `Info` comments written, after checking that every comment found a place, that
/// only comments and whitespace changed, and that nothing is left to change.
fn laid_out(text: &str, mode: DocsMode) -> String {
    let outcome = run_info(text, mode);
    assert!(outcome.skipped.is_empty(), "{:?}", outcome.skipped);
    let new = written(text, &outcome);
    assert_eq!(crate::guard::same_tokens(text, &new), Ok(()), "{new}");
    assert!(run_info(&new, mode).edits.is_empty(), "{new}");
    new
}

fn messages(outcome: &Outcome, rule: Rule) -> Vec<String> {
    let found = outcome.diagnostics.iter().filter(|diagnostic| diagnostic.rule == rule);
    found.map(|diagnostic| format!("{}:{} {}", diagnostic.file, diagnostic.line, diagnostic.message)).collect()
}

fn written(text: &str, outcome: &Outcome) -> String {
    let edits: Vec<_> = outcome.edits.iter().map(|(_, edit)| edit.clone()).collect();
    gloss_edit::apply(text, &edits).expect("edits fit")
}

#[test]
fn parses_declarations_members_params_and_comments() {
    let file = parse(FILE, DTS).expect("parses");
    assert_eq!(file.export_assign.as_deref(), Some("Net"));
    let net = &file.decls[file.top[0]];
    assert_eq!((net.name.as_str(), net.kind, net.line), ("Net", DeclKind::Namespace, 1));
    let names: Vec<&str> = net.children.iter().map(|&id| file.decls[id].name.as_str()).collect();
    assert_eq!(names, ["Define", "Version", "Old", "Options", "ServerApi", "Empty", "Server"]);

    let define = &file.decls[net.children[0]];
    assert_eq!(define.doc.as_ref().map(|doc| doc.text.as_str()), Some("/** Old text. */"));
    let params: Vec<_> = define.params.iter().flatten().map(|param| param.name.as_deref()).collect();
    assert_eq!(params, [Some("name"), Some("opts")]);

    let api = &file.decls[net.children[4]];
    let fire = &file.decls[api.children[0]];
    assert_eq!((fire.kind, fire.line), (DeclKind::Property, 18));
    let params: Vec<_> = fire.params.iter().flatten().map(|param| param.name.as_deref()).collect();
    assert_eq!(params, [Some("player"), Some("value")], "`this` is left out");
    assert!(fire.doc.as_ref().is_some_and(|doc| doc.text.contains("@example")));
    let server = &file.decls[net.children[6]];
    assert_eq!(server.ty, Ty::Ref { name: "ServerApi".into(), args: Vec::new() });
}

#[test]
fn parses_extends_aliases_picks_and_rest_parameters() {
    let text = "\
interface A extends B<string>, C.D { f(this: void, ...rest: number[]): void }
type E = { x: number } & F<{ y: string }>;
type G = Pick<H, \"a\" | \"b\">;
declare namespace Outer.Inner { const z: number; }
";
    let file = parse("x.d.ts", text).expect("parses");
    let a = &file.decls[file.top[0]];
    assert_eq!(a.extends.len(), 2);
    assert!(matches!(&a.extends[1], Ty::Ref { name, .. } if name == "C.D"));
    let f = &file.decls[a.children[0]];
    assert_eq!(f.params.as_ref().map(|params| params[0].rest), Some(true));
    let e = &file.decls[file.top[1]];
    assert!(matches!(&e.ty, Ty::Intersection(parts) if parts.len() == 2));
    let g = &file.decls[file.top[2]];
    let Ty::Object(keys) = &g.ty else { panic!("{:?}", g.ty) };
    let keys: Vec<_> = keys.iter().map(|&id| (file.decls[id].name.as_str(), file.decls[id].picked)).collect();
    assert_eq!(keys, [("a", true), ("b", true)]);
    let outer = &file.decls[file.top[3]];
    let inner = &file.decls[outer.children[0]];
    assert_eq!((inner.name.as_str(), inner.children.len()), ("Inner", 1));
    assert!(parse("x.d.ts", "interface {").is_err());
}

#[test]
fn parses_type_parameters_and_mapped_types() {
    let text = "\
type M<T, U = string> = { readonly [K in keyof T]: T[K] };
type N<T> = { [K in keyof T as K]: T[K] };
";
    let file = parse("x.d.ts", text).expect("parses");
    let m = &file.decls[file.top[0]];
    assert_eq!(m.type_params, ["T", "U"]);
    assert_eq!(m.ty, Ty::Ref { name: "T".into(), args: Vec::new() }, "a mapped type over `keyof T` has the members of `T`");
    assert_eq!(file.decls[file.top[1]].ty, Ty::Other, "an `as` clause can drop or rename keys");
}

#[test]
fn parses_bodies_and_where_their_members_start() {
    let text = "interface A { /** X. */ x: number; [key: string]: unknown; y(): { z: 1 } }\n\
                declare namespace N { const a: number, b: string; }\n";
    let file = parse("x.d.ts", text).expect("parses");
    assert_eq!(file.bodies.len(), 3);
    for body in &file.bodies {
        assert_eq!((&text[body.open..=body.open], &text[body.close..=body.close]), ("{", "}"));
    }
    let a = &file.decls[file.top[0]];
    let body = &file.bodies[file.decls[a.children[0]].holder.expect("held")];
    // The index signature takes a line too.
    assert_eq!(body.members.len(), 3);
    assert_eq!(body.members[0].doc.clone().map(|doc| &text[doc]), Some("/** X. */"));
    let n = &file.decls[file.top[1]];
    let held: Vec<bool> = n.children.iter().map(|&id| file.decls[id].holder.is_some()).collect();
    assert_eq!(held, [true, false], "a second declarator starts no member");
}

#[test]
fn reports_luau_items_without_declarations() {
    let outcome = run(DTS, DocsMode::Sync);
    assert_eq!(
        messages(&outcome, Rule::DtsMissing),
        [
            "src/init.luau:12 `Server.Kick` has no TypeScript declaration",
            "src/init.luau:22 field `Options.Retries` has no TypeScript declaration",
        ]
    );
    let config = config("skip = [\"Server.Kick\", \"Options.Retries\"]");
    assert!(messages(&run_with(DTS, &config, DocsMode::Sync, &[]), Rule::DtsMissing).is_empty());
}

#[test]
fn reports_declared_members_that_luau_lacks_but_not_phantoms() {
    let outcome = run(DTS, DocsMode::Sync);
    assert_eq!(
        messages(&outcome, Rule::DtsUnknown),
        [
            "types/index.d.ts:19 `Net.ServerApi.Ghost` is declared, but `Server` has no `Ghost` in Luau",
            "types/index.d.ts:9 `Net.Options.Extra` is declared, but `Options` has no `Extra` in Luau",
        ]
    );
    let config = config("skip = [\"ServerApi.Ghost\", \"Extra\"]");
    assert!(messages(&run_with(DTS, &config, DocsMode::Sync, &[]), Rule::DtsUnknown).is_empty());
}

#[test]
fn takes_members_from_type_arguments_only_where_an_alias_uses_them_as_members() {
    // `Merge` and `Flat` give the members of `T`; `Events` and the re-export `Node` use theirs in member types only.
    let text = DTS.replace(
        "\tconst Server: ServerApi;",
        "\
\ttype Events<V> = { readonly Changed: (this: void, value: V) => void };
\ttype Merge<T> = T & Events<T>;
\ttype Flat<T> = { [K in keyof T]: T[K] } & {};
\tinterface Kicks { readonly Kick: (this: void) => void }
\tinterface Payload { readonly Size: number }
\tinterface Node<T> { readonly Get: (this: void) => T }
\tconst Server: Merge<ServerApi> & Flat<Kicks> & Events<Payload> & Node<Payload>;",
    ) + "type Node<T> = Net.Node<T>;\n";
    let outcome = run(&text, DocsMode::Sync);
    let missing = messages(&outcome, Rule::DtsMissing);
    assert!(missing.iter().all(|message| !message.contains("`Server.Kick`")), "{missing:?}");
    let unknown = messages(&outcome, Rule::DtsUnknown);
    for name in ["`Net.ServerApi.Ghost`", "`Net.Events.Changed`", "`Net.Node.Get`"] {
        assert!(unknown.iter().any(|message| message.contains(name)), "{name} in {unknown:?}");
    }
    assert!(unknown.iter().all(|message| !message.contains("Size")), "{unknown:?}");
}

#[test]
fn reports_parameters_named_differently() {
    let outcome = run(DTS, DocsMode::Sync);
    assert_eq!(
        messages(&outcome, Rule::DtsParamName),
        [
            "types/index.d.ts:3 parameter 2 of `Net.Define` is `opts` here but `options` in Luau",
            "types/index.d.ts:18 parameter 2 of `Net.ServerApi.Fire` is `value` here but `data` in Luau",
        ]
    );
    // An overload with the Luau name is enough.
    let text = DTS.replace(
        "\tconst Version: string;",
        "\tfunction Define(name: string, options?: unknown): void;\n\tconst Version: string;",
    );
    assert_eq!(messages(&run(&text, DocsMode::Sync), Rule::DtsParamName).len(), 1);
    let loose = ["Server.Fire".to_owned()];
    assert_eq!(messages(&run_with(DTS, &config(""), DocsMode::Sync, &loose), Rule::DtsParamName).len(), 1);
    // TypeScript can't name a parameter `default`, so any name there is fine.
    let text = DTS.replace("opts?: unknown)", "opts?: unknown, value?: unknown)");
    assert_eq!(messages(&run(&text, DocsMode::Sync), Rule::DtsParamName).len(), 2);
}

#[test]
fn maps_names_from_the_config() {
    let text = DTS.replace("const Server: ServerApi;", "const Remote: ServerApi;");
    let outcome = run(&text, DocsMode::Sync);
    assert!(messages(&outcome, Rule::DtsMissing).iter().any(|message| message.contains("`Server` has no TypeScript")));
    let outcome = run_with(&text, &config("names = { Server = \"Net.ServerApi\" }"), DocsMode::Sync, &[]);
    let missing = messages(&outcome, Rule::DtsMissing);
    assert!(missing.iter().all(|message| !message.contains("`Server` has")), "{missing:?}");
    assert!(missing.iter().any(|message| message.contains("`Server.Kick`")), "{missing:?}");
}

#[test]
fn writes_comments_from_the_luau_docs() {
    let outcome = run(DTS, DocsMode::Sync);
    let docs = messages(&outcome, Rule::DtsDocs);
    assert!(docs.contains(&"types/index.d.ts:3 the doc comment of `Net.Define` differs from the Luau docs of `Net.Define`".to_owned()));
    assert!(docs.contains(&"types/index.d.ts:4 `Net.Version` has no doc comment, but the Luau docs of `Net.Version` give one".to_owned()));
    // Matching text with other line breaks and kept tags is no finding; empty Luau docs give none.
    assert!(!docs.iter().any(|message| message.contains("Fire") || message.contains("Empty")), "{docs:?}");
    let new = written(DTS, &outcome);
    assert_eq!(
        new,
        "\
/** The package. */
declare namespace Net {
\t/** Declares events. */
\tfunction Define(name: string, opts?: unknown): void;
\t/** The version. */
\tconst Version: string;
\t/**
\t * Old way.
\t * @deprecated Use `Define`.
\t */
\tfunction Old(): void;
\t/** Options. */
\tinterface Options {
\t\t/** Seconds to wait. */
\t\tTimeout?: number;
\t\tExtra?: boolean;
\t}
\tinterface ServerApi {
\t\t/**
\t\t * Sends
\t\t * data.
\t\t * @example
\t\t *     Server.Fire(player, 1)
\t\t */
\t\treadonly Fire: (this: void, player: Player, value: unknown) => void;
\t\treadonly Ghost: () => void;
\t\t/** @hidden phantom */
\t\treadonly __T: never;
\t}
\tconst Empty: number;
\t/** The server API. */
\tconst Server: ServerApi;
}
export = Net;
"
    );
    assert_eq!(crate::guard::same_tokens(DTS, &new), Ok(()));
    // Written once, there is nothing left to change.
    assert!(run(&new, DocsMode::Sync).edits.is_empty());
}

#[test]
fn fill_mode_only_adds_missing_comments() {
    let outcome = run(DTS, DocsMode::Fill);
    let docs = messages(&outcome, Rule::DtsDocs);
    assert!(!docs.iter().any(|message| message.contains("`Net.Define`")), "{docs:?}");
    assert!(docs.iter().any(|message| message.contains("`Net.Version`")), "{docs:?}");
    let package = config("docs = \"fill\"");
    assert_eq!(run_with(DTS, &package, DocsMode::Sync, &[]).edits.len(), outcome.edits.len());
}

#[test]
fn keeps_crlf_and_tags_and_rewrites_multi_line_comments() {
    let text = DTS.replace("\t/** Old text. */\n", "\t/**\n\t * Old\n\t * text.\n\t *\n\t * @see Old\n\t */\n").replace('\n', "\r\n");
    let new = written(&text, &run(&text, DocsMode::Sync));
    assert!(new.contains("\t/**\r\n\t * Declares events.\r\n\t *\r\n\t * @see Old\r\n\t */\r\n\tfunction Define"), "{new}");
    assert!(new.contains("\t/**\r\n\t * Old way.\r\n\t * @deprecated Use `Define`.\r\n\t */\r\n"), "{new}");
    assert_eq!(new.matches('\n').count(), new.matches("\r\n").count());
}

#[test]
fn skips_declarations_with_code_before_them_that_no_body_holds() {
    let text = DTS
        .replace("declare namespace Net {", "type Before = 1; declare namespace Net {")
        .replace("\tconst Version: string;\n", "")
        .replace("\tconst Empty: number;", "\tconst Empty: number, Version: string;");
    let outcome = run(&text, DocsMode::Sync);
    let skipped = [(FILE.to_owned(), 1, "Net".to_owned()), (FILE.to_owned(), 22, "Net.Version".to_owned())];
    assert_eq!(outcome.skipped, skipped);
    assert!(messages(&outcome, Rule::DtsDocs).iter().any(|message| message.contains("`Net.Version`")));
    assert_eq!(outcome.comments, run(DTS, DocsMode::Sync).comments - 2);
}

#[test]
fn lays_out_one_line_interfaces_one_member_per_line() {
    let text = "interface Info { /** Kept. */ Name: string; Size?: number; Flags: number; Meta?: unknown; }\n";
    assert_eq!(
        laid_out(text, DocsMode::Fill),
        "\
interface Info {
    /** Kept. */
    Name: string;
    /** Bytes used. */
    Size?: number;
    Flags: number;
    /** Extra data. */
    Meta?: unknown;
}
"
    );
    // Sync mode rewrites the kept comment too, in the same one edit.
    let outcome = run_info(text, DocsMode::Sync);
    assert_eq!((outcome.edits.len(), outcome.comments), (1, 3));
    assert!(laid_out(text, DocsMode::Sync).starts_with("interface Info {\n    /** The name. */\n    Name: string;\n"));
}

#[test]
fn keeps_each_separator_or_none() {
    let text = "interface Info { Name: string, Size?: number }\n";
    assert_eq!(
        laid_out(text, DocsMode::Sync),
        "\
interface Info {
    /** The name. */
    Name: string,
    /** Bytes used. */
    Size?: number
}
"
    );
}

#[test]
fn lays_out_type_literals_in_intersections_and_type_arguments() {
    let text = "type Info = { Name: string } & Partial<{ Size?: number; Meta?: unknown }>;\n";
    assert_eq!(
        laid_out(text, DocsMode::Sync),
        "\
type Info = {
    /** The name. */
    Name: string
} & Partial<{
    /** Bytes used. */
    Size?: number;
    /** Extra data. */
    Meta?: unknown
}>;
"
    );
}

#[test]
fn lays_out_classes_and_enums() {
    let class = "declare class Info { Name: string; Size?: number }\n";
    assert_eq!(
        laid_out(class, DocsMode::Sync),
        "\
declare class Info {
    /** The name. */
    Name: string;
    /** Bytes used. */
    Size?: number
}
"
    );
    let enumeration = "declare enum Info { Name, Size }\n";
    assert_eq!(
        laid_out(enumeration, DocsMode::Sync),
        "\
declare enum Info {
    /** The name. */
    Name,
    /** Bytes used. */
    Size
}
"
    );
}

#[test]
fn leaves_object_types_inside_members_on_one_line() {
    let text = "interface Info { Name: string; Meta?: { Size?: number; Flags: number }; }\n";
    assert_eq!(
        laid_out(text, DocsMode::Sync),
        "\
interface Info {
    /** The name. */
    Name: string;
    /** Extra data. */
    Meta?: { Size?: number; Flags: number };
}
"
    );
}

#[test]
fn lays_out_nested_bodies_in_one_edit() {
    let text = "\
declare namespace Net { const Version: string; const Server: { Fire(player: Player, data: unknown): void; Kick(): void }; }
export = Net;
";
    let outcome = run(text, DocsMode::Sync);
    assert!(outcome.skipped.is_empty(), "{:?}", outcome.skipped);
    assert_eq!((outcome.edits.len(), outcome.comments), (2, 5));
    let new = written(text, &outcome);
    assert_eq!(
        new,
        "\
/** The package. */
declare namespace Net {
    /** The version. */
    const Version: string;
    /** The server API. */
    const Server: {
        /** Sends data. */
        Fire(player: Player, data: unknown): void;
        /** Kicks a player. */
        Kick(): void
    };
}
export = Net;
"
    );
    assert_eq!(crate::guard::same_tokens(text, &new), Ok(()));
    assert!(run(&new, DocsMode::Sync).edits.is_empty());
}

#[test]
fn indents_with_the_files_own_unit() {
    let tabs = "declare namespace Net {\n\tinterface Info { Name: string; Size?: number; }\n}\n";
    let new = laid_out(tabs, DocsMode::Sync);
    assert_eq!(
        new,
        "\
declare namespace Net {
\tinterface Info {
\t\t/** The name. */
\t\tName: string;
\t\t/** Bytes used. */
\t\tSize?: number;
\t}
}
"
    );
    assert_eq!(laid_out(&tabs.replace('\t', "  "), DocsMode::Sync), new.replace('\t', "  "));
    assert_eq!(indent_unit("/**\n * Doc.\n */\ntype A = 1;\n"), "    ");
    assert_eq!(indent_unit("interface A {\n  /**\n   * Doc.\n   */\n  b: {\n    c: 1;\n  };\n}\n"), "  ");
    assert_eq!(indent_unit("interface A {\n\tb: 1;\n    c: 2;\n\td: 3;\n}\n"), "\t");
}

#[test]
fn keeps_crlf_when_laying_out() {
    let text = "interface Info { Name: string; Size?: number; }\r\n";
    let lf = "\
interface Info {
    /** The name. */
    Name: string;
    /** Bytes used. */
    Size?: number;
}
";
    assert_eq!(laid_out(text, DocsMode::Sync), lf.replace('\n', "\r\n"));
}

#[test]
fn lays_out_members_that_share_a_line_in_multi_line_bodies() {
    let text = "interface Info {\n    Name: string; Size?: number;\n    Meta?: unknown;\n}\n";
    assert_eq!(
        laid_out(text, DocsMode::Sync),
        "\
interface Info {
    /** The name. */
    Name: string;
    /** Bytes used. */
    Size?: number;
    /** Extra data. */
    Meta?: unknown;
}
"
    );
    // A comment for the first member on a line needs no layout.
    let text = "interface Info {\n    Name: string; Flags: number;\n}\n";
    assert_eq!(
        laid_out(text, DocsMode::Sync),
        "\
interface Info {
    /** The name. */
    Name: string; Flags: number;
}
"
    );
}

#[test]
fn rewrites_comments_that_need_lines_of_their_own() {
    let text = "interface Info { /** @see Other */ Name: string; Flags: number }\n";
    assert_eq!(
        laid_out(text, DocsMode::Sync),
        "\
interface Info {
    /**
     * The name.
     * @see Other
     */
    Name: string;
    Flags: number
}
"
    );
}

#[test]
fn leaves_bodies_alone_when_every_comment_has_a_line() {
    let text = "\
interface Info {
    Name: string;
    Size?: number;
}
type Other = { Flags: number; Meta?: unknown };
";
    let outcome = run_info(text, DocsMode::Sync);
    assert!(outcome.edits.iter().all(|(_, edit)| edit.range.is_empty()), "{:?}", outcome.edits);
    assert_eq!(
        laid_out(text, DocsMode::Sync),
        "\
interface Info {
    /** The name. */
    Name: string;
    /** Bytes used. */
    Size?: number;
}
type Other = { Flags: number; Meta?: unknown };
"
    );
}

#[test]
fn reads_the_config() {
    let config: DtsConfig = toml::from_str(
        "docs = \"fill\"\n[[packages]]\npackage = \"net\"\nfiles = [\"a.d.ts\"]\nnames = { A = \"B\", C = [\"D\", \"E\"] }\n",
    )
    .expect("a config");
    assert_eq!(config.docs, DocsMode::Fill);
    let names = &config.packages[0].names;
    assert_eq!((names["A"].paths(), names["C"].paths()), (vec!["B".to_owned()], vec!["D".to_owned(), "E".to_owned()]));
    assert!(toml::from_str::<DtsConfig>("[[packages]]\nfiles = []\nnmaes = {}\n").is_err());
}
