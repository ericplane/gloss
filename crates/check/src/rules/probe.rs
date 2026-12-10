//! `probe-mismatch`, `probe-imprecise`, `probe-param-name` and `probe-missing`: the docs
//! against the types the Luau type checker computes for each member. A model built without
//! type probes gives no findings.

use gloss_model::{Computed, DocCheck, Field, Item, PackageModel, TypePart, Verdict};

use super::{declaration_site, display, line, param_key, symbol};
use crate::{Diagnostic, Rule};

/// Real types longer than this are cut in help text.
const LONG: usize = 300;

pub(super) fn check(model: &PackageModel, item: &Item, out: &mut Vec<Diagnostic>) {
    if let Some(computed) = &item.computed {
        member(model, item, None, computed, out);
    }
    for field in &item.fields {
        if let Some(computed) = &field.computed {
            member(model, item, Some(field), computed, out);
        }
    }
}

/// The findings for one probed member: `item`, or its `field`.
fn member(model: &PackageModel, item: &Item, field: Option<&Field>, computed: &Computed, out: &mut Vec<Diagnostic>) {
    let (name, symbol) = match field {
        Some(field) => {
            let owner = symbol(model, item);
            (format!("{owner}.{}", field.name), format!("{owner}.{}", field.name))
        }
        None => (display(model, item), symbol(model, item)),
    };
    let Some((file, fallback)) = site(item, field) else {
        return;
    };
    let at = |part: Option<&TypePart>| -> u32 {
        if field.is_some() {
            return fallback;
        }
        let Some(doc) = &item.doc else {
            return fallback;
        };
        let tag = match part {
            Some(TypePart::Param(param)) => doc
                .block
                .params()
                .find(|tag| param_key(tag.name) == param_key(param))
                .map(|tag| tag.line),
            Some(TypePart::Return) => doc.block.returns().next().map(|tag| tag.line),
            None => None,
        };
        tag.map_or(doc.line, line)
    };

    if computed.missing {
        let exprs = exprs_of(computed);
        out.push(
            Diagnostic::new(
                Rule::ProbeMissing,
                file,
                at(None),
                format!("`{name}` is documented, but the type checker finds no such member{}", on(&exprs)),
            )
            .with_symbol(symbol.clone())
            .with_help("consumers get the type without it; add it to the type, or take it out of the docs"),
        );
        return;
    }
    let Some(check) = &computed.check else {
        return;
    };
    let where_ = on(&check.exprs);
    let real = real_type(computed, check);
    let rule = match check.verdict {
        verdict if verdict.is_mismatch() => Some(Rule::ProbeMismatch),
        Verdict::Imprecise => Some(Rule::ProbeImprecise),
        _ => None,
    };
    if let Some(rule) = rule {
        let what = if rule == Rule::ProbeMismatch {
            "does not match its real type"
        } else {
            "is documented more loosely than its real type"
        };
        let note = check.note.as_deref().map(|note| format!(": {note}")).unwrap_or_default();
        let mut diagnostic = Diagnostic::new(rule, file, at(check.part.as_ref()), format!("`{name}` {what}{where_}{note}"))
            .with_symbol(symbol.clone());
        if let Some(real) = real {
            diagnostic = diagnostic.with_help(format!("the type checker gives `{}`", cut(real)));
        }
        out.push(diagnostic);
    }
    for diff in &check.names {
        let part = TypePart::Param(diff.documented.clone());
        out.push(
            Diagnostic::new(
                Rule::ProbeParamName,
                file,
                at(Some(&part)),
                format!(
                    "`{name}` documents `{}`; the real type calls it `{}`{}",
                    diff.documented,
                    diff.real,
                    on(&diff.exprs)
                ),
            )
            .with_symbol(symbol.clone()),
        );
    }
}

/// Where findings go without a better tag: a field's line, else the doc comment or code.
fn site<'m>(item: &'m Item, field: Option<&Field>) -> Option<(&'m str, u32)> {
    let (file, line) = declaration_site(item)?;
    let line = match (field, &item.doc) {
        (Some(field), _) => field.line.unwrap_or(line),
        (None, Some(doc)) => return Some((&doc.file, doc.line)),
        (None, None) => line,
    };
    Some((file, line))
}

/// The expressions a member was probed with.
fn exprs_of(computed: &Computed) -> Vec<String> {
    match &computed.expr {
        Some(expr) => vec![expr.clone()],
        None => computed.variants.iter().map(|v| v.expr.clone()).collect(),
    }
}

