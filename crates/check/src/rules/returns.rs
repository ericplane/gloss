//! `return-mismatch`: the `@return` tags disagree with the code's return annotation.
//! Types are compared loosely: a doc may name a type another way, or fill in the code's `any`.

use std::collections::BTreeMap;

use gloss_doc::ReturnRef;
use gloss_model::{Item, Kind, PackageModel};

use gloss_model::types::{
    agrees_with_aliases, is_variadic, return_values, same_type, split_tuple, type_name,
    without_value_name,
};
use super::{display, line, parent, symbol};
use crate::{Diagnostic, Rule};

/// One documented return value: the tag it is on, and its type if it has one.
pub(super) struct Slot<'d> {
    pub(super) tag: usize,
    pub(super) ty: Option<&'d str>,
}

/// The documented values: one per tag, except that a sole `@return (A, B)` is two.
pub(super) fn slots<'d>(tags: &[ReturnRef<'d>]) -> Vec<Slot<'d>> {
    if let [only] = tags
        && let Some(values) = only.ty.and_then(split_tuple)
    {
        return values
            .into_iter()
            .map(|ty| Slot {
                tag: 0,
                ty: Some(ty),
            })
            .collect();
    }
    tags.iter()
        .enumerate()
        .map(|(tag, ret)| Slot { tag, ty: ret.ty })
        .collect()
}

pub(super) fn check(model: &PackageModel, item: &Item, out: &mut Vec<Diagnostic>) {
    let (Some(doc), Some(code)) = (&item.doc, &item.code) else {
        return;
    };
    let Some(annotation) = code.returns.as_deref().filter(|_| item.kind.is_callable()) else {
        return;
    };
    let tags: Vec<ReturnRef> = doc.block.returns().collect();
    if tags.is_empty() {
        return;
    }
    let values = return_values(annotation);
    let slots = slots(&tags);
    let name = display(model, item);
    let variadic = values.iter().any(|value| is_variadic(value))
        || slots.iter().any(|slot| slot.ty.is_some_and(is_variadic));

    if slots.len() != values.len() {
        if variadic {
            // Only the values before the first variadic one line up.
        } else {
            let at = if slots.len() > values.len() {
                tags[slots[values.len()].tag].line
            } else {
                tags[tags.len() - 1].line
            };
            let message = format!(
                "`{name}` documents {}; the code returns {}",
                count(slots.len()),
                match values.len() {
                    0 => "none".to_owned(),
                    n => n.to_string(),
                }
            );
            out.push(
                Diagnostic::new(Rule::ReturnMismatch, &doc.file, line(at), message)
                    .with_symbol(symbol(model, item))
                    .with_help(format!("the code's return type is `{}`", annotation.trim())),
            );
            return;
        }
    }

    let names = class_names(model, item);
    let aliases = model.type_aliases();
    // The values as the signature shows them, such as `BudgetSnapshot` for `Budget.Snapshot`.
    let shown: Vec<Option<&str>> = item
        .signature
        .as_ref()
        .filter(|signature| signature.returns.len() == values.len())
        .map(|signature| signature.returns.iter().map(|r| r.ty.as_deref()).collect())
        .unwrap_or_default();
    for (index, (slot, value)) in slots.iter().zip(&values).enumerate() {
        let Some(ty) = slot.ty else {
            continue;
        };
        if is_variadic(ty) || is_variadic(value) {
            break;
        }
        let documented = without_value_name(ty);
        let agreed = same_type(ty, value)
            || agrees_with_aliases(documented, value, &names, &aliases)
            || shown
                .get(index)
                .copied()
                .flatten()
                .is_some_and(|shown| agrees_with_aliases(documented, shown, &names, &aliases));
        if agreed {
            continue;
        }
        let message = if values.len() == 1 {
            format!("`{name}` documents return type `{ty}`; the code returns `{value}`")
        } else {
            format!(
                "`{name}` documents return type `{ty}` for value {}; the code has `{value}`",
                index + 1
            )
        };
        out.push(
            Diagnostic::new(
                Rule::ReturnMismatch,
                &doc.file,
                line(tags[slot.tag].line),
                message,
            )
            .with_symbol(symbol(model, item)),
        );
    }
}

