//! The docs model of the fixture packages under `tests/fixtures/`: placement,
//! naming, summaries, signatures, types, links, issues and determinism.

use std::path::{Path, PathBuf};

use gloss_model::{Declared, DocForm, Issue, IssueKind, Item, Kind, Model, PackageModel, Realm};

const FIXTURES: [&str; 10] =
    ["placement", "classes", "comments", "types", "tables", "callable", "signal", "broken", "modules", "loose"];

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name)
}

fn model(name: &str) -> PackageModel {
    let project = gloss_resolve::load(fixture(name));
    assert_eq!(project.packages.len(), 1, "{name}: {:#?}", project.notes);
    let package = &project.packages[0];
    let surface = gloss_resolve::surface(package);
    gloss_model::build(&project.root, package, &surface)
}

fn item<'a>(model: &'a PackageModel, id: &str) -> &'a Item {
    model
        .items
        .get(id)
        .unwrap_or_else(|| panic!("no item {id} in {:#?}", model.items.keys().collect::<Vec<_>>()))
}

/// The 1-based line of the first line of `src/<file>` containing `needle`.
fn line_of(name: &str, file: &str, needle: &str) -> u32 {
    let text = std::fs::read_to_string(fixture(name).join("src").join(file)).expect("fixture file");
    let index = text
        .lines()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("{needle:?} is not in {name}/src/{file}"));
    u32::try_from(index + 1).expect("line number")
}

fn issues(model: &PackageModel, kind: IssueKind) -> Vec<&Issue> {
    model.issues.iter().filter(|issue| issue.kind == kind).collect()
}

fn summary(item: &Item) -> &str {
    item.summary.as_deref().unwrap_or("")
}

fn signature(item: &Item) -> &str {
    item.signature.as_ref().map_or("", |s| s.text.as_str())
}

fn links(item: &Item) -> Vec<(&str, Option<&str>)> {
    item.links.iter().map(|link| (link.text.as_str(), link.target.as_deref())).collect()
}

#[test]
fn a_doc_above_a_declaration_documents_it() {
    let m = model("placement");
    assert_eq!(m.containers, ["Lib"]);

    let add = item(&m, "Lib.add");
    assert_eq!(add.kind, Kind::Function);
    assert_eq!(add.declared, Declared::Code);
    assert_eq!(add.parent.as_deref(), Some("Lib"));
    assert_eq!(add.public_path.as_deref(), Some("Lib.add"));
    assert_eq!(summary(add), "Adds two numbers.");
    let doc = add.doc.as_ref().expect("doc");
    assert_eq!((doc.file.as_str(), doc.form, doc.attached), ("src/init.luau", DocForm::Block, true));
    assert_eq!(doc.line, line_of("placement", "init.luau", "Adds two numbers.") - 1);

    let code = add.code.as_ref().expect("code");
    assert!(code.public);
    assert_eq!(code.declaration.as_deref(), Some("function Lib.add(a: number, b: number): number"));
    assert_eq!(code.line, line_of("placement", "init.luau", "function Lib.add("));

    let sig = add.signature.as_ref().expect("signature");
    assert_eq!(sig.text, "Lib.add(a: number, b: number): number");
    let params: Vec<_> = sig.params.iter().map(|p| (p.name.as_str(), p.ty.as_deref(), p.desc.as_deref())).collect();
    // `b` has no doc type: the code's fills it.
    assert_eq!(params, [("a", Some("number"), Some("The first.")), ("b", Some("number"), Some("The second."))]);
    assert_eq!(sig.returns.len(), 1);
    assert_eq!(sig.returns[0].desc.as_deref(), Some("The sum."));
}

#[test]
fn tags_declare_members_and_misfits_become_issues() {
    let m = model("placement");

    // `@within Lib` + `@function declared` with no code: declared in docs.
    let declared = item(&m, "Lib.declared");
    assert_eq!(declared.declared, Declared::Docs);
    assert_eq!(declared.kind, Kind::Function);
    assert!(declared.code.is_none());
    assert!(!declared.doc.as_ref().expect("doc").attached);
    assert_eq!(signature(declared), "Lib.declared(n: number): string");

    let orphans = issues(&m, IssueKind::Orphan);
    assert_eq!(orphans.len(), 1, "{orphans:#?}");
    assert_eq!(orphans[0].line, line_of("placement", "init.luau", "@within Nowhere") - 1);
    assert!(orphans[0].message.contains("`lost`"), "{}", orphans[0].message);

    let unplaced = issues(&m, IssueKind::Unplaced);
    assert_eq!(unplaced.len(), 1, "{unplaced:#?}");
    assert_eq!(unplaced[0].line, line_of("placement", "init.luau", "@function floating") - 1);

    // The second comment for `Lib.add` is reported where it is; the first stays.
    let duplicates = issues(&m, IssueKind::Duplicate);
    assert_eq!(duplicates.len(), 1, "{duplicates:#?}");
    assert_eq!(duplicates[0].id.as_deref(), Some("Lib.add"));
    assert_eq!(duplicates[0].line, line_of("placement", "init.luau", "@function add") - 2);
    assert_eq!(summary(item(&m, "Lib.add")), "Adds two numbers.");

    // Moonwave-only problems stay only where no code makes up for them (`Lib.vague`).
    let problems = issues(&m, IssueKind::DocProblem);
    assert_eq!(problems.len(), 1, "{problems:#?}");
    assert_eq!(problems[0].id.as_deref(), Some("Lib.vague"));
    // Nothing about the untagged comment above the local function.
    let secret = line_of("placement", "init.luau", "Not public");
    assert!(m.issues.iter().all(|issue| issue.line != secret));
}

