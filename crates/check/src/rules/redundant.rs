//! `redundant-tag`: a doc tag that restates the code, which `gloss slim` deletes. The fix
//! deletes the line, or for a described `@param`, just its type.

use std::collections::BTreeMap;

use gloss_doc::{ParamRef, ReturnRef, Tag, TagKind};
use gloss_model::{
    CodeParam, CodeSource, Declared, DocForm, DocSource, Item, Kind, PackageModel, Realm,
};

use super::returns::slots;
use gloss_model::types::{
    fills_in, is_variadic, optional, return_values, same_tokens, same_type, table_fields,
};
use super::{code_says_method, display, line, line_is_deletable, param_key, parent, symbol};
use crate::{Diagnostic, Fix, Rule};

/// What part of a tag line restates the code.
enum Restated<'t> {
    /// The whole line.
    Line,
    /// Only its type, as written; the line also has a description.
    Type(&'t str),
}

pub(super) fn check(model: &PackageModel, item: &Item, out: &mut Vec<Diagnostic>) {
    let Some(doc) = &item.doc else {
        return;
    };
    let first = out.len();
    restating_tags(model, item, doc, out);
    keep_entry_body(doc, &mut out[first..]);
}

fn restating_tags(model: &PackageModel, item: &Item, doc: &DocSource, out: &mut Vec<Diagnostic>) {
    realms(model, item, doc, out);
    let Some(code) = item
        .code
        .as_ref()
        .filter(|_| item.declared == Declared::Code)
    else {
        return;
    };
    let placed_by_code = doc.attached && code.public && directly_above(item, doc, code);
    let explicit_within = doc
        .block
        .tags
        .iter()
        .any(|tag| matches!(tag.kind, TagKind::Within(_)));
    let dotted_name = doc
        .block
        .tags
        .iter()
        .any(|tag| placed_name(&tag.kind).is_some_and(|name| name.contains(['.', ':'])));
    for tag in &doc.block.tags {
        let restated = match &tag.kind {
            TagKind::Within(container) => {
                (placed_by_code && !dotted_name && names_parent(model, item, container))
                    .then_some(Restated::Line)
            }
            TagKind::Function(name) => (placed_by_code
                && item.kind == Kind::Function
                && !code_says_method(item)
                && declares(model, item, name, explicit_within))
            .then_some(Restated::Line),
            TagKind::Method(name) => (placed_by_code
                && item.kind == Kind::Method
                && code_says_method(item)
                && declares(model, item, name, explicit_within))
            .then_some(Restated::Line),
            TagKind::Class(name) => (placed_by_code
                && item.kind == Kind::Class
                && *name == item.name
                && model
                    .members(item)
                    .any(|member| member.code.as_ref().is_some_and(|code| code.is_method)))
            .then_some(Restated::Line),
            TagKind::Prop { name, ty } => (placed_by_code
                && item.kind == Kind::Property
                && *name == item.name
                && restates_type(ty.as_deref(), code.ty.as_deref()))
            .then_some(Restated::Line),
            TagKind::Type { name, ty } => (placed_by_code
                && item.kind == Kind::Type
                && names_type(item, code, name)
                && restates_type(ty.as_deref(), code.ty.as_deref()))
            .then_some(Restated::Line),
            TagKind::Interface(name) => (placed_by_code
                && item.kind == Kind::Type
                && names_type(item, code, name)
                && code.ty.as_deref().and_then(table_fields).is_some())
            .then_some(Restated::Line),
            TagKind::Field { name, ty, desc } if item.kind.is_type() => {
                let fields = code
                    .ty
                    .as_deref()
                    .and_then(table_fields)
                    .unwrap_or_default();
                fields
                    .iter()
                    .find(|(field, _)| field == name)
                    .and_then(|&(_, code_ty)| {
                        restated(ty.as_deref(), ty.clone(), desc.as_deref(), Some(code_ty))
                    })
            }
            TagKind::Param { name, ty, desc }
                if item.kind.is_callable() && code.declaration.is_some() =>
            {
                let key = param_key(name);
                code.params
                    .iter()
                    .find(|param| param.name == key)
                    .and_then(|param| {
                        let compared = ty.as_deref().map(|ty| {
                            if name.ends_with('?') {
                                optional(ty)
                            } else {
                                ty.to_owned()
                            }
                        });
                        restated(
                            ty.as_deref(),
                            compared,
                            desc.as_deref(),
                            param.ty.as_deref(),
                        )
                    })
            }
            _ => None,
        };
        if let Some(restated) = restated {
            // Deleting a `@param` line can hand its parameter, or another, a different tag.
            let deletable = !matches!(tag.kind, TagKind::Param { .. })
                || params_stay(model, item, doc, code, tag.line);
            report(model, item, doc, tag, restated, deletable, out);
        }
    }
    returns(model, item, doc, code, out);
}

