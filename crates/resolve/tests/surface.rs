//! Package detection, require resolution and surface idioms, on the fixture packages.

use std::path::{Path, PathBuf};

use gloss_resolve::{
    FieldRef, ItemKind, PublicItem, Reason, SourceKind, Surface, Via, load, surface,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name)
}

fn surface_of(name: &str) -> Surface {
    let project = load(fixture(name));
    assert_eq!(project.packages.len(), 1, "{name}: {:#?}", project.packages);
    surface(&project.packages[0])
}

fn paths(surface: &Surface) -> Vec<&str> {
    surface.items.iter().map(|item| item.path.as_str()).collect()
}

/// The value item at `path` (types live in their own namespace).
fn item<'a>(surface: &'a Surface, path: &str) -> &'a PublicItem {
    surface
        .items
        .iter()
        .find(|item| item.path == path && !item.kind.is_type())
        .unwrap_or_else(|| panic!("no item {path} in {:#?}", paths(surface)))
}

fn type_item<'a>(surface: &'a Surface, path: &str) -> &'a PublicItem {
    surface
        .items
        .iter()
        .find(|item| item.path == path && item.kind.is_type())
        .unwrap_or_else(|| panic!("no type {path} in {:#?}", paths(surface)))
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

fn decl_file(item: &PublicItem) -> String {
    file_name(&item.decl.as_ref().expect("decl").file)
}

fn comment_text(surface: &Surface, item: &PublicItem) -> String {
    let decl = item.decl.as_ref().expect("decl");
    surface.comments(decl).iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join("\n")
}

fn unresolved(surface: &Surface, path: &str) -> Reason {
    surface
        .unresolved
        .iter()
        .find(|u| u.path.as_deref() == Some(path))
        .unwrap_or_else(|| panic!("nothing unresolved at {path}: {:#?}", surface.unresolved))
        .reason
}

#[test]
fn manifests_are_found_and_merged() {
    let project = load(fixture("manifests"));
    let names: Vec<&str> = project.packages.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        ["acme/core", "Bundle/One", "Bundle/Two", "acme/plainwally", "acme/wallypkg"],
        "{:#?}",
        project.packages
    );

    let core = &project.packages[0];
    assert_eq!(core.sources[0].kind, SourceKind::Pesde);
    assert!(core.entry.ends_with("core/init.luau"));
    assert!(core.tree.ends_with("core"));

    let one = &project.packages[1];
    assert_eq!(one.sources[0].kind, SourceKind::RojoChild);
    assert!(one.entry.ends_with("bundle/One.luau"));
    assert_eq!(one.tree, one.entry, "a single-file module is its own tree");
    assert!(project.packages[2].tree.ends_with("bundle/Two"));

    assert!(project.packages[3].entry.ends_with("plainwally/init.luau"));

    // Wally and its default.project.json point at the same entry: one package.
    let wally = &project.packages[4];
    let kinds: Vec<SourceKind> = wally.sources.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [SourceKind::Wally, SourceKind::Rojo]);
    assert!(wally.entry.ends_with("wallypkg/lib/init.luau"));
    assert!(wally.tree.ends_with("wallypkg/lib"));
    assert_eq!(wally.short_name(), "wallypkg");

    assert_eq!(project.notes.len(), 1, "{:#?}", project.notes);
    assert!(project.notes[0].manifest.ends_with("place.project.json"));
    assert!(project.notes[0].message.contains("DataModel"));
}