/// Where the expressions reach the member from: ` on node.Essence and 2 more`, or nothing.
fn on(exprs: &[String]) -> String {
    let Some(first) = exprs.first() else {
        return String::new();
    };
    let first = root(first);
    match exprs.len() {
        1 => format!(" on `{first}`"),
        n => format!(" on `{first}` and {} more", n - 1),
    }
}

/// The expression a member is reached from: `node.Coins` for `node.Coins.Increment`.
fn root(expr: &str) -> &str {
    match expr.rsplit_once('.') {
        Some((root, name)) if !root.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') => root,
        _ => expr,
    }
}

/// The signature or type the verdict came from: its first variant's, else the member's.
fn real_type<'c>(computed: &'c Computed, check: &DocCheck) -> Option<&'c str> {
    let variant = check
        .exprs
        .first()
        .and_then(|expr| computed.variants.iter().find(|v| &v.expr == expr));
    match variant {
        Some(v) => v.signature.as_deref().or(v.ty.as_deref()),
        None => computed.signature.as_deref().or(computed.ty.as_deref()),
    }
}

fn cut(text: &str) -> String {
    if text.chars().count() <= LONG {
        return text.to_owned();
    }
    let kept: String = text.chars().take(LONG).collect();
    format!("{} …", kept.trim_end())
}

#[cfg(test)]
mod tests {
    use gloss_model::{Computed, ComputedVariant, DocCheck, NameDiff, PackageModel, TypePart, Verdict};

    use super::super::fixture::*;
    use super::super::run;
    use crate::{Level, Rule};

    fn set(model: &mut PackageModel, id: &str, computed: Computed) {
        model.items.get_mut(id).unwrap().computed = Some(computed);
    }

    fn probe_lines(model: &PackageModel) -> Vec<String> {
        let found = run(model);
        [Rule::ProbeMismatch, Rule::ProbeImprecise, Rule::ProbeParamName, Rule::ProbeMissing]
            .into_iter()
            .flat_map(|rule| lines_of(&found, rule))
            .collect()
    }

    #[test]
    fn verdicts_and_names_point_at_their_tags() {
        let mut model = package([
            function("Server.Flush", &["player: Player", "opts: { Force: boolean? }?"])
                .code(478)
                .doc(470, &["Flushes.", "@param player Player", "@param opts { Force: boolean? }?", "@return boolean"]),
            function("Value.Max", &[]).declared_in_docs(3132, &["@function Max", "@within Value", "@return number?"]),
            function("Client.GetServiceStatus", &[]).code(821).returns("string").doc(812, &["The status.", "@return string"]),
        ]);
        set(
            &mut model,
            "Server.Flush",
            Computed {
                ty: Some("(player: Player, options: { Force: boolean? }?) -> boolean".into()),
                signature: Some("Server.Flush(player: Player, options: { Force: boolean? }?): boolean".into()),
                expr: Some("Data.Server.Flush".into()),
                check: Some(DocCheck {
                    verdict: Verdict::Equivalent,
                    names: vec![NameDiff {
                        documented: "opts".into(),
                        real: "options".into(),
                        exprs: Vec::new(),
                    }],
                    ..DocCheck::default()
                }),
                ..Computed::default()
            },
        );
        let wrong = DocCheck {
            verdict: Verdict::DocsWrong,
            note: Some("the real type does not fit the shown one: Expected the return type to be `number?`, but got `string`".into()),
            part: Some(TypePart::Return),
            ..DocCheck::default()
        };
        set(
            &mut model,
            "Value.Max",
            Computed {
                variants: vec![
                    ComputedVariant {
                        expr: "node.Coins.Max".into(),
                        ty: Some("() -> number?".into()),
                        signature: Some("Value.Max(): number?".into()),
                        check: Some(DocCheck::default()),
                        ..ComputedVariant::default()
                    },
                    ComputedVariant {
                        expr: "node.Essence.Max".into(),
                        ty: Some("() -> string".into()),
                        signature: Some("Value.Max(): string".into()),
                        check: Some(wrong.clone()),
                        ..ComputedVariant::default()
                    },
                ],
                check: Some(DocCheck {
                    exprs: vec!["node.Essence.Max".into()],
                    ..wrong
                }),
                ..Computed::default()
            },
        );
        set(
            &mut model,
            "Client.GetServiceStatus",
            Computed {
                ty: Some("() -> \"Degraded\" | \"Healthy\"".into()),
                signature: Some("Client.GetServiceStatus(): \"Degraded\" | \"Healthy\"".into()),
                expr: Some("Data.Client.GetServiceStatus".into()),
                check: Some(DocCheck {
                    verdict: Verdict::Imprecise,
                    note: Some("the shown type does not fit the real one: Expected the return type to be `\"Degraded\" | \"Healthy\"`, but got `string`".into()),
                    part: Some(TypePart::Return),
                    ..DocCheck::default()
                }),
                ..Computed::default()
            },
        );
        assert_eq!(
            probe_lines(&model),
            [
                "src/init.luau:3135 `Value.Max` does not match its real type on `node.Essence`: the real type does not fit the shown one: \
                 Expected the return type to be `number?`, but got `string` [Value.Max]",
                "src/init.luau:814 `Client.GetServiceStatus` is documented more loosely than its real type: the shown type does not fit \
                 the real one: Expected the return type to be `\"Degraded\" | \"Healthy\"`, but got `string` [Client.GetServiceStatus]",
                "src/init.luau:473 `Server.Flush` documents `opts`; the real type calls it `options` [Server.Flush]",
            ]
        );
        let found = run(&model);
        let mismatch = only(found.clone(), Rule::ProbeMismatch);
        assert_eq!(mismatch[0].level, Level::Warn);
        assert_eq!(mismatch[0].help.as_deref(), Some("the type checker gives `Value.Max(): string`"));
        assert_eq!(only(found.clone(), Rule::ProbeImprecise)[0].level, Level::Allow);
        assert_eq!(only(found, Rule::ProbeParamName)[0].level, Level::Warn);
    }