/// Names that stand for a class in return types, mapped to its name: the type each class is
/// made from and, in a method, the type of an explicit `self`.
fn class_names<'m>(model: &'m PackageModel, item: &'m Item) -> BTreeMap<&'m str, &'m str> {
    let mut names = BTreeMap::new();
    for (class, ty) in &model.class_types {
        names.insert(last_segment(ty), last_segment(class));
    }
    let class = parent(model, item).filter(|parent| parent.kind == Kind::Class);
    let self_type = item
        .code
        .as_ref()
        .and_then(|code| code.params.first())
        .filter(|param| param.name == "self")
        .and_then(|param| param.ty.as_deref())
        .and_then(type_name);
    if let (Some(class), Some(self_type)) = (class, self_type) {
        let to = names
            .get(class.name.as_str())
            .copied()
            .unwrap_or(&class.name);
        names.insert(self_type, to);
    }
    names
}

/// The name an ID ends with: `BigValue` for `type Scribe.BigValue`.
fn last_segment(id: &str) -> &str {
    let path = id.strip_prefix("type ").unwrap_or(id);
    path.rfind(['.', ':']).map_or(path, |at| &path[at + 1..])
}

fn count(n: usize) -> String {
    match n {
        0 => "no return values".to_owned(),
        1 => "1 return value".to_owned(),
        n => format!("{n} return values"),
    }
}

#[cfg(test)]
mod tests {
    use gloss_model::{Kind, Return, Signature};

    use super::super::fixture::*;
    use super::super::run;
    use crate::{Level, Rule};

    fn findings(model: &gloss_model::PackageModel) -> Vec<String> {
        lines_of(&run(model), Rule::ReturnMismatch)
    }

    #[test]
    fn a_wrong_type_is_reported_at_its_tag() {
        // No type says what `ProductState` is.
        let model = package([
            function("Client.GetProductState", &["name: string"])
                .code(1640)
                .returns("string")
                .doc(
                    1630,
                    &["@param name string", "@return ProductState"],
                ),
        ]);
        let found = only(run(&model), Rule::ReturnMismatch);
        assert_eq!(
            lines_of(&found, Rule::ReturnMismatch),
            [
                "src/init.luau:1632 `Client.GetProductState` documents return type `ProductState`; the code returns `string` [Client.GetProductState]"
            ]
        );
        assert_eq!(found[0].level, Level::Warn);
        assert_eq!(
            (found[0].help.as_ref(), found[0].fix.as_ref()),
            (None, None)
        );
    }

    #[test]
    fn the_doc_gives_what_the_code_leaves_any() {
        let model = package([
            method("Signal:Connect", &["self: any", "fn: (...any) -> ()"])
                .code(164)
                .returns("any")
                .doc(
                    144,
                    &[
                        "@method Connect",
                        "@within Signal",
                        "@param fn (...any) -> ()",
                        "@return Connection",
                    ],
                ),
            function("Client.GetLeaderboard", &["name: string", "limit: number?"])
                .code(770)
                .returns("{ any }")
                .doc(760, &["@param name string", "@return { LeaderboardEntry }"]),
            function("Client.GetSaveInfo", &[])
                .code(1758)
                .returns("{ [string]: any }")
                .doc(1750, &["@return SaveInfo"]),
        ]);
        assert_eq!(findings(&model), Vec::<String>::new());
    }