/// Whether the parameters read the same without the `@param` tag on line `line`.
fn params_stay(
    model: &PackageModel,
    item: &Item,
    doc: &DocSource,
    code: &CodeSource,
    line: usize,
) -> bool {
    // Skip a first `self` that the signature drops.
    let shown = item
        .signature
        .as_ref()
        .map_or(code.params.len(), |signature| signature.params.len());
    let skip = code.params.len().saturating_sub(shown);
    let params = code.params.get(skip..).unwrap_or(&[]);
    let tags: Vec<ParamRef> = doc
        .block
        .params()
        .filter(|tag| param_key(tag.name.trim()) != "self")
        .collect();
    let aliases = model.type_aliases();
    let before = matched_params(params, &tags, &aliases);
    let without: Vec<ParamRef> = tags.iter().filter(|tag| tag.line != line).cloned().collect();
    before == matched_params(params, &without, &aliases)
}

/// The type and description each parameter shows with `tags`: matched by name, then position.
fn matched_params<'a>(
    params: &'a [CodeParam],
    tags: &[ParamRef<'a>],
    aliases: &BTreeMap<&str, &str>,
) -> Vec<(Option<&'a str>, Option<&'a str>)> {
    let mut used = vec![false; tags.len()];
    let mut found: Vec<Option<usize>> = vec![None; params.len()];
    for (index, param) in params.iter().enumerate() {
        if param.name.is_empty() {
            continue;
        }
        let key = param_key(param.name.trim());
        if let Some(tag) =
            (0..tags.len()).find(|&t| !used[t] && param_key(tags[t].name.trim()) == key)
        {
            used[tag] = true;
            found[index] = Some(tag);
        }
    }
    let mut left = (0..tags.len()).filter(|&t| !used[t]);
    for slot in found.iter_mut().filter(|slot| slot.is_none()) {
        let Some(tag) = left.next() else { break };
        *slot = Some(tag);
    }
    params
        .iter()
        .zip(found)
        .map(|(param, tag)| {
            let code_ty = param.ty.as_deref();
            match tag.map(|t| &tags[t]) {
                None => (code_ty, None),
                Some(tag) => {
                    let ty = match (code_ty, tag.ty) {
                        (None, ty) => ty,
                        (Some(code), Some(ty)) if fills_in(ty, code, aliases) => Some(ty),
                        (Some(code), _) => Some(code),
                    };
                    (ty, tag.desc)
                }
            }
        })
        .collect()
}

/// Keeps every line of a prose-less docs entry whose tag lines would all be deleted: what
/// remains would be a stub, which is not the item's docs.
fn keep_entry_body(doc: &DocSource, found: &mut [Diagnostic]) {
    if doc.form != DocForm::Entry || !doc.block.description.trim().is_empty() {
        return;
    }
    let deletes_line =
        |d: &Diagnostic| d.fix == Some(Fix::replace_lines(&doc.file, d.line..=d.line, ""));
    if found.iter().filter(|d| deletes_line(d)).count() < doc.block.tags.len() {
        return;
    }
    for diagnostic in found.iter_mut().filter(|d| deletes_line(d)) {
        diagnostic.fix = None;
        diagnostic.help = Some(
            "the entry has nothing else, and deleting every line would leave a stub, which is \
             not the item's docs"
                .to_owned(),
        );
    }
}

/// Whether the doc ends right above the item's declaration, but for its summary or note.
fn directly_above(item: &Item, doc: &DocSource, code: &CodeSource) -> bool {
    if doc.file != code.file || code.line <= doc.end_line {
        return false;
    }
    let gap = doc.end_line + 1..code.line;
    gap.is_empty()
        || [&item.summary_comment, &item.note].into_iter().flatten().any(|between| {
            between.file == doc.file && between.line == gap.start && between.end_line + 1 == gap.end
        })
}

/// The name a placing tag gives the item, such as `Raw.F32` in `@prop Raw.F32 T`.
fn placed_name(kind: &TagKind) -> Option<&str> {
    match kind {
        TagKind::Function(name) | TagKind::Method(name) | TagKind::Class(name) => Some(name),
        TagKind::Interface(name) => Some(name),
        TagKind::Prop { name, .. } | TagKind::Type { name, .. } => Some(name),
        _ => None,
    }
}

/// How a tag restates the code's type `code_ty`. `compared` is the tag's type as compared,
/// which differs from `ty` for an optional `name?`.
fn restated<'t>(
    ty: Option<&'t str>,
    compared: Option<String>,
    desc: Option<&str>,
    code_ty: Option<&str>,
) -> Option<Restated<'t>> {
    match (ty, compared, desc) {
        (None, _, None) => Some(Restated::Line),
        (None, _, Some(_)) => None,
        (Some(ty), Some(compared), desc) => {
            if !same_type(&compared, code_ty?) {
                return None;
            }
            Some(match desc {
                None => Restated::Line,
                Some(_) => Restated::Type(ty),
            })
        }
        (Some(_), None, _) => None,
    }
}