#[test]
fn bundles_are_not_packages() {
    let project = load(fixture("bundled"));
    let names: Vec<&str> = project.packages.iter().map(|p| p.name.as_str()).collect();
    // `bundle/model.project.json` mounts the library next to a README.
    assert_eq!(names, ["acme/lib", "Addons/One", "Addons/Two"], "{:#?}", project.packages);
    let kinds: Vec<SourceKind> = project.packages[0].sources.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [SourceKind::Wally, SourceKind::Rojo, SourceKind::RojoChild]);
    assert!(project.packages[0].sources[2].manifest.ends_with("model.project.json"));
    assert_eq!(project.notes.len(), 1, "{:#?}", project.notes);
    let note = &project.notes[0];
    assert!(note.manifest.ends_with("model.project.json"));
    assert!(note.message.contains("bundle"), "{}", note.message);
    assert!(note.message.contains("acme/lib at Packages/Lib"), "{}", note.message);
    assert!(note.message.ends_with("README"), "{}", note.message);
}

#[test]
fn fallback_without_manifests() {
    let project = load(fixture("fallback"));
    assert_eq!(project.packages.len(), 1);
    let package = &project.packages[0];
    assert_eq!(package.name, "fallback");
    assert_eq!(package.sources[0].kind, SourceKind::Fallback);
    assert!(package.entry.ends_with("src/init.luau"));

    let surface = surface(package);
    assert_eq!(surface.root, "M", "the root is named after the returned local");
    assert_eq!(item(&surface, "M.only").kind, ItemKind::Function);
}

#[test]
fn missing_root_is_a_note() {
    let project = load(fixture("does-not-exist"));
    assert!(project.packages.is_empty());
    assert_eq!(project.notes.len(), 1);
}

#[test]
fn instance_requires() {
    let s = surface_of("requires");
    assert_eq!(s.root, "requires", "a returned constructor takes the package name");

    let a = item(&s, "requires.A");
    assert_eq!(a.kind, ItemKind::Namespace);
    assert_eq!(file_name(&a.definition.as_ref().unwrap().file), "A.luau");
    assert_eq!(item(&s, "requires.A.a").kind, ItemKind::Function);
    assert_eq!(decl_file(item(&s, "requires.B.b")), "B.luau");
    assert_eq!(decl_file(item(&s, "requires.C.c")), "C.luau");
    assert_eq!(decl_file(item(&s, "requires.Deep.deep")), "Deep.luau");
    assert_eq!(item(&s, "requires.ViaLocal").alias_of.as_deref(), Some("requires.A"));
    // `script.Parent.Parent.C` from a non-init module.
    assert_eq!(item(&s, "requires.B.Parent").alias_of.as_deref(), Some("requires.C"));
}

#[test]
fn string_requires() {
    let s = surface_of("requires");
    assert_eq!(decl_file(item(&s, "requires.D.d")), "D.luau");
    assert_eq!(decl_file(item(&s, "requires.B.Sibling.sibling")), "Sibling.luau");
    assert_eq!(item(&s, "requires.B.Up").alias_of.as_deref(), Some("requires.A"));
    assert_eq!(decl_file(item(&s, "requires.Lib.lib")), "init.luau");
    // In an init module, `script.Inner` and `@self/Inner` are the same child.
    assert_eq!(decl_file(item(&s, "requires.Lib.Inner.inner")), "Inner.luau");
    assert_eq!(item(&s, "requires.Lib.Self").alias_of.as_deref(), Some("requires.Lib.Inner"));
    assert_eq!(item(&s, "requires.Lib.Inner.A").alias_of.as_deref(), Some("requires.A"));
}

