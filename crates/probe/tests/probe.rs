//! End to end through `luau-lsp analyze`. Needs luau-lsp, so it is ignored; run with
//! `GLOSS_EXAMPLE_DEFINITIONS=path/to/globalTypes.d.luau cargo test -p gloss-probe -- --ignored`.

use std::path::{Path, PathBuf};

use gloss_example::ExampleConfig;
use gloss_model::{Item, Kind, NameDiff, PackageModel, Param, Return, Signature, TypePart, Verdict};
use gloss_probe::{ProbeConfig, Status};

/// A signature as docs show it: parameters as `(name, type)`, `self` left out.
fn signature(text: &str, params: &[(&str, &str)], returns: &[&str]) -> Option<Signature> {
    Some(Signature {
        text: text.into(),
        generics: Vec::new(),
        params: params
            .iter()
            .map(|(name, ty)| Param {
                name: (*name).into(),
                ty: Some((*ty).into()),
                desc: None,
            })
            .collect(),
        returns: returns
            .iter()
            .map(|ty| Return {
                ty: Some((*ty).into()),
                desc: None,
            })
            .collect(),
    })
}

fn item(id: &str, kind: Kind, declared: &str, public_path: Option<&str>) -> Item {
    let path = id.strip_prefix("type ").unwrap_or(id);
    let (parent, name) = match path.rfind(['.', ':']) {
        Some(at) => (Some(&path[..at]), &path[at + 1..]),
        None => (None, path),
    };
    serde_json::from_value(serde_json::json!({
        "id": id, "name": name, "kind": kind, "parent": parent, "declared": declared,
        "public_path": public_path, "summary": null, "description": null, "signature": null,
        "ty": null, "code": null, "doc": null, "summary_comment": null,
    }))
    .unwrap()
}

/// The model gloss would build from `tests/fixtures/counter`, cut down to what probes read.
fn package() -> PackageModel {
    let mut loose = item(
        "Counter.Loose",
        Kind::Property,
        "code",
        Some("Counter.Loose"),
    );
    loose.code = Some(gloss_model::CodeSource {
        declaration: Some("Counter.Loose = nil :: any".into()),
        ty: Some("any".into()),
        ..gloss_model::CodeSource::default()
    });
    // An exported alias, probed for re-sugaring.
    let mut alias = item(
        "type Counter.Counter",
        Kind::Type,
        "code",
        Some("Counter.Counter"),
    );
    alias.code = Some(gloss_model::CodeSource {
        declaration: Some("export type Counter = {".into()),
        ..gloss_model::CodeSource::default()
    });
    // The docs' `Counter` is the exported type, checked as `Counter.Counter`.
    let mut new = item("Counter.new", Kind::Function, "docs", Some("Counter.new"));
    new.signature = signature(
        "Counter.new(start: number): Counter",
        &[("start", "number")],
        &["Counter"],
    );
    // The docs accept `nil` and name the parameter `counter`; the code takes `c`.
    let mut describe = item(
        "Counter.describe",
        Kind::Function,
        "docs",
        Some("Counter.describe"),
    );
    describe.signature = signature(
        "Counter.describe(counter: CounterObj?): string",
        &[("counter", "CounterObj?")],
        &["string"],
    );
    // Returns a type nothing defines: not checked.
    let mut reset = item("Counter.reset", Kind::Function, "docs", Some("Counter.reset"));
    reset.signature = signature(
        "Counter.reset(c: CounterObj): Snapshot",
        &[("c", "CounterObj")],
        &["Snapshot"],
    );
    // A string by the docs, a number by the code.
    let mut count = item("CounterObj.Count", Kind::Property, "docs", None);
    count.ty = Some("string".into());
    // The docs return `number?`, looser than the code; `N` is a placeholder.
    let mut add = item("CounterObj:Add", Kind::Method, "docs", None);
    add.signature = signature("CounterObj:Add(n: N): number?", &[("n", "N")], &["number?"]);
    let items = vec![
        item("Counter", Kind::Namespace, "code", Some("Counter")),
        new,
        loose,
        alias,
        describe,
        reset,
        item("CounterObj", Kind::Class, "docs", None),
        count,
        add,
        // Documented, but not on the real type.
        item("CounterObj:Reset", Kind::Method, "docs", None),
    ];
    PackageModel {
        name: "test/counter".into(),
        entry: "src/init.luau".into(),
        root: "Counter".into(),
        items: items
            .into_iter()
            .map(|item| (item.id.clone(), item))
            .collect(),
        ..PackageModel::default()
    }
}