/// `@return` tags, compared value for value.
fn returns(
    model: &PackageModel,
    item: &Item,
    doc: &DocSource,
    code: &CodeSource,
    out: &mut Vec<Diagnostic>,
) {
    let Some(annotation) = code.returns.as_deref().filter(|_| item.kind.is_callable()) else {
        return;
    };
    let tags: Vec<ReturnRef> = doc.block.returns().collect();
    let values = return_values(annotation);
    let slots = slots(&tags);
    if tags.is_empty() || slots.len() != values.len() || values.iter().any(|v| is_variadic(v)) {
        return;
    }
    // Whether each tag's values are all typed as the code types them.
    let restates: Vec<bool> = (0..tags.len())
        .map(|tag| {
            let mut mine = slots
                .iter()
                .zip(&values)
                .filter(|(slot, _)| slot.tag == tag)
                .peekable();
            mine.peek().is_some()
                && mine.all(|(slot, value)| {
                    slot.ty
                        .is_some_and(|ty| !is_variadic(ty) && same_type(ty, value))
                })
        })
        .collect();
    let whole = |index: usize| restates[index] && tags[index].desc.is_none();
    for (index, ret) in tags.iter().enumerate() {
        if !restates[index] {
            continue;
        }
        let Some(tag) = doc
            .block
            .tags
            .iter()
            .find(|tag| tag.line == ret.line && matches!(tag.kind, TagKind::Return { .. }))
        else {
            continue;
        };
        let restated = match (ret.desc, ret.ty) {
            // A described tuple, `@return (A, B) -- why`, needs its type to cover every value.
            (Some(_), _) if slots.iter().filter(|slot| slot.tag == index).count() > 1 => {
                continue;
            }
            (Some(_), Some(ty)) => Restated::Type(ty),
            _ => Restated::Line,
        };
        // Deleting a line moves later `@return`s up a value, so they must all go too.
        let deletable = (index + 1..tags.len()).all(whole);
        report(model, item, doc, tag, restated, deletable, out);
    }
}

/// Realm tags that name exactly the realms of the container, which only members inherit.
fn realms(model: &PackageModel, item: &Item, doc: &DocSource, out: &mut Vec<Diagnostic>) {
    if item.kind.is_type() || item.is_container() {
        return;
    }
    let tags: Vec<(&Tag, Realm)> = doc
        .block
        .tags
        .iter()
        .filter_map(|tag| match tag.kind {
            TagKind::Server => Some((tag, Realm::Server)),
            TagKind::Client => Some((tag, Realm::Client)),
            TagKind::Plugin => Some((tag, Realm::Plugin)),
            _ => None,
        })
        .collect();
    if tags.is_empty() {
        return;
    }
    let Some(container) = parent(model, item) else {
        return;
    };
    let set = |realms: &mut dyn Iterator<Item = Realm>| {
        let mut set = [false; 3];
        for realm in realms {
            set[realm as usize] = true;
        }
        set
    };
    let given = set(&mut container.attrs.realm.iter().copied());
    let stated = set(&mut tags.iter().map(|(_, realm)| *realm));
    if given == [false; 3] || stated != given {
        return;
    }
    for (tag, _) in tags {
        let message = format!(
            "`@{}` restates the realm of `{}`",
            tag.kind.name(),
            display(model, container)
        );
        out.push(deletion(model, item, doc, tag, message, true));
    }
}

fn report(
    model: &PackageModel,
    item: &Item,
    doc: &DocSource,
    tag: &Tag,
    restated: Restated,
    deletable: bool,
    out: &mut Vec<Diagnostic>,
) {
    let diagnostic = match restated {
        Restated::Line => {
            let message = format!("`{}` restates the code", label(&tag.kind));
            deletion(model, item, doc, tag, message, deletable)
        }
        Restated::Type(ty) => {
            let at = line(tag.line);
            let label = match &tag.kind {
                TagKind::Return { .. } => "@return".to_owned(),
                kind => label(kind),
            };
            let diagnostic = Diagnostic::new(
                Rule::RedundantTag,
                &doc.file,
                at,
                format!("the type of `{label}` restates the code"),
            )
            .with_symbol(symbol(model, item));
            match &tag.kind {
                // `@param name -- why` is a tag Moonwave accepts.
                TagKind::Param { name, .. } => diagnostic
                    .with_help(format!("delete `{ty}` and keep the description"))
                    .with_fix(Fix::replace_text(
                        &doc.file,
                        at,
                        format!("{name} {ty}"),
                        name.as_str(),
                    )),
                // Moonwave rejects a field or `@return` with a description and no type.
                _ => diagnostic.with_help(format!(
                    "Moonwave requires this type; delete `{ty}` if Moonwave does not read \
                     these docs"
                )),
            }
        }
    };
    out.push(diagnostic);
}