#[test]
fn unresolvable_requires_are_reported() {
    let s = surface_of("requires");
    assert_eq!(unresolved(&s, "requires.Promise"), Reason::External);
    assert_eq!(unresolved(&s, "requires.Signal"), Reason::External);
    assert_eq!(unresolved(&s, "requires.Ext"), Reason::External);
    assert_eq!(unresolved(&s, "requires.Missing"), Reason::RequireFailed);
    assert_eq!(unresolved(&s, "requires.Dynamic"), Reason::DynamicRequire);
    assert_eq!(unresolved(&s, "requires.Bare"), Reason::RequireFailed);
    // Instance names are case-sensitive even where the file system is not.
    assert_eq!(unresolved(&s, "requires.WrongCase"), Reason::RequireFailed);
    for path in ["requires.Promise", "requires.Missing", "requires.Dynamic"] {
        assert_eq!(item(&s, path).kind, ItemKind::Value, "{path} is listed, not guessed");
    }
    let signal = s.unresolved.iter().find(|u| u.path.as_deref() == Some("requires.Signal")).unwrap();
    assert!(signal.detail.contains("GetService"), "{}", signal.detail);
    assert_eq!(file_name(&signal.location.file), "init.luau");
    assert_eq!(signal.location.line, 12);
    assert_eq!(s.unresolved.len(), 7, "{:#?}", s.unresolved);
}

#[test]
fn namespace_root_and_doc_comments() {
    let s = surface_of("idioms");
    assert_eq!(s.root, "Lib");
    let root = item(&s, "Lib");
    assert_eq!(root.via, Via::Root);
    assert_eq!(root.kind, ItemKind::Namespace);
    assert!(comment_text(&s, root).contains("@class Lib"));
    let decl = s.decl(root.decl.as_ref().unwrap()).expect("decl");
    assert_eq!(decl.span.start_line, 22);

    let plain = item(&s, "Lib.plain");
    assert_eq!(plain.signature.as_deref(), Some("Lib.plain(x: number): number"));
    assert_eq!(comment_text(&s, plain), " Doubles a number.");
    assert!(s.unresolved.is_empty(), "{:#?}", s.unresolved);
}

#[test]
fn class_idioms() {
    let s = surface_of("idioms");
    let class = item(&s, "Lib.Class");
    assert_eq!(class.kind, ItemKind::Class);
    assert_eq!(class.binding.as_deref(), Some("Class"));
    assert_eq!(file_name(&class.definition.as_ref().unwrap().file), "Class.luau");
    assert!(s.comments(class.definition.as_ref().unwrap()).iter().any(|c| c.text.contains("@class Class")));
    assert_eq!(item(&s, "Lib.Class.new").kind, ItemKind::Function);
    let greet = item(&s, "Lib.Class:greet");
    assert_eq!(greet.kind, ItemKind::Method);
    assert_eq!(greet.signature.as_deref(), Some("Lib.Class:greet(greeting: string?): string"));
    // An explicit `self` first parameter is a method too.
    assert_eq!(item(&s, "Lib.Store").kind, ItemKind::Class);
    let get = item(&s, "Lib.Store:get");
    assert_eq!(get.kind, ItemKind::Method);
    assert_eq!(get.signature.as_deref(), Some("Lib.Store:get(key: string): any"));
    assert!(!paths(&s).iter().any(|p| p.contains("__index")));
}

#[test]
fn tables_and_wrappers() {
    let s = surface_of("idioms");
    assert_eq!(item(&s, "Lib.Frozen").kind, ItemKind::Table);
    let one = item(&s, "Lib.Frozen.One");
    assert_eq!(one.kind, ItemKind::Property);
    assert_eq!(one.decl.as_ref().unwrap().field, Some(FieldRef::Table(vec![0])));
    assert_eq!(item(&s, "Lib.Util").kind, ItemKind::Namespace);
    assert_eq!(decl_file(item(&s, "Lib.Util.helper")), "Util.luau");
    assert_eq!(item(&s, "Lib.Casted").alias_of.as_deref(), Some("Lib.Util"));
    assert_eq!(item(&s, "Lib.Nested.Deep.fn").decl.as_ref().unwrap().field, Some(FieldRef::Table(vec![0, 0])));
    assert_eq!(item(&s, "Lib.Nested.Deep.more").kind, ItemKind::Function);
    // `Lib.Implicit` only exists through deeper declarations.
    assert_eq!(item(&s, "Lib.Implicit.Sub.leaf").kind, ItemKind::Function);
    assert_eq!(item(&s, "Lib.renamed").alias_of.as_deref(), Some("Lib.plain"));
}

