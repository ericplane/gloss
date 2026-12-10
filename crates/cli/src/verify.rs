//! Comparing docs models before and after an edit ([`build_after`] reads the new text from
//! memory), to prove it changed no docs or to report what it changed.

use std::collections::BTreeSet;
use std::path::Path;

use gloss_edit::FileChange;
use gloss_model::PackageModel;
use gloss_resolve::Overlay;
use serde_json::{Map, Value};

use crate::project::{Built, Project};

/// Item fields that say where docs came from rather than what they say.
const SOURCES: &[&str] = &["code", "doc", "summary_comment", "note"];
/// Package fields that are provenance or findings rather than docs.
const PACKAGE_EXTRAS: &[&str] = &["entry", "unresolved", "issues"];
/// Fields removed at any depth inside an item: locations, and the unpublished `--` notes.
const LOCATIONS: &[&str] = &["file", "line", "end_line", "note"];

/// The model's content as JSON without provenance: only what a reader of the docs would see.
/// `parse_errors` becomes a count, so an edit that breaks a file still shows.
pub fn content(model: &PackageModel) -> Value {
    let mut value = serde_json::to_value(model).unwrap_or(Value::Null);
    let Value::Object(package) = &mut value else {
        return value;
    };
    for key in PACKAGE_EXTRAS {
        package.remove(*key);
    }
    if let Some(Value::Array(errors)) = package.remove("parse_errors") {
        package.insert("parse_errors".into(), errors.len().into());
    }
    if let Some(Value::Object(items)) = package.get_mut("items") {
        for item in items.values_mut() {
            if let Value::Object(fields) = item {
                for key in SOURCES {
                    fields.remove(*key);
                }
            }
            strip_locations(item);
        }
    }
    value
}

fn strip_locations(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for key in LOCATIONS {
                map.remove(*key);
            }
            map.values_mut().for_each(strip_locations);
        }
        Value::Array(values) => values.iter_mut().for_each(strip_locations),
        _ => {}
    }
}

/// How one item's content differs between two models.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemChange {
    /// The item's ID, or [`PACKAGE`] for the package's own fields (`containers`, `aliases`).
    pub id: String,
    pub kind: ChangeKind,
}

/// The ID [`ItemChange`] uses for differences outside the items.
pub const PACKAGE: &str = "(package)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Removed,
    /// The differing fields, one level into objects: `summary`, `attrs.tags`, `signature.params`.
    Changed(Vec<String>),
}

impl std::fmt::Display for ItemChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.kind {
            ChangeKind::Added => write!(f, "{}: added", self.id),
            ChangeKind::Removed => write!(f, "{}: removed", self.id),
            ChangeKind::Changed(fields) => write!(f, "{}: {} changed", self.id, fields.join(", ")),
        }
    }
}

/// Each content difference as a line, such as `Server.Flush: summary changed`, sorted.
pub fn changed_items(before: &PackageModel, after: &PackageModel) -> Vec<String> {
    item_changes(before, after).iter().map(ToString::to_string).collect()
}

/// Every difference in [`content`]: package fields first, then items by ID.
pub fn item_changes(before: &PackageModel, after: &PackageModel) -> Vec<ItemChange> {
    let (before, after) = (content(before), content(after));
    let mut out = Vec::new();
    let package_fields = differing_fields(&before, &after, &["items"]);
    if !package_fields.is_empty() {
        out.push(ItemChange { id: PACKAGE.to_owned(), kind: ChangeKind::Changed(package_fields) });
    }
    let none = Map::new();
    let items = |model: &Value| model.get("items").and_then(Value::as_object).unwrap_or(&none).clone();
    let (old, new) = (items(&before), items(&after));
    let ids: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    for id in ids {
        let kind = match (old.get(id), new.get(id)) {
            (Some(_), None) => ChangeKind::Removed,
            (None, Some(_)) => ChangeKind::Added,
            (Some(a), Some(b)) if a != b => ChangeKind::Changed(differing_fields(a, b, &[])),
            _ => continue,
        };
        out.push(ItemChange { id: id.clone(), kind });
    }
    out
}

/// The keys whose values differ, as `key`, or `key.subkey` where both values are objects.
fn differing_fields(a: &Value, b: &Value, skip: &[&str]) -> Vec<String> {
    let none = Map::new();
    let (a, b) = (a.as_object().unwrap_or(&none), b.as_object().unwrap_or(&none));
    let keys: BTreeSet<&String> = a.keys().chain(b.keys()).filter(|key| !skip.contains(&key.as_str())).collect();
    let mut out = Vec::new();
    for key in keys {
        let (x, y) = (a.get(key).unwrap_or(&Value::Null), b.get(key).unwrap_or(&Value::Null));
        if x == y {
            continue;
        }
        match (x, y) {
            (Value::Object(_), Value::Object(_)) => {
                out.extend(differing_fields(x, y, &[]).into_iter().map(|sub| format!("{key}.{sub}")));
            }
            _ => out.push(key.clone()),
        }
    }
    out
}

/// The new text of `changes` by absolute path (`None` for a removed file).
pub fn overlay(root: &Path, changes: &[FileChange]) -> Overlay {
    changes
        .iter()
        .map(|change| (root.join(&change.path), (!change.removed).then(|| change.after.clone())))
        .collect()
}