/// A finding whose fix, when `deletable`, deletes the tag's line.
fn deletion(
    model: &PackageModel,
    item: &Item,
    doc: &DocSource,
    tag: &Tag,
    message: String,
    deletable: bool,
) -> Diagnostic {
    let at = line(tag.line);
    let diagnostic = Diagnostic::new(Rule::RedundantTag, &doc.file, at, message)
        .with_symbol(symbol(model, item));
    // Deleting a tag line can dedent a description indented deeper than the tags.
    if deletable && line_is_deletable(doc, at) && !doc.block.description_indented {
        diagnostic.with_fix(Fix::replace_lines(&doc.file, at..=at, ""))
    } else {
        diagnostic
    }
}

/// The tag as messages show it: `@param player`, `.Player`, `@return boolean`.
fn label(kind: &TagKind) -> String {
    match kind {
        TagKind::Class(name)
        | TagKind::Within(name)
        | TagKind::Function(name)
        | TagKind::Method(name)
        | TagKind::Interface(name)
        | TagKind::Prop { name, .. }
        | TagKind::Type { name, .. }
        | TagKind::Param { name, .. } => format!("@{} {name}", kind.name()),
        TagKind::Field { name, .. } => format!(".{name}"),
        TagKind::Return { ty: Some(ty), .. } => format!("@return {ty}"),
        kind => format!("@{}", kind.name()),
    }
}

/// `@within X` names the item's container.
fn names_parent(model: &PackageModel, item: &Item, container: &str) -> bool {
    item.parent.as_deref() == Some(container)
        || parent(model, item).is_some_and(|parent| parent.name == container)
}

/// `@function f` or `@method m` declares this item; without `@within`, `A.f` names `A` too.
fn declares(model: &PackageModel, item: &Item, written: &str, explicit_within: bool) -> bool {
    let qualified = written
        .split_once('.')
        .filter(|(owner, member)| !owner.is_empty() && !member.is_empty());
    match qualified {
        Some((owner, member)) if !explicit_within => {
            member == item.name && names_parent(model, item, owner)
        }
        _ => written == item.name,
    }
}

/// `@type Name<T>` or `@interface Name` names this type, with the code's generics if any.
fn names_type(item: &Item, code: &CodeSource, written: &str) -> bool {
    let (base, generics) = match written.split_once('<') {
        Some((base, rest)) => (
            base.trim(),
            Some(rest.rsplit_once('>').map_or(rest, |(g, _)| g)),
        ),
        None => (written.trim(), None),
    };
    base == item.name
        && generics.is_none_or(|generics| same_tokens(generics, &code.generics.join(", ")))
}

/// A declaring tag's type restates the code: it has none, or the code's.
fn restates_type(doc: Option<&str>, code: Option<&str>) -> bool {
    match doc {
        None => true,
        Some(doc) => code.is_some_and(|code| same_type(doc, code)),
    }
}

#[cfg(test)]
mod tests {
    use gloss_model::{Kind, Realm};

    use super::super::fixture::*;
    use super::super::run;
    use crate::{Fix, Level, Rule};

    fn findings(model: &gloss_model::PackageModel) -> Vec<String> {
        lines_of(&run(model), Rule::RedundantTag)
    }

    #[test]
    fn signet_wait_ready_restates_everything_but_its_tag_and_prose() {
        let model = package([
            container("Server", Kind::Namespace)
                .code(100)
                .realm(&[Realm::Server])
                .doc(95, &["@class Server", "@server", "The server API."]),
            function("Server.WaitReady", &["player: Player", "timeout: number?"])
                .code(617)
                .returns("boolean")
                .realm(&[Realm::Server])
                .note(
                    616,
                    &["Yields until the player is ready or the timeout expires."],
                )
                .doc(
                    604,
                    &[
                        "@within Server",
                        "@function WaitReady",
                        "@tag Lifecycle",
                        "@server",
                        "@yields",
                        "@param player Player",
                        "@param timeout number?",
                        "@return boolean",
                        "",
                        "Yields until the player completes the handshake.",
                    ],
                ),
        ]);
        let found = only(run(&model), Rule::RedundantTag);
        assert_eq!(
            lines_of(&found, Rule::RedundantTag),
            [
                "src/init.luau:605 `@within Server` restates the code [Server.WaitReady]",
                "src/init.luau:606 `@function WaitReady` restates the code [Server.WaitReady]",
                "src/init.luau:608 `@server` restates the realm of `Server` [Server.WaitReady]",
                "src/init.luau:610 `@param player` restates the code [Server.WaitReady]",
                "src/init.luau:611 `@param timeout` restates the code [Server.WaitReady]",
                "src/init.luau:612 `@return boolean` restates the code [Server.WaitReady]",
            ]
        );
        for d in &found {
            assert_eq!(d.level, Level::Allow);
            assert_eq!(
                d.fix,
                Some(Fix::replace_lines(FILE, d.line..=d.line, "")),
                "{d:?}"
            );
        }
    }

