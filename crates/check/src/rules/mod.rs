//! The checks that read a docs model ([`gloss_model::PackageModel`]).

use gloss_model::{CodeParam, Declared, DocForm, DocSource, Item, Kind, PackageModel};

use crate::diagnostic::report_order;
use crate::{Coverage, Diagnostic};

mod fields;
mod issues;
mod links;
mod missing;
mod params;
mod probe;
mod redundant;
mod returns;
mod stale;
mod untyped;

pub use links::{SiteLink, SitePage, SiteTarget, site_links};

#[cfg(test)]
mod fixture;

/// Runs every model check on one package: sorted, deduplicated diagnostics at default levels,
/// for [`crate::CheckConfig::apply`].
pub fn run(model: &PackageModel) -> Vec<Diagnostic> {
    let links = links::Links::new(model);
    let mut out = Vec::new();
    for item in model.items.values() {
        missing::check(model, item, &mut out);
        params::check(model, item, &mut out);
        returns::check(model, item, &mut out);
        redundant::check(model, item, &mut out);
        untyped::check(model, item, &mut out);
        stale::check(model, item, &mut out);
        probe::check(model, item, &mut out);
        links.check(item, &mut out);
    }
    issues::check(model, &mut out);
    out.sort_by(report_order);
    out.dedup();
    out
}

/// [`run`], plus `field-line`, which reads files through `source` (`None` if unreadable).
pub fn run_with_sources(
    model: &PackageModel,
    source: &dyn Fn(&str) -> Option<String>,
) -> Vec<Diagnostic> {
    let mut out = run(model);
    fields::check(model, source, &mut out);
    out.sort_by(report_order);
    out.dedup();
    out
}

/// Documentation coverage of one package's public items, by ID.
pub fn coverage(model: &PackageModel) -> Coverage {
    missing::coverage(model)
}

/// Whether an item counts as public API that should be documented.
fn is_public_symbol(model: &PackageModel, item: &Item) -> bool {
    is_public_api(model, item) && model.alias_of(&item.id).is_none()
}

/// Whether an item is public API, counting properties that alias another item, as declarations must.
pub fn is_public_api(model: &PackageModel, item: &Item) -> bool {
    let public =
        item.declared == Declared::Docs || item.code.as_ref().is_some_and(|code| code.public);
    public
        && !is_hidden(item)
        && !is_unexported_type(item)
        && !is_type_field(model, item)
        && !in_hidden_container(model, item)
        && !backs_a_class(model, item)
}

/// A type in code that the entry module does not export: it has no public path.
fn is_unexported_type(item: &Item) -> bool {
    item.kind.is_type() && item.declared == Declared::Code && item.public_path.is_none()
}

/// A type that backs a class (`type Signal` behind `@class Signal`); only the class counts.
fn backs_a_class(model: &PackageModel, item: &Item) -> bool {
    item.kind.is_type() && model.class_types.values().any(|type_id| *type_id == item.id)
}

/// Private or ignored; a `_` prefix is private, but `__` marks a public metamethod.
fn is_hidden(item: &Item) -> bool {
    item.attrs.private
        || (item.name.starts_with('_') && !item.name.starts_with("__"))
        || item.doc.as_ref().is_some_and(|doc| doc.block.is_ignored())
}

fn is_type_field(model: &PackageModel, item: &Item) -> bool {
    parent(model, item).is_some_and(|parent| parent.kind.is_type())
}

fn in_hidden_container(model: &PackageModel, item: &Item) -> bool {
    let mut current = parent(model, item);
    // Bounded, in case a malformed model has a cycle.
    for _ in 0..model.items.len() {
        let Some(container) = current else {
            return false;
        };
        if is_hidden(container) {
            return true;
        }
        current = parent(model, container);
    }
    false
}

fn parent<'m>(model: &'m PackageModel, item: &Item) -> Option<&'m Item> {
    model.get(item.parent.as_deref()?)
}

/// The item as [`Diagnostic::symbol`] names it.
fn symbol(model: &PackageModel, item: &Item) -> String {
    symbol_for_id(model, &item.id)
}

/// The symbol for an ID: a type without `type ` and the package root, as in `ValueType`.
fn symbol_for_id(model: &PackageModel, id: &str) -> String {
    let Some(ty) = id.strip_prefix("type ") else {
        return id.to_owned();
    };
    let root = format!("{}.", model.root);
    match ty.strip_prefix(root.as_str()) {
        Some(name) if !model.root.is_empty() && !name.is_empty() => name.to_owned(),
        _ => ty.to_owned(),
    }
}

/// The item as messages name it: a method declared with `.` and `self` keeps its `.`.
fn display(model: &PackageModel, item: &Item) -> String {
    let symbol = symbol(model, item);
    let dotted_method = item.kind == Kind::Method
        && item.code.as_ref().is_some_and(|code| !code.is_method)
        && takes_explicit_self(item);
    match symbol.rfind(':') {
        Some(at) if dotted_method => format!("{}.{}", &symbol[..at], &symbol[at + 1..]),
        _ => symbol,
    }
}

/// The code's parameters without a leading `self`, or `None` when they are unknown.
fn known_params(item: &Item) -> Option<&[CodeParam]> {
    let code = item.code.as_ref()?;
    code.declaration.as_ref()?;
    Some(match code.params.split_first() {
        Some((first, rest)) if first.name == "self" => rest,
        _ => &code.params,
    })
}

/// The code's first parameter is literally `self`.
fn takes_explicit_self(item: &Item) -> bool {
    item.code
        .as_ref()
        .and_then(|code| code.params.first())
        .is_some_and(|param| param.name == "self")
}