    #[test]
    fn matching_returns_produce_nothing() {
        let model = package([
            // The doc drops the `Types.` qualifier.
            function("Client.WaitReady", &["timeout: number?"])
                .code(948)
                .returns("(boolean, Types.WaitReadyFailure?)")
                .doc(
                    934,
                    &[
                        "@param timeout number?",
                        "@return boolean",
                        "@return WaitReadyFailure?",
                    ],
                ),
            function("Net.A", &[])
                .code(10)
                .returns("{ string }")
                .doc(5, &["@return {string}"]),
            function("Net.B", &[])
                .code(20)
                .returns("(boolean, string)")
                .doc(15, &["@return (boolean,string)"]),
            function("Net.C", &[])
                .code(30)
                .returns("string?")
                .doc(25, &["@return string | nil"]),
            function("Net.D", &[])
                .code(40)
                .returns("(Player)")
                .doc(35, &["@return -- the player"]),
            function("Net.E", &[])
                .code(50)
                .returns("() -> ()")
                .doc(45, &["@return (() -> ())"]),
        ]);
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
    }

    #[test]
    fn each_value_of_a_tuple_is_compared() {
        let model = package([function("Net.Get", &[])
            .code(20)
            .returns("(boolean, number)")
            .doc(10, &["@return boolean", "@return string -- the name"])]);
        assert_eq!(
            findings(&model),
            [
                "src/init.luau:12 `Net.Get` documents return type `string` for value 2; the code has `number` [Net.Get]"
            ]
        );
    }

    #[test]
    fn counts_that_differ_are_reported_once() {
        let more = package([function("Net.Get", &[])
            .code(20)
            .returns("boolean")
            .doc(10, &["@return string", "@return number"])]);
        let found = only(run(&more), Rule::ReturnMismatch);
        assert_eq!(
            lines_of(&found, Rule::ReturnMismatch),
            ["src/init.luau:12 `Net.Get` documents 2 return values; the code returns 1 [Net.Get]"],
            "at the first extra tag, and no type comparison"
        );
        assert_eq!(
            found[0].help.as_deref(),
            Some("the code's return type is `boolean`")
        );

        let fewer = package([function("Net.Get", &[])
            .code(20)
            .returns("(boolean, string?)")
            .doc(10, &["@return boolean"])]);
        assert_eq!(
            findings(&fewer),
            ["src/init.luau:11 `Net.Get` documents 1 return value; the code returns 2 [Net.Get]"]
        );

        let none = package([function("Net.Start", &[])
            .code(20)
            .returns("()")
            .doc(10, &["@return boolean"])]);
        assert_eq!(
            findings(&none),
            [
                "src/init.luau:11 `Net.Start` documents 1 return value; the code returns none [Net.Start]"
            ]
        );
    }

    #[test]
    fn variadic_values_turn_off_the_count() {
        let model = package([
            function("Net.A", &[])
                .code(10)
                .returns("(boolean, ...string)")
                .doc(5, &["@return boolean", "@return string", "@return string"]),
            function("Net.B", &[])
                .code(20)
                .returns("T...")
                .doc(15, &["@return number"]),
            function("Net.C", &[])
                .code(30)
                .returns("(number, string)")
                .doc(25, &["@return ...any"]),
        ]);
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
        let prefix = package([function("Net.D", &[])
            .code(10)
            .returns("(boolean, ...string)")
            .doc(5, &["@return number"])]);
        assert_eq!(
            findings(&prefix),
            [
                "src/init.luau:6 `Net.D` documents return type `number` for value 1; the code has `boolean` [Net.D]"
            ],
            "the values before the variadic one are still compared"
        );
    }

    #[test]
    fn nothing_to_compare_produces_nothing() {
        let model = package([
            function("Net.NoAnnotation", &[])
                .code(10)
                .doc(5, &["@return boolean"]),
            function("Net.NoTags", &[])
                .code(20)
                .returns("boolean")
                .doc(15, &["Does things."]),
            item("Net.Prop", Kind::Property)
                .code(30)
                .returns("boolean")
                .doc(25, &["@return string"]),
            item("Net.Hand", Kind::Function)
                .declared_in_docs(40, &["@within Net", "@function Hand", "@return string"]),
        ]);
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
    }