    #[test]
    fn a_doc_with_only_what_code_cannot_say_produces_nothing() {
        let model = package([
            container("Server", Kind::Namespace)
                .code(100)
                .realm(&[Realm::Server]),
            function("Server.WaitReady", &["player: Player", "timeout: number?"])
                .code(20)
                .returns("boolean")
                .realm(&[Realm::Server])
                .triple_dash(
                    17,
                    &[
                        "Yields until the player completes the handshake.",
                        "@yields",
                        "@tag Lifecycle",
                    ],
                ),
        ]);
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
    }

    #[test]
    fn a_description_keeps_the_tag_and_only_the_type_is_redundant() {
        let model = package([function("Net.Wait", &["timeout: number?"])
            .code(20)
            .returns("boolean")
            .doc(
                10,
                &[
                    "@param timeout? number -- seconds to wait",
                    "@return boolean -- whether it is ready",
                ],
            )]);
        let found = only(run(&model), Rule::RedundantTag);
        assert_eq!(
            lines_of(&found, Rule::RedundantTag),
            [
                "src/init.luau:11 the type of `@param timeout?` restates the code [Net.Wait]",
                "src/init.luau:12 the type of `@return` restates the code [Net.Wait]",
            ]
        );
        assert_eq!(
            found[0].help.as_deref(),
            Some("delete `number` and keep the description")
        );
        assert_eq!(
            found[0].fix,
            Some(Fix::replace_text(FILE, 11, "timeout? number", "timeout?"))
        );
        assert_eq!(
            (found[1].help.as_deref(), found[1].fix.as_ref()),
            (
                Some(
                    "Moonwave requires this type; delete `boolean` if Moonwave does not read \
                     these docs"
                ),
                None
            )
        );

        // The fixed `@param` parses back with its description, no type and no new problem.
        let fixed = Fix::replace_text(FILE, 2, "timeout? number", "timeout?")
            .apply("\n\t@param timeout? number -- seconds to wait\n")
            .expect("the fix applies");
        assert_eq!(fixed, "\n\t@param timeout? -- seconds to wait\n");
        let block = parse_block(&fixed);
        assert!(block.problems.is_empty(), "{:?}", block.problems);
        let param = block.params().next().expect("the @param tag");
        assert_eq!(
            (param.name, param.ty, param.desc),
            ("timeout?", None, Some("seconds to wait"))
        );

        // The same edit to `@return` or a field gives a doc Moonwave rejects.
        for typeless in ["@return -- whether it is ready", ".Ok -- whether it worked"] {
            let block = parse_block(&format!("\n\t{typeless}\n"));
            assert_eq!(block.problems.len(), 1, "{typeless}: {:?}", block.problems);
            assert_eq!(block.problems[0].kind, gloss_doc::ProblemKind::NotMoonwave);
        }
    }

    fn parse_block(text: &str) -> gloss_doc::DocBlock {
        gloss_doc::parse(&gloss_doc::RawComment {
            kind: gloss_doc::CommentKind::Block { level: 1 },
            text,
            first_line: 10,
        })
    }

    #[test]
    fn tags_that_say_more_than_the_code_are_kept() {
        let model = package([
            function("Net.A", &["x", "y: number"])
                .code(20)
                .returns("any")
                .doc(
                    10,
                    &[
                        "@param x number",              // the code has no type
                        "@param y string",              // a different type
                        "@param z number",              // not a parameter
                        "@param y -- the y coordinate", // a description only
                        "@return Connection",           // a different type
                    ],
                ),
            function("Net.B", &[])
                .code(40)
                .doc(30, &["@return boolean"]), // no annotation
        ]);
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
    }

    #[test]
    fn placing_tags_are_kept_when_they_place_the_doc() {
        let model = package([
            // Not directly above the code: `@within` and `@function` attach the doc.
            function("Server.Start", &[])
                .code(30)
                .doc(10, &["@within Server", "@function Start"])
                .detached(),
            // Only found through its doc block.
            function("Server.Flush", &[])
                .code(54)
                .not_public()
                .doc(50, &["@within Server", "@function Flush"]),
            // Declared by hand in docs.
            item("Value.Get", Kind::Method).declared_in_docs(70, &["@within Value", "@method Get"]),
        ]);
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
    }