#[test]
fn ignore_drops_and_private_keeps() {
    let m = model("placement");
    assert!(!m.items.contains_key("Lib.hidden"));
    assert!(!item(&m, "Lib").members.iter().any(|id| id == "Lib.hidden"));
    assert!(item(&m, "Lib.helper").attrs.private, "@private");
    assert!(item(&m, "Lib._raw").attrs.private, "a leading underscore");
    assert!(!item(&m, "Lib.add").attrs.private);
    assert_eq!(
        item(&m, "Lib").members,
        ["Lib.add", "Lib.mul", "Lib.helper", "Lib._raw", "Lib.declared", "Lib.vague"]
    );
}

#[test]
fn links_skip_code_and_resolve_after_the_build() {
    let m = model("placement");
    let root = item(&m, "Lib");
    assert_eq!(
        links(root),
        [
            ("Lib.add", Some("Lib.add")),
            ("Missing.thing", None),
            ("Lib.add", Some("Lib.add")),
            ("Lib.helper", Some("Lib.helper")),
        ]
    );
    let lines: Vec<Option<u32>> = root.links.iter().map(|link| link.line).collect();
    let first = line_of("placement", "init.luau", "Start with [Lib.add]");
    let task = line_of("placement", "init.luau", "behind a task box");
    let prose = line_of("placement", "init.luau", "[Lib.helper]:");
    assert_eq!(lines, [Some(first), Some(first), Some(task), Some(prose)]);
}

#[test]
fn classes_bind_to_code_by_name_to_types_or_to_nothing() {
    let m = model("classes");
    assert_eq!(m.containers, ["Bank", "Account", "Ledger", "Token", "Vault"]);

    // Above the table a nested container is defined with.
    let account = item(&m, "Account");
    assert_eq!(account.kind, Kind::Class);
    assert_eq!(account.public_path.as_deref(), Some("Bank.Account"));
    assert_eq!(summary(account), "A bank account.");
    let doc = account.doc.as_ref().expect("doc");
    assert_eq!((doc.file.as_str(), doc.attached), ("src/Account.luau", true));
    assert_eq!(account.members, ["Account.new", "Account:Deposit"]);

    // The property holding it, documented by the comment above the assignment.
    let holder = item(&m, "Bank.Account");
    assert_eq!(holder.kind, Kind::Property);
    assert_eq!(holder.ty.as_deref(), Some("Account"));
    assert_eq!(summary(holder), "The account class.");
    assert_eq!(m.aliases.get("Bank.Account").map(String::as_str), Some("Account"));
    assert_eq!(m.alias_of("Bank.Account").map(|i| i.id.as_str()), Some("Account"));

    // By name: the comment stands alone.
    let ledger = item(&m, "Ledger");
    assert_eq!(summary(ledger), "Records entries.");
    assert!(!ledger.doc.as_ref().expect("doc").attached);
    assert_eq!(ledger.members, ["Ledger.balance"]);

    // From a type with function fields: the fields are the members.
    let token = item(&m, "Token");
    assert_eq!((token.kind, token.declared), (Kind::Class, Declared::Code));
    assert_eq!(token.members, ["Token.value", "Token:Spend"]);
    assert!(token.doc.as_ref().expect("doc").attached);
    assert_eq!(m.class_types.get("Token").map(String::as_str), Some("type Bank.Token"));
    assert_eq!(signature(item(&m, "Token:Spend")), "Token:Spend(amount: number): boolean");
    assert_eq!(summary(item(&m, "Token.value")), "How much it is worth.");
    // The type reads like its class.
    assert_eq!(summary(item(&m, "type Bank.Token")), "A token, typed in code.");

    // Nothing in code.
    let vault = item(&m, "Vault");
    assert_eq!((vault.kind, vault.declared), (Kind::Class, Declared::Docs));
    assert!(vault.code.is_none());
    assert_eq!(vault.members, ["Vault:Unlock", "Vault.Size"]);
    let unlock = item(&m, "Vault:Unlock");
    assert_eq!((unlock.kind, unlock.declared), (Kind::Method, Declared::Docs));
    assert_eq!(signature(unlock), "Vault:Unlock(code: string): boolean");
    assert_eq!(item(&m, "Vault.Size").ty.as_deref(), Some("number"));

    assert!(m.issues.is_empty(), "{:#?}", m.issues);
}