#[test]
fn aliases_privates_and_metatables() {
    let s = surface_of("idioms");
    // Members assigned through `local Seams = Lib :: any`.
    let via_alias = item(&s, "Lib.viaAlias");
    assert_eq!(via_alias.kind, ItemKind::Function);
    assert!(!via_alias.private);
    assert!(item(&s, "Lib._hidden").private);
    let call = item(&s, "Lib.__call");
    assert_eq!(call.kind, ItemKind::Callable);
    assert_eq!(call.via, Via::Metatable);
    assert_eq!(call.signature.as_deref(), Some("Lib(n: number): number"));
}

#[test]
fn call_results_with_functions_are_followed() {
    let s = surface_of("idioms");
    let made = item(&s, "Lib.make()");
    assert_eq!(made.via, Via::CallResult);
    assert_eq!(made.binding.as_deref(), Some("api"));
    let go = item(&s, "Lib.make().go");
    assert_eq!(go.via, Via::CallResult);
    assert_eq!(go.signature.as_deref(), Some("Lib.make().go(): string"));
}

#[test]
fn cast_types_give_origins_and_fields() {
    let s = surface_of("idioms");
    let typed = item(&s, "Lib.Typed");
    assert_eq!(typed.type_text.as_deref(), Some("Types.Shape"));
    assert_eq!(file_name(&typed.type_origin.as_ref().unwrap().file), "Types.luau");
    let known = item(&s, "Lib.Typed.known");
    assert_eq!(known.type_origin.as_ref().unwrap().field, Some(FieldRef::Type(0)));
    let extra = item(&s, "Lib.Typed.extra");
    assert_eq!(extra.via, Via::TypeField);
    assert_eq!(extra.signature.as_deref(), Some("Lib.Typed.extra(n: number): string"));
    assert_eq!(comment_text(&s, extra), " Not in the code.");
}

#[test]
fn exported_types_follow_re_exports() {
    let s = surface_of("idioms");
    let point = type_item(&s, "Lib.Point");
    assert_eq!(point.kind, ItemKind::Type);
    assert_eq!(decl_file(point), "init.luau");
    let origin = point.type_origin.as_ref().unwrap();
    assert_eq!(file_name(&origin.file), "Types.luau");
    assert!(s.comments(origin).iter().any(|c| c.text.contains("A point.")));
    assert_eq!(point.type_text.as_deref(), Some("{ x: number, y: number }"));
    assert_eq!(item(&s, "Point.x").via, Via::ExportedTypeField);
    // Two hops: init.luau -> Types.luau -> Inner.luau.
    let alias = type_item(&s, "Lib.Alias");
    assert_eq!(file_name(&alias.type_origin.as_ref().unwrap().file), "Inner.luau");
    assert_eq!(decl_file(item(&s, "Alias.z")), "Inner.luau");
    assert!(type_item(&s, "Lib.Local").type_origin.is_none());
    assert_eq!(comment_text(&s, item(&s, "Local.x")), " The x coordinate.");
    assert_eq!(item(&s, "Local.y").type_text.as_deref(), Some("string"));
    let method = item(&s, "Local:method");
    assert_eq!(method.kind, ItemKind::Method);
    assert_eq!(method.signature.as_deref(), Some("Local:method(n: number): boolean"));
    assert_eq!(item(&s, "Local.callback").kind, ItemKind::Function);
    let pick = type_item(&s, "Lib.Pick");
    assert_eq!(pick.kind, ItemKind::TypeFunction);
    assert_eq!(pick.signature.as_deref(), Some("export type function Pick(t: type): type"));
    assert!(!paths(&s).iter().any(|p| p.contains("Hidden")));
}