    #[test]
    fn placing_tags_are_kept_above_another_declaration() {
        // The method's type is declared at line 41, far from its doc: the tags place the doc.
        let model = package([
            method("Signal:Destroy", &["self: Signal<T...>"])
                .code(41)
                .doc(
                    333,
                    &[
                        "@method Destroy",
                        "@within Signal",
                        "Detaches every handler.",
                    ],
                ),
            // A `--` hover line between the block and the declaration is fine.
            function("Server.Flush", &[])
                .code(55)
                .note(54, &["Flushes the queue."])
                .doc(50, &["@within Server", "@function Flush"]),
            // Anything else between them is not.
            function("Server.Stop", &[])
                .code(65)
                .doc(60, &["@within Server", "@function Stop"]),
            // A `---` summary is fine too.
            function("Server.Drain", &[])
                .code(75)
                .summary_comment(74, "Drains the queue.")
                .doc(70, &["@within Server", "@function Drain"]),
        ]);
        assert_eq!(
            findings(&model),
            [
                "src/init.luau:51 `@within Server` restates the code [Server.Flush]",
                "src/init.luau:52 `@function Flush` restates the code [Server.Flush]",
                "src/init.luau:71 `@within Server` restates the code [Server.Drain]",
                "src/init.luau:72 `@function Drain` restates the code [Server.Drain]",
            ]
        );
    }

    #[test]
    fn within_is_kept_for_a_dotted_name() {
        // Without `@within t`, `@prop Raw.F32` would place `F32` in a container `Raw`.
        let model = package([
            container("t", Kind::Namespace).code(1),
            item("t.Raw.F32", Kind::Property)
                .parent("t")
                .code(15)
                .ty("Codec<number>")
                .doc(
                    10,
                    &["@within t", "@prop Raw.F32 Codec<number>", "A float."],
                ),
            item("t.Raw", Kind::Property).parent("t").code(25).doc(
                20,
                &["@within t", "@prop Raw { F32: Codec<number> }", "Floats."],
            ),
        ]);
        assert_eq!(
            findings(&model),
            ["src/init.luau:21 `@within t` restates the code [t.Raw]"]
        );
    }

    #[test]
    fn placing_tags_must_match_the_code() {
        let model = package([
            function("Server.Start", &[])
                .code(24)
                .doc(20, &["@within Client", "@function Begin"]),
            function("Signal.new", &[])
                .code(38)
                .doc(35, &["@method new"]),
            method("Signal:Fire", &["value: any"])
                .code(48)
                .doc(45, &["@function Fire"]),
        ]);
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
    }

    #[test]
    fn methods_qualified_names_and_classes() {
        let model = package([
            container("Signal", Kind::Class)
                .code(4)
                .doc(0, &["@class Signal", "A signal."]),
            method("Signal:Fire", &["value: any"])
                .code(10)
                .doc(5, &["@method Fire", "@within Signal", "@param value any"]),
            method("Signal:Connect", &["self: any", "fn: () -> ()"])
                .code(19)
                .doc(15, &["@method Connect", "@param self any"]),
            function("Signal.new", &[])
                .code(28)
                .doc(25, &["@function Signal.new"]),
            container("Plain", Kind::Class)
                .code(41)
                .doc(38, &["@class Plain"]),
            function("Plain.make", &[]).code(42),
        ]);
        assert_eq!(
            findings(&model),
            [
                "src/init.luau:1 `@class Signal` restates the code [Signal]",
                "src/init.luau:6 `@method Fire` restates the code [Signal:Fire]",
                "src/init.luau:7 `@within Signal` restates the code [Signal:Fire]",
                "src/init.luau:8 `@param value` restates the code [Signal:Fire]",
                "src/init.luau:16 `@method Connect` restates the code [Signal:Connect]",
                "src/init.luau:17 `@param self` restates the code [Signal:Connect]",
                "src/init.luau:26 `@function Signal.new` restates the code [Signal.new]",
            ],
            "`@class Plain` stays: no member is declared with `:`"
        );
    }