#[test]
fn methods_and_inherited_attributes() {
    let m = model("classes");
    let deposit = item(&m, "Account:Deposit");
    assert_eq!(deposit.kind, Kind::Method);
    assert!(deposit.attrs.yields);
    assert_eq!(signature(deposit), "Account:Deposit(amount: number)");
    assert_eq!(signature(item(&m, "Account.new")), "Account.new(owner: string)");

    assert_eq!(item(&m, "Bank").attrs.realm, [Realm::Server]);
    assert_eq!(item(&m, "Bank.open").attrs.realm, [Realm::Server], "from the container");
    assert_eq!(item(&m, "Vault:Unlock").attrs.realm, [Realm::Client]);
    assert!(item(&m, "Account.new").attrs.realm.is_empty(), "containers do not nest");
}

#[test]
fn data_tables_nested_containers_and_collisions() {
    let m = model("tables");
    assert_eq!(m.containers, ["Lib", "Tools", "A", "Util", "B", "Util#2"]);

    // A data table is a property; its entries are fields, and members only when documented.
    let colors = item(&m, "Lib.Colors");
    assert_eq!(colors.kind, Kind::Property);
    let fields: Vec<_> = colors.fields.iter().map(|f| (f.name.as_str(), f.desc.as_deref())).collect();
    assert_eq!(fields, [("Red", Some("Bright red.")), ("Blue", None), ("Green", None)]);
    assert_eq!(summary(item(&m, "Lib.Colors.Red")), "Bright red.");
    let blue = item(&m, "Lib.Colors.Blue");
    assert_eq!((summary(blue), blue.ty.as_deref()), ("Deep blue.", Some("number")));
    assert!(!m.items.contains_key("Lib.Colors.Green"));
    assert_eq!(
        item(&m, "Lib").members,
        ["Lib.Colors", "Lib.Colors.Red", "Lib.Colors.Blue", "Lib.Tools", "Lib.make", "Lib.A", "Lib.B"]
    );

    // Two containers named `Util`: the first in page order keeps the name.
    assert_eq!(m.aliases.get("A.Util").map(String::as_str), Some("Util"));
    assert_eq!(m.aliases.get("B.Util").map(String::as_str), Some("Util#2"));
    assert_eq!(item(&m, "Util#2.two").public_path.as_deref(), Some("Lib.B.Util.two"));
    assert_eq!(item(&m, "Util.one").public_path.as_deref(), Some("Lib.A.Util.one"));

    // Links through public paths, aliases and either separator.
    assert_eq!(
        links(item(&m, "Lib.make")),
        [
            ("Lib.Tools.build", Some("Tools.build")),
            ("Tools.build()", Some("Tools.build")),
            ("Tools:build", Some("Tools.build")),
            ("Lib.Colors.Red", Some("Lib.Colors.Red")),
        ]
    );
    assert_eq!(m.resolve_link("Lib.Tools.build").map(String::as_str), Some("Tools.build"));
}

#[test]
fn a_callable_package() {
    let m = model("callable");
    assert_eq!(m.containers, ["greet"]);
    let root = item(&m, "greet");
    assert_eq!(root.members, ["greet.__call"]);
    let call = item(&m, "greet.__call");
    assert_eq!(call.kind, Kind::Callable);
    assert_eq!(signature(call), "greet(name: string): string");
    let sig = call.signature.as_ref().expect("signature");
    assert_eq!(sig.params[0].desc.as_deref(), Some("Who to greet."));
    assert_eq!(sig.returns[0].desc.as_deref(), Some("The greeting."));
    // One comment documents both.
    assert_eq!(summary(root), "Greets someone.");
    assert_eq!(summary(call), "Greets someone.");
}

