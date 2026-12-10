//! Which members are probed, and through which expressions.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use gloss_model::{Declared, Item, Kind, PackageModel, mentions_any};
use serde::Serialize;

use crate::config::ProbeConfig;
use crate::parse::{is_function_type, takes_self};

/// Why a member is probed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reason {
    /// Declared by hand in docs: the code says nothing about it.
    HandDeclared,
    /// No declaration in code to read a type from.
    NoDeclaration,
    /// Typed `any` somewhere in its code declaration.
    Any,
    /// Its public path starts with a `[probe.roots]` prefix.
    Prefix,
    /// A member of a container in `[probe.roots]`.
    Container,
    /// A field of a type in `[probe.roots]`.
    Field,
    /// Named in `[probe.expr]`.
    Expr,
}

/// Where a probed member's result goes in the model.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Slot {
    /// The item with this ID.
    Item(String),
    /// The field `name` of the type item `ty`.
    Field { ty: String, name: String },
}

/// One probed member.
#[derive(Debug, Clone)]
pub(crate) struct Target {
    pub slot: Slot,
    /// The item ID, or `Type.field` (`Type:field` for a method) for a field.
    pub id: String,
    /// The name its signature is shown with: the ID, or the container for `__call`.
    pub display: String,
    /// A method: its type's first parameter is `self`, which the signature leaves out.
    pub drop_self: bool,
    /// A function or method, so a probe that finds anything else found the wrong thing.
    pub function: bool,
    pub reasons: Vec<Reason>,
    /// The expressions that reach it; empty when nothing does.
    pub exprs: Vec<String>,
}

/// The targets of one package, and the config keys it used.
#[derive(Debug, Default)]
pub(crate) struct Selection {
    pub targets: Vec<Target>,
    pub used_roots: BTreeSet<String>,
    pub used_exprs: BTreeSet<String>,
}