    #[test]
    fn props_types_interfaces_and_fields() {
        let model = package([
            item("Net.Version", Kind::Property)
                .code(9)
                .ty("string")
                .doc(5, &["@prop Version string", "The version."]),
            item("Net.Count", Kind::Property)
                .code(18)
                .doc(15, &["@prop Count number"]),
            item("type Net.Map", Kind::Type)
                .code(28)
                .generics(&["K", "V"])
                .ty("{ [K]: V }")
                .doc(25, &["@type Map<K,V> {[K]: V}"]),
            item("type Net.ReadyInfo", Kind::Type)
                .code(48)
                .ty("{ read Player: Player, Ok: boolean, Reason: string? }")
                .doc(
                    40,
                    &[
                        "@interface ReadyInfo",
                        ".Player Player",
                        ".Ok boolean -- whether it worked",
                        ".Reason string",
                        ".Extra number",
                        "Sent when ready.",
                    ],
                ),
        ]);
        let found = only(run(&model), Rule::RedundantTag);
        assert_eq!(
            lines_of(&found, Rule::RedundantTag),
            [
                "src/init.luau:6 `@prop Version` restates the code [Net.Version]",
                "src/init.luau:26 `@type Map<K,V>` restates the code [Map]",
                "src/init.luau:41 `@interface ReadyInfo` restates the code [ReadyInfo]",
                "src/init.luau:42 `.Player` restates the code [ReadyInfo]",
                "src/init.luau:43 the type of `.Ok` restates the code [ReadyInfo]",
            ],
            "`@prop Count` gives a type the code lacks; `.Reason` and `.Extra` differ from the code"
        );
        assert_eq!(found[3].fix, Some(Fix::replace_lines(FILE, 42..=42, "")));
        assert_eq!(found[4].fix, None, "Moonwave requires a field's type");
    }

    #[test]
    fn type_names_need_the_same_generics() {
        let model = package([item("type Net.Map", Kind::Type)
            .code(28)
            .generics(&["K", "V"])
            .ty("{ [K]: V }")
            .doc(25, &["@type Map<V, K> { [K]: V }"])]);
        assert!(findings(&model).is_empty());
    }

    #[test]
    fn realms_are_redundant_only_when_they_match_the_container_exactly() {
        let model = package([
            container("Both", Kind::Namespace)
                .code(1)
                .realm(&[Realm::Server, Realm::Client]),
            function("Both.ServerOnly", &[])
                .code(10)
                .doc(5, &["@server"]),
            function("Both.Same", &[])
                .code(20)
                .doc(15, &["@client", "@server"]),
            container("Plain", Kind::Namespace).code(30),
            function("Plain.Server", &[]).code(40).doc(35, &["@server"]),
        ]);
        assert_eq!(
            findings(&model),
            [
                "src/init.luau:16 `@client` restates the realm of `Both` [Both.Same]",
                "src/init.luau:17 `@server` restates the realm of `Both` [Both.Same]",
            ]
        );
    }

    #[test]
    fn param_lines_are_only_deleted_when_no_other_tag_moves() {
        let model = package([
            // `@param value` goes to `b` by position; without `@param a`, it would go to `a`.
            function("Net.A", &["a: number", "b: number"])
                .code(20)
                .doc(10, &["@param a number", "@param value -- the b value"]),
            // Every tag names its parameter: deleting one moves nothing.
            function("Net.B", &["a: number", "b: number"])
                .code(40)
                .doc(30, &["@param a number", "@param b -- the b value"]),
            // `@param value` goes to `a` by position with or without `@param b`.
            function("Net.C", &["a: number", "b: number"])
                .code(60)
                .doc(50, &["@param b number", "@param value -- the a value"]),
        ]);
        let found = only(run(&model), Rule::RedundantTag);
        assert_eq!(
            lines_of(&found, Rule::RedundantTag),
            [
                "src/init.luau:11 `@param a` restates the code [Net.A]",
                "src/init.luau:31 `@param a` restates the code [Net.B]",
                "src/init.luau:51 `@param b` restates the code [Net.C]",
            ]
        );
        assert_eq!(found[0].fix, None, "`-- the b value` would move to `a`");
        assert_eq!(found[1].fix, Some(Fix::replace_lines(FILE, 31..=31, "")));
        assert_eq!(found[2].fix, Some(Fix::replace_lines(FILE, 51..=51, "")));
    }

    #[test]
    fn param_lines_stay_when_literals_filling_in_string_would_move() {
        // `@param mode` goes to `b` by position; without `@param a`, it would go to `a`.
        let model = package([function("Net.Pick", &["a: string", "b: string"])
            .code(20)
            .doc(10, &["@param a string", "@param mode \"x\" | \"y\""])]);
        let found = only(run(&model), Rule::RedundantTag);
        assert_eq!(
            lines_of(&found, Rule::RedundantTag),
            ["src/init.luau:11 `@param a` restates the code [Net.Pick]"]
        );
        assert_eq!(found[0].fix, None, "`\"x\" | \"y\"` would move to `a`");
    }

    #[test]
    fn realm_tags_on_types_and_containers_restate_nothing() {
        // Only members inherit their container's realm.
        let model = package([
            container("Server", Kind::Namespace)
                .code(1)
                .realm(&[Realm::Server]),
            item("type Server.Options", Kind::Type)
                .parent("Server")
                .code(10)
                .ty("{ Force: boolean }")
                .doc(5, &["@server", "Options."]),
            container("Server.Queue", Kind::Class)
                .code(20)
                .doc(15, &["@server", "A queue."]),
            function("Server.Flush", &[]).code(30).doc(25, &["@server"]),
        ]);
        assert_eq!(
            findings(&model),
            ["src/init.luau:26 `@server` restates the realm of `Server` [Server.Flush]"]
        );
    }