    #[test]
    fn names_on_documented_values_are_not_types() {
        let model = package([
            function("Server.OnCooldown", &["player: Player", "key: string"])
                .code(20)
                .returns("(boolean, number)")
                .doc(10, &["@return (onCooldown: boolean, remaining: number)"]),
            function("Server.Peek", &[])
                .code(40)
                .returns("(boolean, number)")
                .doc(
                    30,
                    &["@return onCooldown: boolean", "@return remaining: string"],
                ),
        ]);
        assert_eq!(
            findings(&model),
            [
                "src/init.luau:32 `Server.Peek` documents return type `remaining: string` for value 2; the code has `number` [Server.Peek]"
            ]
        );
    }

    #[test]
    fn docs_may_write_table_and_leave_out_generic_arguments() {
        let model = package([
            function("Client.PromptPurchase", &["name: string"])
                .code(20)
                .returns("(boolean, string?, {}?)")
                .doc(
                    10,
                    &["@return boolean", "@return string?", "@return table?"],
                ),
            function("Client.GetPurchases", &[])
                .code(40)
                .returns("{ { [string]: any } }")
                .doc(30, &["@return { table }"]),
            function("Net.new", &[])
                .code(60)
                .returns("Bundle<T, S>")
                .doc(50, &["@return Bundle"]),
            function("Net.Maybe", &[])
                .code(80)
                .returns("{ T }?")
                .doc(70, &["@return table"]),
            function("Net.Wrong", &[])
                .code(100)
                .returns("Bundle<T>")
                .doc(90, &["@return Bundle<string>"]),
        ]);
        assert_eq!(
            findings(&model),
            [
                "src/init.luau:71 `Net.Maybe` documents return type `table`; the code returns `{ T }?` [Net.Maybe]",
                "src/init.luau:91 `Net.Wrong` documents return type `Bundle<string>`; the code returns `Bundle<T>` [Net.Wrong]",
            ]
        );
    }

    #[test]
    fn a_class_and_the_type_behind_it_are_the_same_return_type() {
        let mut model = package([
            container("BigValue", Kind::Class).code(1),
            method("BigValue:Add", &["self: Big", "other: Big | number"])
                .code(20)
                .returns("Big")
                .doc(10, &["@return BigValue"]),
            method("BigValue:Negate", &["self: BigMath.Big"])
                .code(40)
                .returns("BigMath.Big?")
                .doc(30, &["@return BigValue?"]),
            container("Signal", Kind::Class).code(50),
            method("Signal:Connect", &["fn: () -> ()"])
                .code(70)
                .returns("SignalImpl")
                .doc(60, &["@return Signal"]),
        ]);
        model
            .class_types
            .insert("Signal".into(), "type Net.SignalImpl".into());
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
    }

    #[test]
    fn a_class_does_not_stand_for_other_types() {
        let model = package([
            container("BigValue", Kind::Class).code(1),
            method("BigValue:Clone", &["self: any"])
                .code(20)
                .returns("any")
                .doc(10, &["@return BigValue"]),
            method("BigValue:Small", &["self: Big"])
                .code(40)
                .returns("Small")
                .doc(30, &["@return BigValue"]),
            container("Maths", Kind::Namespace).code(50),
            function("Maths.Make", &["self: Big"])
                .code(70)
                .returns("Big")
                .doc(60, &["@return BigValue"]),
        ]);
        assert_eq!(
            findings(&model),
            [
                "src/init.luau:31 `BigValue.Small` documents return type `BigValue`; the code returns `Small` [BigValue:Small]",
                "src/init.luau:61 `Maths.Make` documents return type `BigValue`; the code returns `Big` [Maths.Make]",
            ],
            "`Small` is not `self`'s type, and `Maths` is not a class; `Clone`'s `any` is the doc's \
             to fill in"
        );
    }