/// The code says the item is a method: declared with `:`, or with an explicit `self`.
fn code_says_method(item: &Item) -> bool {
    item.code.as_ref().is_some_and(|code| code.is_method) || takes_explicit_self(item)
}

/// A `@param` name as matched against code: no `?` marker, and `...` for any varargs.
fn param_key(name: &str) -> &str {
    let name = name.strip_suffix('?').unwrap_or(name);
    if name.starts_with("...") { "..." } else { name }
}

/// Where the item is declared: its code, or else its docs.
fn declaration_site(item: &Item) -> Option<(&str, u32)> {
    if let Some(code) = &item.code {
        return Some((&code.file, code.line));
    }
    item.doc
        .as_ref()
        .or(item.summary_comment.as_ref())
        .map(|doc| (doc.file.as_str(), doc.line))
}

/// Whether line `line` of a doc can be deleted: not a `--[=[ ]=]` block's delimiter line.
fn line_is_deletable(doc: &DocSource, line: u32) -> bool {
    match doc.form {
        DocForm::Block => doc.line < line && line < doc.end_line,
        DocForm::TripleDash | DocForm::DoubleDash | DocForm::Entry => true,
    }
}

/// A doc line number as diagnostics store it.
fn line(line: usize) -> u32 {
    u32::try_from(line).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use gloss_model::{Issue, IssueKind, Kind, Note, PackageModel, Realm};

    use super::fixture::*;
    use super::{coverage, run};
    use crate::{CheckConfig, Report};

    /// A small package with one finding of most kinds.
    fn sample() -> PackageModel {
        let mut model = package([
            container("Server", Kind::Namespace)
                .code(10)
                .realm(&[Realm::Server])
                .doc(6, &["Runs on the server; see [Server.GetRank].", "@server"])
                .link("Server.GetRank", None, Some(7)),
            function("Server.Flush", &["player: Player"])
                .code(20)
                .realm(&[Realm::Server]),
            function("Server.GetMyRank", &["player: Player"])
                .code(31)
                .returns("number")
                .realm(&[Realm::Server])
                .doc(
                    25,
                    &[
                        "The player's rank.",
                        "@param player Player",
                        "@server",
                        "@return number -- from 0 to 255",
                    ],
                ),
            container("Signal", Kind::Class)
                .code(100)
                .doc(96, &["A signal.", "@class Signal"]),
            method("Signal:Connect", &["fn: (...any) -> ()"])
                .code(150)
                .returns("() -> ()")
                .doc(
                    144,
                    &[
                        "Connects a handler.",
                        "@param handler (...any) -> () -- called on fire",
                        "@return Connection",
                    ],
                ),
            // `untyped-export` is allowed by default, so `name` is not reported.
            function("Signal.new", &["name"])
                .code(160)
                .returns("Signal")
                .doc(157, &["Makes a signal."]),
        ]);
        model.issues.push(Issue {
            kind: IssueKind::Orphan,
            id: None,
            file: "docs/api/Server.md".into(),
            line: 12,
            message: "`Server.Stop` does not exist".into(),
            help: Some("did you mean `Server.Flush`?".into()),
            suggestion: None,
        });
        model.parse_errors.push(Note {
            file: "src/Broken.luau".into(),
            line: 3,
            message: "expected `end` to close `function` on line 1".into(),
            path: Some("Net.Broken".into()),
        });
        model
    }

    /// The checks, config, coverage and text report, as `gloss check` runs them.
    #[test]
    fn a_package_reads_as_a_report() {
        let model = sample();
        let config = CheckConfig::parse("[check]\nredundant-tag = \"warn\"\ncoverage = 90\n")
            .expect("valid config");
        let mut report: Report = run(&model)
            .into_iter()
            .filter_map(|diagnostic| config.apply(diagnostic))
            .collect();
        report.set_coverage(coverage(&model), config.coverage);
        let expected = [
            "docs/api/Server.md:12  error    orphan-doc       `Server.Stop` does not exist",
            "  help: did you mean `Server.Flush`?",
            "gloss.toml             error    missing-docs     documentation coverage is 83.3% (5 of 6 public symbols), below the minimum of 90%",
            "  help: document 1 more public symbol to reach 90%",
            "src/Broken.luau:3      error    parse-error      expected `end` to close `function` on line 1",
            "  help: the docs for `Net.Broken` are incomplete until this file parses",
            "src/init.luau:7        error    broken-link      link `Server.GetRank` does not resolve",
            "  help: did you mean `Server.GetMyRank`?",
            "src/init.luau:20       warning  missing-docs     function `Server.Flush` has no description",
            "src/init.luau:27       warning  redundant-tag    `@param player` restates the code",
            "src/init.luau:28       warning  redundant-tag    `@server` restates the realm of `Server`",
            "src/init.luau:29       warning  redundant-tag    the type of `@return` restates the code",
            "  help: Moonwave requires this type; delete `number` if Moonwave does not read these docs",
            "src/init.luau:98       warning  redundant-tag    `@class Signal` restates the code",
            "src/init.luau:146      warning  param-mismatch   `Signal:Connect` documents `handler`; the parameter is `fn`",
            "src/init.luau:147      warning  return-mismatch  `Signal:Connect` documents return type `Connection`; the code returns `() -> ()`",
            "",
            "4 errors, 7 warnings; coverage: 5 of 6 public symbols documented (83.3%, minimum 90%)",
            "",
        ];
        assert_eq!(report.to_text(false), expected.join("\n"));
    }
}