    #[test]
    fn an_entry_with_only_restated_tags_keeps_them() {
        let mut model = package([function("Net.A", &["x: number"])
            .code(20)
            .returns("boolean")
            .doc(10, &["@param x number", "@return boolean"])]);
        let doc = model.items.get_mut("Net.A").unwrap().doc.as_mut().unwrap();
        doc.form = gloss_model::DocForm::Entry;
        doc.file = "docs/api/Net.md".into();
        let found = only(run(&model), Rule::RedundantTag);
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|d| d.fix.is_none()), "{found:?}");
        assert!(found[0].help.as_deref().is_some_and(|help| help.contains("stub")));

        // With prose, the entry stays an entry.
        let mut model = package([function("Net.A", &["x: number"])
            .code(20)
            .returns("boolean")
            .doc(10, &["@param x number", "@return boolean", "", "Does A."])]);
        let doc = model.items.get_mut("Net.A").unwrap().doc.as_mut().unwrap();
        doc.form = gloss_model::DocForm::Entry;
        doc.file = "docs/api/Net.md".into();
        let found = only(run(&model), Rule::RedundantTag);
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|d| d.fix.is_some()), "{found:?}");
    }

    #[test]
    fn return_lines_are_only_deleted_when_no_later_tag_moves() {
        let model = package([
            function("Net.A", &[])
                .code(20)
                .returns("(boolean, string)")
                .doc(10, &["@return boolean", "@return string -- the reason"]),
            function("Net.B", &[])
                .code(40)
                .returns("(boolean, string)")
                .doc(30, &["@return (boolean, string)"]),
            function("Net.C", &[])
                .code(60)
                .returns("(boolean, string)")
                .doc(50, &["@return boolean", "@return number"]),
            function("Net.D", &[])
                .code(80)
                .returns("(boolean, ...string)")
                .doc(70, &["@return boolean"]),
            function("Net.E", &[])
                .code(100)
                .returns("(boolean, string)")
                .doc(
                    90,
                    &["@return (boolean, string) -- whether it worked, and why"],
                ),
        ]);
        let found = only(run(&model), Rule::RedundantTag);
        assert_eq!(
            lines_of(&found, Rule::RedundantTag),
            [
                "src/init.luau:11 `@return boolean` restates the code [Net.A]",
                "src/init.luau:12 the type of `@return` restates the code [Net.A]",
                "src/init.luau:31 `@return (boolean, string)` restates the code [Net.B]",
                "src/init.luau:51 `@return boolean` restates the code [Net.C]",
            ]
        );
        assert_eq!(
            found[0].fix, None,
            "deleting it would move `-- the reason` to the first value"
        );
        assert_eq!(found[1].fix, None, "Moonwave requires a `@return` type");
        assert_eq!(found[2].fix, Some(Fix::replace_lines(FILE, 31..=31, "")));
        assert_eq!(found[3].fix, None, "`@return number` stays and would move");
    }

    #[test]
    fn block_delimiter_lines_are_never_deleted() {
        let mut model = package([function("Net.A", &["x: number"])
            .code(20)
            .doc(10, &["@param x number"])]);
        let item = model.items.get_mut("Net.A").unwrap();
        let doc = item.doc.as_mut().unwrap();
        doc.end_line = 11; // `@param x number ]=]` on one line
        let found = only(run(&model), Rule::RedundantTag);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].fix, None);
    }

    #[test]
    fn tag_lines_stay_when_deleting_them_would_dedent_the_description() {
        let mut model = package([function("Net.A", &["x: number"])
            .code(20)
            .doc(10, &["@param x number"])]);
        let doc = model.items.get_mut("Net.A").unwrap().doc.as_mut().unwrap();
        // The tag sets the base indentation; without it, `Does A.` would lose its tab.
        doc.block = parse_block("\n@param x number\n\tDoes A.\n");
        assert!(doc.block.description_indented);
        let found = only(run(&model), Rule::RedundantTag);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].fix, None);
    }

    #[test]
    fn triple_dash_lines_can_always_be_deleted() {
        let model = package([function("Net.A", &["x: number"])
            .code(12)
            .triple_dash(10, &["@param x number", "Does A."])]);
        let found = only(run(&model), Rule::RedundantTag);
        assert_eq!(found[0].line, 10);
        assert_eq!(found[0].fix, Some(Fix::replace_lines(FILE, 10..=10, "")));
    }
}