#[test]
fn referenced_types_are_listed() {
    let s = surface_of("idioms");
    let options = type_item(&s, "Options");
    assert_eq!((options.kind, options.via), (ItemKind::Type, Via::ReferencedType));
    assert_eq!(decl_file(options), "init.luau");
    assert_eq!(item(&s, "Options.count").via, Via::ReferencedTypeField);
    assert_eq!(comment_text(&s, item(&s, "Options.count")), " How many.");
    let result = type_item(&s, "Result");
    assert_eq!(decl_file(result), "Types.luau");
    assert_eq!(result.type_text.as_deref(), Some("{ ok: boolean, value: Inner.Alias }"));
    assert_eq!(item(&s, "Shape.extra").kind, ItemKind::Function);
    // Exported types are not repeated (`Inner.Alias` is `Lib.Alias`); generics are not types.
    let all = paths(&s);
    assert!(!all.iter().any(|&p| p == "Point" || p == "Alias" || p == "T" || p.contains("Hidden")), "{all:#?}");
    assert_eq!(item(&s, "Lib.identity").signature.as_deref(), Some("Lib.identity<T>(value: T): T"));
    let handle = item(&s, "Lib.handle");
    assert_eq!(file_name(&handle.type_origin.as_ref().unwrap().file), "Inner.luau");
    assert_eq!(type_item(&s, "Handle").via, Via::ReferencedType);
    assert_eq!(item(&s, "Handle:close").kind, ItemKind::Method);
}

#[test]
fn class_types_from_typeof_setmetatable() {
    let s = surface_of("idioms");
    let value = item(&s, "Obj:value");
    assert_eq!(value.kind, ItemKind::Method);
    assert_eq!(value.signature.as_deref(), Some("Obj:value(): number"));
    assert_eq!(decl_file(value), "Types.luau");
    assert_eq!(comment_text(&s, value), " Reads it.");
    assert_eq!(item(&s, "Obj.size").via, Via::ExportedTypeField);
}

#[test]
fn cycles_terminate_and_alias() {
    let s = surface_of("cycle");
    assert_eq!(item(&s, "M.self").alias_of.as_deref(), Some("M"));
    assert_eq!(item(&s, "M.A.Root").alias_of.as_deref(), Some("M"));
    assert_eq!(item(&s, "M.loop").kind, ItemKind::Function);
    assert_eq!(item(&s, "M.A.f").kind, ItemKind::Function);
}

#[test]
fn parse_errors_are_reported_not_fatal() {
    let s = surface_of("broken");
    assert!(s.unresolved.iter().any(|u| u.reason == Reason::ParseError), "{:#?}", s.unresolved);
}

#[test]
fn type_names_resolve_through_module_locals() {
    let s = surface_of("idioms");
    let init = s.entry.clone();
    let types = init.with_file_name("Types.luau");
    assert_eq!(s.requires[&init]["Types"], types);
    assert_eq!(s.requires[&types]["Inner"], init.with_file_name("Inner.luau"));

    let name_of = |found: Option<(PathBuf, usize)>| {
        let (file, decl) = found?;
        match &s.files[&file].decls[decl].kind {
            gloss_syntax::DeclKind::TypeAlias(alias) => Some(format!("{}:{}", file_name(&file), alias.name)),
            _ => None,
        }
    };
    assert_eq!(name_of(s.type_decl(&init, Some("Types"), "Point")).as_deref(), Some("Types.luau:Point"));
    // `export type Alias = Inner.Alias` in Types.luau is followed.
    assert_eq!(name_of(s.type_decl(&init, Some("Types"), "Alias")).as_deref(), Some("Inner.luau:Alias"));
    assert_eq!(s.type_decl(&init, None, "Point"), s.type_decl(&init, Some("Types"), "Point"));
    assert_eq!(s.type_decl(&init, Some("Types"), "Missing"), None);
    assert_eq!(s.type_decl(&init, Some("Nope"), "Point"), None);
    assert_eq!(s.type_decl(&init, None, "number"), None);
}