    #[test]
    fn type_aliases_stand_for_their_types() {
        let model = package([
            item("type Net.PassTrial", Kind::Type)
                .code(1)
                .ty("{ EndsAt: number? }"),
            item("type Net.Status", Kind::Type)
                .code(2)
                .ty(r#""Healthy" | "Degraded" | "Outage""#),
            item("type Net.Percentiles", Kind::Type)
                .code(3)
                .ty("{ P50: number, P99: number }"),
            item("type Net.Timed", Kind::Type)
                .code(4)
                .generics(&["T"])
                .ty("T & { At: number }"),
            function("Client.GetTrial", &["name: string"])
                .code(20)
                .returns("{ EndsAt: number? }?")
                .doc(10, &["@param name string", "@return PassTrial?"]),
            function("Net.GetStatus", &[])
                .code(40)
                .returns("Status")
                .doc(30, &[r#"@return "Healthy" | "Degraded" | "Outage""#]),
            function("Net.GetPercentiles", &[])
                .code(60)
                .returns("{ [string]: Metrics.Percentiles }")
                .doc(
                    50,
                    &["@return { [string]: { P50: number, P99: number } }"],
                ),
            function("Net.Timed", &["value: T"])
                .code(80)
                .returns("Timed<T>")
                .doc(70, &["@param value T", "@return T"]),
            function("Net.Wrong", &[])
                .code(100)
                .returns("Status")
                .doc(90, &["@return string"]),
        ]);
        assert_eq!(
            findings(&model),
            [
                "src/init.luau:72 `Net.Timed` documents return type `T`; the code returns `Timed<T>` [Net.Timed]",
                "src/init.luau:91 `Net.Wrong` documents return type `string`; the code returns `Status` [Net.Wrong]",
            ],
            "generic aliases are not expanded, and a union of strings is not `string`"
        );
    }

    #[test]
    fn the_name_the_signature_shows_agrees() {
        let mut model = package([
            function("Net.GetBudgetSnapshot", &[])
                .code(20)
                .returns("Budget.Snapshot")
                .doc(10, &["@return BudgetSnapshot"]),
            function("Net.GetOther", &[])
                .code(40)
                .returns("Budget.Snapshot")
                .doc(30, &["@return BudgetSnapshot"]),
        ]);
        model.items.get_mut("Net.GetBudgetSnapshot").unwrap().signature = Some(Signature {
            text: "Net.GetBudgetSnapshot(): BudgetSnapshot".into(),
            returns: vec![Return {
                ty: Some("BudgetSnapshot".into()),
                desc: None,
            }],
            ..Signature::default()
        });
        assert_eq!(
            findings(&model),
            [
                "src/init.luau:31 `Net.GetOther` documents return type `BudgetSnapshot`; the code returns `Budget.Snapshot` [Net.GetOther]"
            ],
            "only where the signature shows the docs' name"
        );
    }

    #[test]
    fn string_literals_fill_in_the_codes_string() {
        let model = package([
            item("type Net.ProductState", Kind::Type)
                .code(1)
                .ty(r#""purchasable" | "owned" | "not-loaded""#),
            function("Client.GetProductState", &["name: string"])
                .code(20)
                .returns("string")
                .doc(10, &["@param name string", "@return ProductState"]),
            function("Client.GetServiceStatus", &[])
                .code(40)
                .returns("string")
                .doc(30, &[r#"@return "Healthy" | "Degraded" | "Outage""#]),
            function("Client.GetCount", &[])
                .code(60)
                .returns("number")
                .doc(50, &["@return ProductState"]),
        ]);
        assert_eq!(
            findings(&model),
            [
                "src/init.luau:51 `Client.GetCount` documents return type `ProductState`; the code returns `number` [Client.GetCount]"
            ]
        );
    }
}