#[test]
fn comments_above_a_returned_function_belong_to_the_package() {
    let base = std::env::temp_dir().join(format!("gloss-model-returned-{}", std::process::id()));
    let package_with = |name: &str, comment: &str| {
        let dir = base.join(name);
        std::fs::create_dir_all(dir.join("src")).expect("temp dir");
        std::fs::write(dir.join("default.project.json"), r#"{ "name": "adapter", "tree": { "$path": "src" } }"#)
            .expect("manifest");
        let code = "return function(scope: Scope?): number\n\treturn 1\nend\n";
        let source = format!("export type Scope = {{ any }}\n\n{comment}\n{code}");
        std::fs::write(dir.join("src").join("init.luau"), source).expect("source");
        let project = gloss_resolve::load(&dir);
        let surface = gloss_resolve::surface(&project.packages[0]);
        gloss_model::build(&project.root, &project.packages[0], &surface)
    };

    let m = package_with("doc", "--[=[\n\tCreates an adapter.\n\t@param scope Scope? -- Cleanup scope.\n]=]");
    assert_eq!(summary(item(&m, "adapter")), "Creates an adapter.");
    let call = item(&m, "adapter.__call");
    assert_eq!(summary(call), "Creates an adapter.");
    assert_eq!(call.signature.as_ref().expect("signature").params[0].desc.as_deref(), Some("Cleanup scope."));

    // A `--[[ ]]` comment there is a note, which `gloss fix --suggested` can make a doc.
    let m = package_with("note", "--[[\nCreates an adapter.\n]]");
    let call = item(&m, "adapter.__call");
    assert!(call.doc.is_none());
    assert_eq!(call.note.as_ref().expect("note").form, DocForm::Block);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_one_line_comment_below_a_block_is_a_note() {
    let m = model("comments");

    // The block is the doc; the `--` hover line below it is a note.
    let go = item(&m, "Lib.go");
    assert_eq!(summary(go), "Moves the thing somewhere else.");
    assert_eq!(go.description.as_deref(), Some("Moves the thing somewhere else.\n\nLonger notes."));
    assert_eq!(go.doc.as_ref().expect("doc").form, DocForm::Block);
    assert!(go.summary_comment.is_none());
    let note = go.note.as_ref().expect("note");
    assert_eq!(note.form, DocForm::DoubleDash);
    assert_eq!(note.line, line_of("comments", "init.luau", "-- Goes somewhere."));
    assert_eq!(note.block.summary(), "Goes somewhere.");
    assert!(note.attached && go.doc.as_ref().expect("doc").attached);

    let build = item(&m, "Lib.build");
    assert_eq!(summary(build), "Builds it.");
    assert_eq!(build.description.as_deref(), Some("Builds it."));
    assert_eq!(build.note.as_ref().expect("note").form, DocForm::Block);

    // Below a `---` group a `--` line may continue it (LDoc), so it is left alone.
    let mixed = item(&m, "Lib.mixed");
    assert_eq!(summary(mixed), "A doc comment.");
    assert!(mixed.summary_comment.is_none() && mixed.note.is_none());
}

#[test]
fn plain_comments_are_notes_when_they_read_as_prose() {
    let m = model("comments");
    let note = |id: &str| item(&m, id).note.as_ref().map(|note| (note.form, note.block.summary()));

    // Never docs: the item stays undocumented.
    for id in ["Lib.stop", "Lib.read", "Lib.block"] {
        assert!(item(&m, id).doc.is_none() && item(&m, id).summary.is_none(), "{id}");
    }
    assert_eq!(note("Lib.stop"), Some((DocForm::DoubleDash, "Stops everything.".into())));
    // The directive between the comment and the code is looked past.
    assert_eq!(note("Lib.read"), Some((DocForm::DoubleDash, "Reads the value.".into())));
    assert_eq!(note("Lib.block"), Some((DocForm::Block, "Block one-liner.".into())));
    assert_eq!(item(&m, "Lib.triple").doc.as_ref().map(|doc| doc.form), Some(DocForm::TripleDash));
    assert_eq!(summary(item(&m, "Lib.triple")), "Triple-dash doc.");

    // Headers, directives, code, to-dos, detached comments, banners and labels are not notes.
    for id in ["Lib", "Lib.quiet", "Lib.coded", "Lib.todo", "Lib.detached", "Lib.banner", "Lib.labeled"] {
        assert!(item(&m, id).doc.is_none(), "{id}: {:#?}", item(&m, id).doc);
        assert!(item(&m, id).note.is_none(), "{id}: {:#?}", item(&m, id).note);
        assert!(item(&m, id).summary.is_none(), "{id}");
    }
}

#[test]
fn types_take_fields_from_code_and_docs_from_their_origin() {
    let m = model("types");
    let root = item(&m, "Lib");
    let types: Vec<&str> =
        root.members.iter().filter(|id| id.starts_with("type ")).map(String::as_str).collect();
    assert_eq!(
        types,
        [
            "type Lib.Circle",
            "type Lib.Options",
            "type Lib.Bare",
            "type Lib.Point",
            "type Lib.Size",
            "type Lib.Area",
            "type Lib.Count",
            "type Lib.Ring",
            "type Lib.Internal",
            "type Lib.Square",
            "type Lib.Mode",
            "type Lib.Ghost",
        ]
    );
    assert!(root.members.first().is_some_and(|id| !id.starts_with("type ")), "values first");

    // A re-export takes its docs and fields from the type it names.
    let circle = item(&m, "type Lib.Circle");
    assert_eq!(circle.public_path.as_deref(), Some("Lib.Circle"));
    assert_eq!(summary(circle), "A circle.");
    assert_eq!(circle.doc.as_ref().expect("doc").file, "src/Shapes.luau");
    assert_eq!(circle.fields.len(), 1);
    assert_eq!((circle.fields[0].name.as_str(), circle.fields[0].desc.as_deref()), ("radius", Some("The radius.")));

    // Code fields with `.field` descriptions merged in.
    let options = item(&m, "type Lib.Options");
    let fields: Vec<_> = options
        .fields
        .iter()
        .map(|f| (f.name.as_str(), f.ty.as_deref(), f.desc.as_deref(), f.access.as_deref()))
        .collect();
    assert_eq!(
        fields,
        [
            ("count", Some("number"), Some("How many times."), None),
            ("label", Some("string?"), Some("Shown to users."), None),
            ("id", Some("string"), None, Some("read")),
        ]
    );
    assert_eq!(links(options), [("Lib.run", Some("Lib.run"))]);

    assert!(item(&m, "type Lib.Bare").doc.is_none());
    let internal = item(&m, "type Lib.Internal");
    assert_eq!((internal.kind, internal.public_path.as_deref()), (Kind::Type, None));

    let mode = item(&m, "type Lib.Mode");
    assert_eq!(mode.declared, Declared::Docs);
    assert_eq!(mode.ty.as_deref(), Some("\"fast\" | \"slow\""));
}

#[test]
fn a_hover_summary_merges_with_a_full_comment() {
    // A `---` line at the function, the full block elsewhere.
    let m = model("placement");
    let mul = item(&m, "Lib.mul");
    assert_eq!(summary(mul), "Multiplies two numbers.");
    assert_eq!(mul.description.as_deref(), Some("Multiplies `a` by `b`; the long form lives here."));
    let doc = mul.doc.as_ref().expect("doc");
    assert_eq!((doc.form, doc.attached), (DocForm::Block, false));
    let one_liner = mul.summary_comment.as_ref().expect("summary comment");
    assert_eq!((one_liner.form, one_liner.attached), (DocForm::TripleDash, true));
    assert_eq!(one_liner.line, line_of("placement", "init.luau", "--- Multiplies two numbers."));
    let params = &mul.signature.as_ref().expect("signature").params;
    let descs: Vec<_> = params.iter().map(|p| p.desc.as_deref()).collect();
    assert_eq!(descs, [Some("The first factor."), Some("The second factor.")]);

    // A `---` line at the type, an `@interface` elsewhere: the rest comes from the block.
    let m = model("types");
    let point = item(&m, "type Lib.Point");
    assert_eq!(summary(point), "A point on the grid.");
    assert_eq!(point.description.as_deref(), Some("Where something sits on the grid, in studs."));
    assert_eq!(point.attrs.tags, ["Geometry"]);
    let fields: Vec<_> = point.fields.iter().map(|f| (f.name.as_str(), f.desc.as_deref())).collect();
    assert_eq!(fields, [("x", Some("Across.")), ("y", Some("Down."))]);
    assert_eq!(point.summary_comment.as_ref().expect("summary comment").form, DocForm::TripleDash);

    // Both with tags, or both more than a summary: a duplicate; the declaration's comment stays.
    let duplicates: Vec<_> = issues(&m, IssueKind::Duplicate).iter().filter_map(|i| i.id.clone()).collect();
    assert_eq!(duplicates, ["type Lib.Size", "type Lib.Area"]);
    assert_eq!(item(&m, "type Lib.Size").doc.as_ref().expect("doc").form, DocForm::TripleDash);
    assert!(item(&m, "type Lib.Area").summary_comment.is_none());
}

#[test]
fn moonwave_only_problems_count_when_no_code_makes_up_for_them() {
    let m = model("types");
    let problems: Vec<_> =
        issues(&m, IssueKind::DocProblem).iter().map(|i| (i.id.as_deref(), i.message.as_str())).collect();
    // `@type Count` has no type either, but the code gives one.
    assert_eq!(problems, [(Some("type Lib.Ghost"), "Moonwave requires a type after the type name")]);
    assert_eq!(item(&m, "type Lib.Count").ty.as_deref(), Some("number"));
    assert!(item(&m, "type Lib.Ghost").ty.is_none());
}

#[test]
fn signatures_split_tuples_and_keep_packs() {
    let m = model("types");
    let returns = |id: &str| -> Vec<(Option<String>, Option<String>)> {
        let sig = item(&m, id).signature.clone().expect("signature");
        sig.returns.into_iter().map(|r| (r.ty, r.desc)).collect()
    };
    let some = |s: &str| Some(s.to_string());

    let split = item(&m, "Lib.split");
    assert_eq!(signature(split), "Lib.split(text: string): (number, string)");
    assert_eq!(returns("Lib.split"), [(some("number"), some("The count.")), (some("string"), some("The rest."))]);
    // `@param value` matches `text` by position.
    let param = &split.signature.as_ref().expect("signature").params[0];
    assert_eq!((param.name.as_str(), param.desc.as_deref()), ("text", Some("Ignored by name, matched by position.")));

    assert_eq!(signature(item(&m, "Lib.pack")), "Lib.pack(...: number): ...number");
    assert_eq!(returns("Lib.pack"), [(some("...number"), None)]);

    let generic = item(&m, "Lib.generic");
    assert_eq!(generic.signature.as_ref().expect("signature").generics, ["T"]);
    assert_eq!(returns("Lib.generic"), [(some("T"), None), (some("() -> (number, string)"), None)]);

    // Docs only: the doc's returns.
    assert_eq!(signature(item(&m, "Lib.pair")), "Lib.pair(): (number, string)");
    assert_eq!(signature(item(&m, "Lib.run")), "Lib.run(options: Options): Circle");
}

#[test]
fn the_docs_give_the_types_the_code_leaves_any() {
    let m = model("loose");
    // Parameters and returns, one value at a time.
    assert_eq!(signature(item(&m, "Lib.connect")), "Lib.connect(handler: (value: number) -> ()): Connection");
    assert_eq!(signature(item(&m, "Lib.top")), "Lib.top(name: string): { Entry }");
    assert_eq!(signature(item(&m, "Lib.find")), "Lib.find(): (boolean, Entry?)");
    // `...any` gives way to the documented values.
    let pair = item(&m, "Lib.pair");
    assert_eq!(signature(pair), "Lib.pair(): (number, string)");
    let returns: Vec<_> = pair
        .signature
        .as_ref()
        .expect("signature")
        .returns
        .iter()
        .map(|r| (r.ty.as_deref(), r.desc.as_deref()))
        .collect();
    assert_eq!(returns, [(Some("number"), Some("How many.")), (Some("string"), Some("The rest."))]);
    // A doc that says `any` too has nothing to add, and types without `any` are the code's.
    assert_eq!(signature(item(&m, "Lib.echo")), "Lib.echo(value: any): any");
    assert_eq!(signature(item(&m, "Lib.size")), "Lib.size(count: number): number");
    // The code as written is kept alongside.
    assert_eq!(item(&m, "Lib.connect").code.as_ref().expect("code").returns.as_deref(), Some("any"));
    // String literals fill in `string`, directly or through an alias.
    assert_eq!(signature(item(&m, "Lib.state")), "Lib.state(name: string): State");
    assert_eq!(signature(item(&m, "Lib.status")), "Lib.status(): \"Healthy\" | \"Outage\"");
    assert_eq!(signature(item(&m, "Lib.label")), "Lib.label(): string");

    // Properties, types and fields.
    assert_eq!(item(&m, "Lib.store").ty.as_deref(), Some("Store"));
    assert_eq!(item(&m, "Lib.total").ty.as_deref(), Some("number"));
    assert_eq!(item(&m, "type Lib.Accessor").ty.as_deref(), Some("{ Get: () -> number }"));
    let config = item(&m, "type Lib.Config");
    let fields: Vec<_> = config.fields.iter().map(|f| (f.name.as_str(), f.ty.as_deref())).collect();
    assert_eq!(fields, [("store", Some("Store")), ("label", Some("string")), ("extra", Some("any"))]);
}

#[test]
fn types_through_a_module_read_as_the_docs_name_them() {
    let m = model("types");
    // `Shapes.Circle` is exported as `Circle`; `Shapes.Square` is only referenced.
    let circle = item(&m, "Lib.circle");
    assert_eq!(signature(circle), "Lib.circle(radius: number, near: Square?): Circle");
    let sig = circle.signature.as_ref().expect("signature");
    assert_eq!(sig.params[1].ty.as_deref(), Some("Square?"));
    assert_eq!(sig.returns[0].ty.as_deref(), Some("Circle"));
    let code = circle.code.as_ref().expect("code");
    assert_eq!(code.returns.as_deref(), Some("Shapes.Circle"), "the code as written");
    assert_eq!(item(&m, "type Lib.Square").public_path, None);

    let ring = item(&m, "type Lib.Ring");
    assert_eq!(ring.ty.as_deref(), Some("{ inner: Circle, outer: Circle }"));
    let fields: Vec<_> = ring.fields.iter().map(|f| (f.name.as_str(), f.ty.as_deref())).collect();
    assert_eq!(fields, [("inner", Some("Circle")), ("outer", Some("Circle"))]);

    assert_eq!(item(&m, "Lib.unit").ty.as_deref(), Some("Circle"));

    // `Lib.OnEntry = Log.OnEntry`: the cast's names resolve through `Log.luau`'s locals.
    let m = model("modules");
    assert_eq!(item(&m, "Lib.OnEntry").ty.as_deref(), Some("Signal<Entry>"));
    assert_eq!(signature(item(&m, "Lib.map")), "Lib.map(): MapOf<string, number>");
}

#[test]
fn an_alias_that_applies_a_type_function_is_its_own_type() {
    let m = model("modules");
    let map = item(&m, "type Lib.MapOf");
    assert_eq!(summary(map), "A map, shaped by a type function.");
    let code = map.code.as_ref().expect("code");
    assert_eq!(code.file, "src/Types.luau");
    assert_eq!(code.declaration.as_deref(), Some("export type MapOf<K, V> = Shaped<K, V>"));
    assert_eq!(code.generics, ["K", "V"]);
    assert_eq!(map.ty.as_deref(), Some("Shaped<K, V>"));
}

#[test]
fn a_doc_above_an_implementation_takes_its_code() {
    let m = model("signal");
    assert_eq!(m.containers, ["Lib", "Connection", "Signal"]);
    assert_eq!(m.class_types.get("Signal").map(String::as_str), Some("type Lib.Signal"));
    assert_eq!(m.class_types.get("Connection").map(String::as_str), Some("type Lib.Connection"));

    // Code params `self, fn` and return `any`; doc `@param handler`, `@return Connection`.
    let connect = item(&m, "Signal:Connect");
    assert_eq!((connect.kind, connect.declared), (Kind::Method, Declared::Code));
    let code = connect.code.as_ref().expect("code");
    assert!(!code.public);
    assert_eq!(code.file, "src/Signal.luau");
    let names: Vec<&str> = code.params.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["self", "fn"]);
    assert_eq!(code.returns.as_deref(), Some("any"));
    let sig = connect.signature.as_ref().expect("signature");
    // The doc's `Connection` stands in for the code's `any`.
    assert_eq!(sig.text, "Signal:Connect(fn: (...any) -> ()): Connection");
    assert_eq!(sig.params[0].desc.as_deref(), Some("Called on fire."));
    assert_eq!(sig.returns[0].desc.as_deref(), Some("The connection."));
    // The `--` hover line is a note; the summary comes from the block.
    assert_eq!(summary(connect), "Connects a handler.");
    assert_eq!(connect.description.as_deref(), Some("Connects a handler."));
    assert_eq!(connect.note.as_ref().expect("note").block.summary(), "Connects a function.");
    assert!(connect.doc.as_ref().expect("doc").attached);

    // Not in the type: declared by the comment, with the code below it.
    let disconnect = item(&m, "Signal:DisconnectAll");
    assert_eq!(disconnect.declared, Declared::Code);
    assert!(!disconnect.code.as_ref().expect("code").public);

    // Above an assignment of that name: no code, but the one-liner below the block is its note.
    let destroy = item(&m, "Signal:Destroy");
    assert_eq!(destroy.declared, Declared::Docs);
    assert_eq!(summary(destroy), "The same function as DisconnectAll.");
    assert!(destroy.note.is_some() && destroy.doc.as_ref().expect("doc").attached);

    // Only in the type.
    assert_eq!(signature(item(&m, "Signal:Fire")), "Signal:Fire(...: any)");
    assert!(item(&m, "Signal:Fire").code.as_ref().expect("code").public);

    // Declared with `self: Impl`: the signature names the class instead; the code keeps `Impl`.
    let merge = item(&m, "Signal:Merge");
    assert_eq!(signature(merge), "Signal:Merge(other: Signal?): { Signal }");
    assert_eq!(merge.code.as_ref().expect("code").returns.as_deref(), Some("{ Impl }"));

    // `setmetatable(Lib, { __call = ... })`: the table drops out of the signature.
    let call = item(&m, "Lib.__call");
    assert_eq!(call.kind, Kind::Callable);
    assert_eq!(signature(call), "Lib(start: number): number");
    assert_eq!(summary(call), "Starts a count.");
}

#[test]
fn broken_files_and_malformed_tags_are_reported() {
    let m = model("broken");
    assert_eq!(m.parse_errors.len(), 1, "{:#?}", m.parse_errors);
    assert_eq!(m.parse_errors[0].file, "src/init.luau");
    let problems: Vec<&str> = issues(&m, IssueKind::DocProblem).iter().map(|i| i.message.as_str()).collect();
    assert!(problems.contains(&"@class needs a class name"), "{problems:#?}");
    assert!(problems.contains(&"@type needs a type name"), "{problems:#?}");
    assert_eq!(summary(item(&m, "Lib.ok")), "Works.");
}

#[test]
fn odd_sources_never_break_the_build() {
    let deep = (0..80).map(|i| format!("n{i}")).collect::<Vec<_>>().join(".");
    let cases: Vec<(&str, String)> = vec![
        ("empty", String::new()),
        ("only-comments", "--[=[\n\t@class\n]=]\n--- [\n-- ]".into()),
        ("unterminated", "local Lib = {}\n--[=[\n\t@within Lib\n\t@function f\nreturn Lib".into()),
        ("crlf", "--[=[\r\n\tDoc. [Lib.f]\r\n]=]\r\nlocal Lib = {}\r\n-- Plain.\r\nfunction Lib.f() end\r\nreturn Lib\r\n".into()),
        ("self-alias", "local Lib = {}\nLib.Self = Lib\nLib.Self.Again = Lib.Self\nreturn Lib".into()),
        ("deep", format!("local Lib = {{}}\nLib.{deep} = 1\nfunction Lib.{deep}x() end\nreturn Lib")),
        (
            "weird-tags",
            "local Lib = {}\n--[=[\n\t@within Lib\n\t@method :\n]=]\n--[=[\n\t@within Lib\n\t@prop . .\n]=]\n\
             --[=[\n\t@class Lib\n\t@class Lib\n]=]\n--[=[\n\t@within ÜnÏcode\n\t@function ñ\n\t[ÜnÏcode.ñ]\n]=]\n\
             --[=[\n\t@within Lib\n\t@interface\n\t.x number\n]=]\nreturn Lib"
                .into(),
        ),
        ("returns-nothing", "local x = 1".into()),
        ("returns-call", "return (function() return {} end)()".into()),
    ];
    let base = std::env::temp_dir().join(format!("gloss-model-odd-{}", std::process::id()));
    for (name, source) in cases {
        let dir = base.join(name);
        std::fs::create_dir_all(dir.join("src")).expect("temp dir");
        std::fs::write(dir.join("default.project.json"), r#"{ "name": "odd", "tree": { "$path": "src" } }"#)
            .expect("manifest");
        std::fs::write(dir.join("src").join("init.luau"), source).expect("source");
        let project = gloss_resolve::load(&dir);
        assert_eq!(project.packages.len(), 1, "{name}: {:#?}", project.notes);
        for package in &project.packages {
            let surface = gloss_resolve::surface(package);
            let m = gloss_model::build(&project.root, package, &surface);
            assert!(
                m.unresolved.iter().all(|note| !note.message.starts_with("internal error")),
                "{name}: {:#?}",
                m.unresolved
            );
            assert!(serde_json::to_string(&m).is_ok(), "{name}");
        }
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn paths_are_relative_with_slashes() {
    for name in FIXTURES {
        let m = model(name);
        assert_eq!(m.entry, "src/init.luau", "{name}");
        for item in m.items.values() {
            let files = [item.code.as_ref().map(|c| &c.file), item.doc.as_ref().map(|d| &d.file)];
            for file in files.into_iter().flatten() {
                assert!(file.starts_with("src/") && !file.contains('\\'), "{name}: {} at {file}", item.id);
            }
        }
        for issue in &m.issues {
            assert!(issue.file.starts_with("src/"), "{name}: {issue:#?}");
        }
    }
}

#[test]
fn the_model_is_deterministic_and_round_trips() {
    for name in FIXTURES {
        let first = serde_json::to_string(&Model::new(vec![model(name)])).expect("json");
        let second = serde_json::to_string(&Model::new(vec![model(name)])).expect("json");
        assert_eq!(first, second, "{name}");
        let back: Model = serde_json::from_str(&first).expect("parse");
        assert_eq!(serde_json::to_string(&back).expect("json"), first, "{name}");
    }
}

#[test]
fn every_member_and_parent_exists() {
    for name in FIXTURES {
        let m = model(name);
        for id in &m.containers {
            assert!(item(&m, id).is_container(), "{name}: {id}");
        }
        for item in m.items.values() {
            for member in &item.members {
                let found = m.items.get(member).unwrap_or_else(|| panic!("{name}: {member} of {}", item.id));
                assert_eq!(found.parent.as_deref(), Some(item.id.as_str()), "{name}: {member}");
            }
            if let Some(parent) = &item.parent {
                assert!(m.items[parent].members.contains(&item.id), "{name}: {} in {parent}", item.id);
            } else {
                assert!(m.containers.contains(&item.id), "{name}: {} has no parent", item.id);
            }
        }
    }
}