/// The project's models as they would be after `changes`, without writing anything.
pub fn build_after(project: &Project, changes: &[FileChange]) -> Vec<Built> {
    project.build_models_with(&overlay(&project.root, changes))
}

/// Every content difference between two builds of the project's packages, as [`changed_items`]
/// lines, each prefixed with the package's name when there are several.
pub fn compare(before: &[Built], after: &[Built]) -> Vec<String> {
    let several = before.len().max(after.len()) > 1;
    let mut out = Vec::new();
    for index in 0..before.len().max(after.len()) {
        let (old, new) = (before.get(index), after.get(index));
        let name = old.or(new).map(|built| built.model.name.clone()).unwrap_or_default();
        let prefix = if several { format!("{name}: ") } else { String::new() };
        match (old, new) {
            (Some(old), Some(new)) if old.model.name == new.model.name => {
                out.extend(changed_items(&old.model, &new.model).into_iter().map(|line| format!("{prefix}{line}")));
            }
            (Some(_), Some(new)) => out.push(format!("{prefix}became package `{}`", new.model.name)),
            (Some(_), None) => out.push(format!("{prefix}package removed")),
            (None, Some(_)) => out.push(format!("{prefix}package added")),
            (None, None) => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use gloss_model::{Attrs, CodeSource, Declared, DocForm, DocSource, Field, Item, Kind, Link, PackageModel};

    use super::*;

    fn item(id: &str, summary: &str) -> Item {
        Item {
            id: id.into(),
            name: id.rsplit(['.', ':']).next().unwrap_or(id).into(),
            kind: Kind::Function,
            parent: Some("Server".into()),
            members: Vec::new(),
            declared: Declared::Code,
            public_path: Some(format!("Net.{id}")),
            summary: Some(summary.into()),
            description: None,
            signature: None,
            ty: None,
            fields: vec![Field { name: "x".into(), ty: Some("number".into()), line: Some(3), ..Field::default() }],
            attrs: Attrs::default(),
            errors: Vec::new(),
            links: vec![Link { text: "Server".into(), target: Some("Server".into()), line: Some(4), file: None }],
            code: Some(CodeSource { file: "src/init.luau".into(), line: 10, end_line: 12, public: true, ..CodeSource::default() }),
            doc: Some(DocSource {
                file: "src/init.luau".into(),
                line: 5,
                end_line: 9,
                form: DocForm::Block,
                attached: true,
                block: Default::default(),
                signature: None,
                review: None,
                signature_line: None,
                review_line: None,
            }),
            summary_comment: None,
            note: None,
            computed: None,
        }
    }

    fn model(items: Vec<Item>) -> PackageModel {
        PackageModel {
            name: "ericplane/signet".into(),
            entry: "src/init.luau".into(),
            root: "Net".into(),
            items: items.into_iter().map(|item| (item.id.clone(), item)).collect(),
            ..PackageModel::default()
        }
    }

    #[test]
    fn content_leaves_out_provenance() {
        let value = content(&model(vec![item("Server.Flush", "Flushes.")]));
        let flush = &value["items"]["Server.Flush"];
        for key in ["code", "doc", "summary_comment", "note"] {
            assert!(flush.get(key).is_none(), "{key}: {flush}");
        }
        assert!(flush["fields"][0].get("line").is_none(), "{flush}");
        assert!(flush["links"][0].get("line").is_none(), "{flush}");
        assert_eq!(flush["links"][0]["target"], "Server");
        assert_eq!(flush["summary"], "Flushes.");
        assert_eq!(flush["public_path"], "Net.Server.Flush");
        assert!(value.get("entry").is_none(), "{value}");
        assert_eq!(value["root"], "Net");
    }

    #[test]
    fn moved_docs_are_the_same_content() {
        let before = model(vec![item("Server.Flush", "Flushes.")]);
        let mut after = before.clone();
        let flush = after.items.get_mut("Server.Flush").unwrap();
        flush.doc.as_mut().unwrap().line = 1;
        flush.doc.as_mut().unwrap().form = DocForm::Entry;
        flush.doc.as_mut().unwrap().file = "docs/api/Server.md".into();
        flush.code.as_mut().unwrap().line = 6;
        flush.fields[0].line = Some(1);
        assert_eq!(content(&before), content(&after));
        assert!(changed_items(&before, &after).is_empty());
    }

    #[test]
    fn changes_are_named_by_item_and_field() {
        let before = model(vec![item("Server.Flush", "Flushes."), item("Server.Kick", "Kicks."), item("Server.Old", "Old.")]);
        let mut after = model(vec![item("Server.Flush", "Writes now."), item("Server.Kick", "Kicks."), item("Server.New", "New.")]);
        after.items.get_mut("Server.Kick").unwrap().attrs.yields = true;
        after.containers.push("Server".into());
        assert_eq!(
            changed_items(&before, &after),
            [
                "(package): containers changed",
                "Server.Flush: summary changed",
                "Server.Kick: attrs.yields changed",
                "Server.New: added",
                "Server.Old: removed",
            ]
        );
    }

    #[test]
    fn a_new_parse_error_is_a_change() {
        let before = model(Vec::new());
        let mut after = before.clone();
        after.parse_errors.push(gloss_model::Note {
            file: "src/init.luau".into(),
            line: 3,
            message: "expected `end`".into(),
            path: None,
        });
        assert_eq!(changed_items(&before, &after), ["(package): parse_errors changed"]);
    }
}