/// Selects the members of `package` to probe (see [`Reason`]) and their expressions: the public
/// path with its longest `[probe.roots]` prefix replaced, else its container's roots.
pub(crate) fn select(package: &PackageModel, config: &ProbeConfig) -> Selection {
    let mut selection = Selection::default();
    let mut containers: BTreeMap<&str, &[String]> = BTreeMap::new();
    let mut types: Vec<(&str, &Item, &[String])> = Vec::new();
    let mut prefixes: Vec<(&str, &[String])> = Vec::new();
    for (key, roots) in &config.roots {
        let item = package.items.get(key);
        if key.starts_with("type ") {
            if let Some(item) = item.filter(|item| item.kind.is_type()) {
                types.push((key, item, roots));
                selection.used_roots.insert(key.clone());
            }
            continue;
        }
        match item {
            Some(item) if item.kind.is_container() => {
                containers.insert(key, roots);
                selection.used_roots.insert(key.clone());
            }
            _ => prefixes.push((key, roots)),
        }
    }
    prefixes.sort_by_key(|(prefix, _)| Reverse(prefix.len()));

    for (id, item) in &package.items {
        if !matches!(
            item.kind,
            Kind::Function | Kind::Method | Kind::Property | Kind::Callable
        ) {
            continue;
        }
        let explicit = explicit(config, id);
        if explicit.is_none() && hidden(package, item) {
            continue;
        }
        let mut reasons = Vec::new();
        if item.declared == Declared::Docs {
            reasons.push(Reason::HandDeclared);
        }
        let code = item.code.as_ref();
        if code.and_then(|c| c.declaration.as_ref()).is_none() {
            reasons.push(Reason::NoDeclaration);
        }
        if code.is_some_and(|code| {
            code.ty.as_deref().is_some_and(mentions_any)
                || code.returns.as_deref().is_some_and(mentions_any)
                || code
                    .params
                    .iter()
                    .any(|p| p.ty.as_deref().is_some_and(mentions_any))
        }) {
            reasons.push(Reason::Any);
        }
        let prefix = item.public_path.as_deref().and_then(|path| {
            prefixes
                .iter()
                .find(|(prefix, _)| is_under(path, prefix))
                .copied()
        });
        if let Some((prefix, _)) = prefix {
            reasons.push(Reason::Prefix);
            selection.used_roots.insert(prefix.to_owned());
        }
        let container = item.parent.as_deref().and_then(|p| containers.get(p));
        if container.is_some() {
            reasons.push(Reason::Container);
        }
        if let Some((key, _)) = explicit {
            reasons.push(Reason::Expr);
            selection.used_exprs.insert(key.to_owned());
        }
        if reasons.is_empty() {
            continue;
        }
        let exprs = match (explicit, &item.public_path, container) {
            (Some((_, exprs)), _, _) => exprs.to_vec(),
            (None, Some(path), _) => match prefix {
                Some((prefix, roots)) => roots
                    .iter()
                    .map(|root| expression(&format!("{root}{}", &path[prefix.len()..])))
                    .collect(),
                None => vec![expression(path)],
            },
            (None, None, Some(roots)) => roots
                .iter()
                .map(|root| format!("{root}.{}", item.name))
                .collect(),
            (None, None, None) => Vec::new(),
        };
        let display = match item.kind {
            Kind::Callable => item.parent.clone().unwrap_or_else(|| id.clone()),
            _ => id.clone(),
        };
        selection.targets.push(Target {
            slot: Slot::Item(id.clone()),
            id: id.clone(),
            display,
            drop_self: item.kind == Kind::Method,
            function: matches!(item.kind, Kind::Function | Kind::Method),
            reasons,
            exprs,
        });
    }

    for (key, item, roots) in types {
        for field in &item.fields {
            let declared = field.ty.as_deref().unwrap_or("");
            let drop_self = takes_self(declared);
            let separator = if drop_self { ':' } else { '.' };
            let id = format!("{}{separator}{}", item.name, field.name);
            let mut reasons = vec![Reason::Field];
            let exprs = match explicit(config, &id) {
                Some((key, exprs)) => {
                    reasons.push(Reason::Expr);
                    selection.used_exprs.insert(key.to_owned());
                    exprs.to_vec()
                }
                None => roots
                    .iter()
                    .map(|root| format!("{root}.{}", field.name))
                    .collect(),
            };
            selection.targets.push(Target {
                slot: Slot::Field {
                    ty: key.to_owned(),
                    name: field.name.clone(),
                },
                display: id.clone(),
                id,
                drop_self,
                function: is_function_type(declared),
                reasons,
                exprs,
            });
        }
    }
    selection
}

/// Whether `item`, or a container of it, is `@private`, `@ignore`d or named `_x` (not `__x`).
fn hidden(package: &PackageModel, item: &Item) -> bool {
    let mut current = Some(item);
    // Bounded, in case a malformed model has a cycle.
    for _ in 0..=package.items.len() {
        let Some(item) = current else {
            return false;
        };
        if item.attrs.private
            || (item.name.starts_with('_') && !item.name.starts_with("__"))
            || item.doc.as_ref().is_some_and(|doc| doc.block.is_ignored())
        {
            return true;
        }
        current = item.parent.as_deref().and_then(|parent| package.items.get(parent));
    }
    false
}

/// The `[probe.expr]` entry for `id`, with either separator before the last name.
fn explicit<'a>(config: &'a ProbeConfig, id: &str) -> Option<(&'a str, &'a [String])> {
    if let Some((key, exprs)) = config.expr.get_key_value(id) {
        return Some((key, exprs));
    }
    let at = id.rfind(['.', ':'])?;
    let swapped = format!(
        "{}{}{}",
        &id[..at],
        if &id[at..=at] == "." { ":" } else { "." },
        &id[at + 1..]
    );
    config
        .expr
        .get_key_value(&swapped)
        .map(|(key, exprs)| (key.as_str(), exprs.as_slice()))
}

/// Whether `path` is `prefix` or below it.
fn is_under(path: &str, prefix: &str) -> bool {
    path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with(['.', ':', '[']))
}