    #[test]
    fn missing_members_and_fields() {
        let mut model = package([
            method("Signal:DisconnectAll", &["self: any"]).code(324).doc(309, &["Disconnects every handler."]),
            item("type Net.ListenerArgs", gloss_model::Kind::Type).code(40).field("Destroy", 44, None),
            function("Value.Has", &[]).declared_in_docs(3354, &["@function Has", "@within Value", "@param value T", "@return boolean"]),
            function("Value.Get", &[]).declared_in_docs(2922, &["@function Get", "@within Value", "@return T"]),
        ]);
        set(
            &mut model,
            "Signal:DisconnectAll",
            Computed {
                missing: true,
                expr: Some("Scribe.OnIssue.DisconnectAll".into()),
                ..Computed::default()
            },
        );
        model.items.get_mut("type Net.ListenerArgs").unwrap().fields[0].computed = Some(Computed {
            ty: Some("(self: Listener) -> ()".into()),
            expr: Some("Bundle.Server.Move.Destroy".into()),
            check: Some(DocCheck {
                verdict: Verdict::Unrelated,
                note: Some("the types differ".into()),
                ..DocCheck::default()
            }),
            ..Computed::default()
        });
        // `Value.Get` could not be checked, so it gives no finding.
        set(
            &mut model,
            "Value.Has",
            Computed {
                check: Some(DocCheck {
                    verdict: Verdict::Imprecise,
                    names: vec![NameDiff {
                        documented: "value".into(),
                        real: "name".into(),
                        exprs: vec!["node.Settings.Has".into()],
                    }],
                    exprs: vec!["node.RecentRuns.Has".into(), "node.Unlocked.Has".into(), "node.Friends.Has".into()],
                    ..DocCheck::default()
                }),
                ..Computed::default()
            },
        );
        set(
            &mut model,
            "Value.Get",
            Computed {
                check: Some(DocCheck {
                    verdict: Verdict::Unchecked,
                    note: Some("`Value` is the class `Value`, which has 12 probe roots".into()),
                    ..DocCheck::default()
                }),
                ..Computed::default()
            },
        );
        assert_eq!(
            probe_lines(&model),
            [
                "src/init.luau:44 `ListenerArgs.Destroy` does not match its real type: the types differ [ListenerArgs.Destroy]",
                "src/init.luau:3354 `Value.Has` is documented more loosely than its real type on `node.RecentRuns` and 2 more [Value.Has]",
                "src/init.luau:3357 `Value.Has` documents `value`; the real type calls it `name` on `node.Settings` [Value.Has]",
                // A method declared with `.` and `self` keeps its `.`.
                "src/init.luau:309 `Signal.DisconnectAll` is documented, but the type checker finds no such member on \
                 `Scribe.OnIssue` [Signal:DisconnectAll]",
            ]
        );
        assert!(probe_lines(&package([function("Net.Plain", &[]).code(3)])).is_empty());
    }
}