#[test]
#[ignore = "needs luau-lsp and GLOSS_EXAMPLE_DEFINITIONS"]
fn probes_find_types_any_and_missing_members() {
    let Some(definitions) = std::env::var_os("GLOSS_EXAMPLE_DEFINITIONS") else {
        eprintln!("skipped: set GLOSS_EXAMPLE_DEFINITIONS to a globalTypes.d.luau");
        return;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/counter");
    let example = ExampleConfig {
        definitions: Some(PathBuf::from(definitions)),
        mount: [(
            "ReplicatedStorage/Packages/Counter".to_owned(),
            PathBuf::from("src"),
        )]
        .into(),
        ..ExampleConfig::default()
    };
    let mut probe = ProbeConfig::new("docs/probe.luau");
    probe.prelude = [
        r#"local ReplicatedStorage = game:GetService("ReplicatedStorage")"#,
        "local Counter = require(ReplicatedStorage.Packages.Counter)",
        "local Fixture = require(ReplicatedStorage.Shared.ProbeFixture)",
    ]
    .map(String::from)
    .to_vec();
    probe
        .roots
        .insert("CounterObj".into(), vec!["Fixture.counter".into()]);
    probe.placeholders.insert(
        "CounterObj".into(),
        [("N".to_owned(), "typeof($root.Count)".to_owned())].into(),
    );
    probe.validate().unwrap();

    let mut packages = [package()];
    let report = gloss_probe::run(&root, &example, &probe, &mut packages).unwrap();
    assert!(report.ran);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert!(report.work_dir.is_none());
    let package = &report.packages[0];
    for target in &package.targets {
        eprintln!("{}  {:?}  {:?}", target.id, target.status, target.computed);
    }
    let found: Vec<(&str, Status, Option<&str>)> = package
        .targets
        .iter()
        .map(|t| {
            let computed = t.computed.as_ref();
            let shown = computed.and_then(|c| c.signature.as_deref().or(c.ty.as_deref()));
            (t.id.as_str(), t.status, shown)
        })
        .collect();
    assert_eq!(
        found,
        [
            ("Counter.Loose", Status::Any, Some("any")),
            (
                "Counter.describe",
                Status::Typed,
                Some("Counter.describe(c: Counter): string")
            ),
            (
                "Counter.new",
                Status::Typed,
                Some("Counter.new(start: number): Counter")
            ),
            ("Counter.reset", Status::Typed, Some("Counter.reset(c: Counter)")),
            ("CounterObj.Count", Status::Typed, Some("number")),
            (
                "CounterObj:Add",
                Status::Typed,
                Some("CounterObj:Add(amount: number): number")
            ),
            ("CounterObj:Reset", Status::Missing, None),
        ]
    );
    let counts = package.counts;
    assert_eq!(
        (
            counts.members,
            counts.probes,
            counts.typed,
            counts.any,
            counts.missing
        ),
        (7, 7, 5, 1, 1)
    );
    assert_eq!(report.aliases.probed, 1);

    let verdicts: Vec<(&str, Option<Verdict>, Option<&TypePart>)> = package
        .targets
        .iter()
        .map(|t| {
            let check = t.computed.as_ref().and_then(|c| c.check.as_ref());
            (
                t.id.as_str(),
                check.map(|c| c.verdict),
                check.and_then(|c| c.part.as_ref()),
            )
        })
        .collect();
    assert_eq!(
        verdicts,
        [
            // A computed `any` says nothing to check against.
            ("Counter.Loose", None, None),
            (
                "Counter.describe",
                Some(Verdict::DocsWrong),
                Some(&TypePart::Param("counter".into()))
            ),
            ("Counter.new", Some(Verdict::Equivalent), None),
            ("Counter.reset", Some(Verdict::Unchecked), None),
            ("CounterObj.Count", Some(Verdict::Unrelated), None),
            (
                "CounterObj:Add",
                Some(Verdict::Imprecise),
                Some(&TypePart::Return)
            ),
            ("CounterObj:Reset", None, None),
        ]
    );
    let check = |id: &str| {
        let target = package.targets.iter().find(|t| t.id == id).unwrap();
        target.computed.as_ref().unwrap().check.clone().unwrap()
    };
    let reset = check("Counter.reset");
    let note = reset.note.as_deref().unwrap_or_default();
    assert!(note.contains("Snapshot"), "{note}");
    let names = |id: &str| -> Vec<(String, String)> {
        check(id)
            .names
            .into_iter()
            .map(|NameDiff { documented, real, .. }| (documented, real))
            .collect()
    };
    assert_eq!(names("Counter.describe"), [("counter".into(), "c".into())]);
    assert_eq!(names("CounterObj:Add"), [("n".into(), "amount".into())]);
    assert!(names("Counter.new").is_empty());
    let add = check("CounterObj:Add");
    assert_eq!(
        add.checked.as_deref(),
        Some("(self: any, n: N) -> number?")
    );
    assert_eq!(
        (
            counts.equivalent,
            counts.imprecise,
            counts.docs_wrong,
            counts.unrelated,
            counts.unchecked,
            counts.names
        ),
        (1, 1, 1, 1, 1, 2)
    );

    let new = packages[0].items["Counter.new"].computed.as_ref().unwrap();
    assert_eq!(new.expr.as_deref(), Some("Counter.new"));
    assert_eq!(new.ty.as_deref(), Some("(start: number) -> Counter"));
    assert!(
        packages[0].items["CounterObj:Reset"]
            .computed
            .as_ref()
            .unwrap()
            .missing
    );
    assert!(packages[0].items["type Counter.Counter"].computed.is_none());
}