/// A public path as an expression: a trailing `:method` is read with `.`.
fn expression(path: &str) -> String {
    match path.rfind(':') {
        Some(at) if !path[at..].contains('(') => format!("{}.{}", &path[..at], &path[at + 1..]),
        _ => path.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gloss_model::{CodeParam, CodeSource, Field};

    fn item(id: &str, kind: Kind) -> Item {
        let path = id.strip_prefix("type ").unwrap_or(id);
        let (parent, name) = match path.rfind(['.', ':']) {
            Some(at) => (Some(path[..at].to_owned()), path[at + 1..].to_owned()),
            None => (None, path.to_owned()),
        };
        serde_json::from_value(serde_json::json!({
            "id": id, "name": name, "kind": kind, "parent": parent, "declared": "code",
            "public_path": null, "summary": null, "description": null, "signature": null,
            "ty": null, "code": null, "doc": null, "summary_comment": null,
        }))
        .unwrap()
    }

    fn declared(mut item: Item, declaration: &str) -> Item {
        item.code = Some(CodeSource {
            declaration: Some(declaration.to_owned()),
            ..CodeSource::default()
        });
        item
    }

    fn package() -> PackageModel {
        let mut items = vec![
            item("Scribe", Kind::Namespace),
            item("Value", Kind::Class),
            item("Server", Kind::Namespace),
            item("Signal", Kind::Class),
            item("Net", Kind::Namespace),
        ];
        let mut toggle = item("Value.Toggle", Kind::Function);
        toggle.declared = Declared::Docs;
        items.push(toggle);
        let mut flush = declared(
            item("Server.Flush", Kind::Function),
            "function Data.Flush(player: Player)",
        );
        flush.public_path = Some("Scribe.new().Server.Flush".into());
        items.push(flush);
        let mut has = declared(
            item("Signal:HasListeners", Kind::Method),
            "function Signal.HasListeners(self: any): boolean",
        );
        has.code.as_mut().unwrap().params = vec![CodeParam {
            name: "self".into(),
            ty: Some("any".into()),
        }];
        items.push(has);
        // Fully typed and public: not a target.
        let mut void = declared(
            item("Net.Void", Kind::Function),
            "function Net.Void(ticket: Ticket<number>): boolean",
        );
        void.public_path = Some("Net.Void".into());
        void.code.as_mut().unwrap().params = vec![CodeParam {
            name: "ticket".into(),
            ty: Some("Ticket<company>".into()),
        }];
        items.push(void);
        let mut version = item("Net.Version", Kind::Property);
        version.public_path = Some("Net.Version".into());
        items.push(version);
        // Private by name, by tag or through its container: not probed.
        let mut seam = item("Net._Internal", Kind::Property);
        seam.public_path = Some("Net._Internal".into());
        items.push(seam);
        let mut hidden = item("Hidden", Kind::Namespace);
        hidden.attrs.private = true;
        items.push(hidden);
        let mut secret = item("Hidden.Secret", Kind::Property);
        secret.public_path = Some("Hidden.Secret".into());
        items.push(secret);
        let mut call = declared(
            item("Scribe.__call", Kind::Callable),
            "function __call(_self: any, options: Options)",
        );
        call.public_path = Some("Scribe.__call".into());
        call.code.as_mut().unwrap().params = vec![
            CodeParam {
                name: "_self".into(),
                ty: Some("any".into()),
            },
            CodeParam {
                name: "options".into(),
                ty: Some("Options".into()),
            },
        ];
        items.push(call);
        let mut args = item("type Net.ListenerArgs", Kind::Type);
        args.fields = vec![
            Field {
                name: "On".into(),
                ty: Some("(callback: NetPrefixed<F, Player>) -> Connection".into()),
                ..Field::default()
            },
            Field {
                name: "Wait".into(),
                ty: Some("NetWait<F, Player>".into()),
                ..Field::default()
            },
            Field {
                name: "Destroy".into(),
                ty: Some("(self: ListenerSelf) -> ()".into()),
                ..Field::default()
            },
        ];
        items.push(args);
        PackageModel {
            name: "test/pkg".into(),
            root: "Scribe".into(),
            items: items
                .into_iter()
                .map(|item| (item.id.clone(), item))
                .collect(),
            ..PackageModel::default()
        }
    }

    fn config() -> ProbeConfig {
        let mut config = ProbeConfig::new("fixture.luau");
        let roots = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        config.roots.insert("Scribe.new()".into(), roots(&["Data"]));
        config
            .roots
            .insert("Value".into(), roots(&["node.Coins", "node.Music"]));
        config.roots.insert(
            "type Net.ListenerArgs".into(),
            roots(&["Bundle.Server.Move"]),
        );
        config.roots.insert("Nowhere".into(), roots(&["x"]));
        config
            .expr
            .insert("Scribe.__call".into(), roots(&["Scribe.new"]));
        config.expr.insert(
            "ListenerArgs.Wait".into(),
            roots(&["Bundle.Server.Move.Wait"]),
        );
        config
    }

    /// ID, reasons, expressions, display, `drop_self` and `function` of a target.
    type Found<'a> = (&'a str, &'a [Reason], Vec<&'a str>, &'a str, bool, bool);

    #[test]
    fn selects_targets_and_expressions() {
        let selection = select(&package(), &config());
        let found: Vec<Found> = selection
            .targets
            .iter()
            .map(|t| {
                (
                    t.id.as_str(),
                    t.reasons.as_slice(),
                    t.exprs.iter().map(String::as_str).collect(),
                    t.display.as_str(),
                    t.drop_self,
                    t.function,
                )
            })
            .collect();
        use Reason::*;
        assert_eq!(
            found,
            [
                (
                    "Net.Version",
                    &[NoDeclaration][..],
                    vec!["Net.Version"],
                    "Net.Version",
                    false,
                    false
                ),
                (
                    "Scribe.__call",
                    &[Any, Expr][..],
                    vec!["Scribe.new"],
                    "Scribe",
                    false,
                    false
                ),
                (
                    "Server.Flush",
                    &[Prefix][..],
                    vec!["Data.Server.Flush"],
                    "Server.Flush",
                    false,
                    true
                ),
                (
                    "Signal:HasListeners",
                    &[Any][..],
                    vec![],
                    "Signal:HasListeners",
                    true,
                    true
                ),
                (
                    "Value.Toggle",
                    &[HandDeclared, NoDeclaration, Container][..],
                    vec!["node.Coins.Toggle", "node.Music.Toggle"],
                    "Value.Toggle",
                    false,
                    true
                ),
                (
                    "ListenerArgs.On",
                    &[Field][..],
                    vec!["Bundle.Server.Move.On"],
                    "ListenerArgs.On",
                    false,
                    true
                ),
                (
                    "ListenerArgs.Wait",
                    &[Field, Expr][..],
                    vec!["Bundle.Server.Move.Wait"],
                    "ListenerArgs.Wait",
                    false,
                    false
                ),
                (
                    "ListenerArgs:Destroy",
                    &[Field][..],
                    vec!["Bundle.Server.Move.Destroy"],
                    "ListenerArgs:Destroy",
                    true,
                    true
                ),
            ]
        );
        assert_eq!(
            selection.targets[6].slot,
            Slot::Field {
                ty: "type Net.ListenerArgs".into(),
                name: "Wait".into()
            }
        );
        // `Nowhere` is neither a container nor a type here, and no path starts with it.
        assert_eq!(
            selection
                .used_roots
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["Scribe.new()", "Value", "type Net.ListenerArgs"]
        );
        assert_eq!(selection.used_exprs.len(), 2);
    }

    #[test]
    fn paths_words_and_prefixes() {
        assert!(is_under("Scribe.new().Server.Flush", "Scribe.new()"));
        assert!(is_under("Scribe.new()", "Scribe.new()"));
        assert!(!is_under("Scribe.newer", "Scribe.new"));
        assert!(!is_under("Scribe.new().X", "Scribe.new"));
        assert_eq!(
            expression("ScribeLeaderstats.Start():Stop"),
            "ScribeLeaderstats.Start().Stop"
        );
        assert_eq!(expression("A:B().C"), "A:B().C");
        assert!(mentions_any("(self: any) -> ()") && mentions_any("{ [string]: any }"));
        assert!(!mentions_any("company") && !mentions_any("anything") && !mentions_any("Many"));
    }
}
