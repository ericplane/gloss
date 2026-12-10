//! `param-mismatch`: a `@param` tag names something the function does not take. Such a name
//! pairs by position with an undocumented parameter as a rename, or gets a did-you-mean.

use std::collections::BTreeMap;

use gloss_doc::ParamRef;
use gloss_model::{Item, Kind, PackageModel};

use super::{code_says_method, display, known_params, line, param_key, symbol};
use crate::{Diagnostic, Fix, Rule, suggest};

pub(super) fn check(model: &PackageModel, item: &Item, out: &mut Vec<Diagnostic>) {
    let (Some(doc), Some(params)) = (&item.doc, known_params(item)) else {
        return;
    };
    if !item.kind.is_callable() {
        return;
    }
    let has_self = code_says_method(item) || item.kind == Kind::Method;
    let documented: Vec<ParamRef> = doc
        .block
        .params()
        .filter(|param| !(has_self && param_key(param.name) == "self"))
        .collect();
    if documented.is_empty() {
        return;
    }
    let names: Vec<&str> = params.iter().map(|param| param.name.as_str()).collect();

    // Where each documented name is in the code, and which parameters are documented.
    let exact: Vec<Option<usize>> = documented
        .iter()
        .map(|param| names.iter().position(|name| *name == param_key(param.name)))
        .collect();
    let mut taken = vec![false; names.len()];
    for &index in exact.iter().flatten() {
        taken[index] = true;
    }
    let mut renames = pair_by_position(&exact, &taken);
    // A name that is plainly a typo of another parameter is not a rename of this one.
    renames.retain(|&index, &mut target| {
        suggest(param_key(documented[index].name), &names)
            .is_none_or(|guess| guess == names[target])
    });
    for &target in renames.values() {
        taken[target] = true;
    }

    // For the names left over: the guess, and whether it is the only plausible, free target.
    let guesses: Vec<Option<(String, bool)>> = documented
        .iter()
        .enumerate()
        .map(|(index, param)| {
            if exact[index].is_some() || renames.contains_key(&index) {
                return None;
            }
            let key = param_key(param.name);
            let guess = suggest(key, &names)?;
            let free = names
                .iter()
                .zip(&taken)
                .any(|(name, taken)| *name == guess && !taken);
            let others = names.iter().filter(|name| **name != guess);
            let unique = free && suggest(key, others).is_none();
            Some((guess, unique))
        })
        .collect();
    // How many tags would be renamed to each guess.
    let mut wanted: BTreeMap<&str, usize> = BTreeMap::new();
    for (guess, unique) in guesses.iter().flatten() {
        if *unique {
            *wanted.entry(guess.as_str()).or_default() += 1;
        }
    }

    let name = display(model, item);
    for (index, param) in documented.iter().enumerate() {
        if exact[index].is_some() {
            continue;
        }
        let key = param_key(param.name);
        let at = line(param.line);
        let diagnostic = if let Some(&target) = renames.get(&index) {
            let target = names[target];
            Diagnostic::new(
                Rule::ParamMismatch,
                &doc.file,
                at,
                format!("`{name}` documents `{key}`; the parameter is `{target}`"),
            )
            .with_fix(rename(&doc.file, at, param.name, target))
        } else {
            let mut diagnostic = Diagnostic::new(
                Rule::ParamMismatch,
                &doc.file,
                at,
                format!("`{name}` documents `{key}`, which is not a parameter"),
            );
            match &guesses[index] {
                Some((guess, unique)) => {
                    diagnostic = diagnostic.with_help(format!("did you mean `{guess}`?"));
                    if *unique && wanted.get(guess.as_str()) == Some(&1) {
                        // A guess from the spelling: a person confirms it.
                        diagnostic = diagnostic.with_fix(rename(&doc.file, at, param.name, guess).suggested());
                    }
                }
                None if names.is_empty() => {
                    diagnostic = diagnostic.with_help(format!("`{name}` takes no parameters"));
                }
                None => {}
            }
            diagnostic
        };
        out.push(diagnostic.with_symbol(symbol(model, item)));
    }
}

/// Pairs the unmatched documented names between two exact matches with the undocumented
/// parameters between the same two, when the counts agree. Maps documented to code index.
fn pair_by_position(exact: &[Option<usize>], is_documented: &[bool]) -> BTreeMap<usize, usize> {
    let mut pairs = BTreeMap::new();
    let mut start = 0;
    while start < exact.len() {
        if exact[start].is_some() {
            start += 1;
            continue;
        }
        let end = (start..exact.len())
            .find(|&index| exact[index].is_some())
            .unwrap_or(exact.len());
        let low = exact[..start].iter().rev().find_map(|&at| at);
        let high = exact[end..]
            .iter()
            .find_map(|&at| at)
            .unwrap_or(is_documented.len());
        let from = low.map_or(0, |low| low + 1);
        if from <= high {
            let open: Vec<usize> = (from..high).filter(|&at| !is_documented[at]).collect();
            if open.len() == end - start {
                pairs.extend((start..end).zip(open));
            }
        }
        start = end;
    }
    pairs
}

/// Renames the parameter in a `@param` tag, keeping its optional marker.
fn rename(file: &str, line: u32, written: &str, to: &str) -> Fix {
    let marker = if written.ends_with('?') && !to.ends_with('?') {
        "?"
    } else {
        ""
    };
    Fix::replace_text(
        file,
        line,
        format!("@param {written}"),
        format!("@param {to}{marker}"),
    )
}

#[cfg(test)]
mod tests {
    use gloss_model::Kind;

    use super::super::fixture::*;
    use super::super::run;
    use crate::{Fix, Level, Rule};

    fn findings(model: &gloss_model::PackageModel) -> Vec<String> {
        lines_of(&run(model), Rule::ParamMismatch)
    }

    #[test]
    fn a_renamed_parameter_is_reported_at_its_tag_with_a_fix() {
        let model = package([
            method("Signal:Connect", &["self: any", "fn: (...any) -> ()"])
                .code(164)
                .returns("any")
                .doc(
                    144,
                    &[
                        "@method Connect",
                        "@within Signal",
                        "@param handler (...any) -> ()",
                        "@return Connection",
                        "Runs `handler` on every fire.",
                    ],
                ),
        ]);
        let found = only(run(&model), Rule::ParamMismatch);
        assert_eq!(
            lines_of(&found, Rule::ParamMismatch),
            [
                "src/init.luau:147 `Signal.Connect` documents `handler`; the parameter is `fn` [Signal:Connect]"
            ]
        );
        assert_eq!(found[0].level, Level::Warn);
        assert_eq!(found[0].help, None);
        let fix = found[0].fix.clone().unwrap();
        assert_eq!(
            fix,
            Fix::replace_text(FILE, 147, "@param handler", "@param fn")
        );
        let source =
            "--[=[\n\t@method Connect\n\t@within Signal\n\t@param handler (...any) -> ()\n";
        let shifted = Fix {
            range: crate::FixRange::Text {
                line: 4,
                find: "@param handler".into(),
            },
            ..fix
        };
        assert_eq!(
            shifted.apply(source).as_deref(),
            Some("--[=[\n\t@method Connect\n\t@within Signal\n\t@param fn (...any) -> ()\n")
        );
    }

    #[test]
    fn a_correct_doc_produces_nothing() {
        let model = package([
            function("Server.WaitReady", &["player: Player", "timeout: number?"])
                .code(617)
                .doc(
                    604,
                    &["@param player Player", "@param timeout? number", "Waits."],
                ),
            method("Signal:Fire", &["...: any"])
                .code(20)
                .doc(10, &["@param ... any", "Fires."]),
            method("Signal:Once", &["fn: () -> ()"])
                .code(30)
                .doc(25, &["@param self Signal", "@param fn () -> ()"]),
            function("Net.Log", &["...: any"])
                .code(40)
                .doc(35, &["@param ...args any"]),
        ]);
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
    }

    #[test]
    fn undocumented_parameters_are_fine() {
        let model =
            package([
                function("Server.WaitReady", &["player: Player", "timeout: number?"])
                    .code(20)
                    .doc(10, &["@param timeout -- seconds to wait"]),
            ]);
        assert!(findings(&model).is_empty());
    }

    #[test]
    fn positions_between_anchors_pair_up() {
        let model = package([function("Net.F", &["a", "b", "c"])
            .code(20)
            .doc(10, &["@param x", "@param b", "@param y"])]);
        assert_eq!(
            findings(&model),
            [
                "src/init.luau:11 `Net.F` documents `x`; the parameter is `a` [Net.F]",
                "src/init.luau:13 `Net.F` documents `y`; the parameter is `c` [Net.F]",
            ]
        );
    }

    #[test]
    fn a_typo_without_a_clear_position_gets_a_suggestion_and_a_fix() {
        let model =
            package([
                function("Server.WaitReady", &["player: Player", "timeout: number?"])
                    .code(20)
                    .doc(10, &["@param timout? number"]),
            ]);
        let found = only(run(&model), Rule::ParamMismatch);
        assert_eq!(
            lines_of(&found, Rule::ParamMismatch),
            [
                "src/init.luau:11 `Server.WaitReady` documents `timout`, which is not a parameter [Server.WaitReady]"
            ]
        );
        assert_eq!(found[0].help.as_deref(), Some("did you mean `timeout`?"));
        assert_eq!(
            found[0].fix,
            Some(
                Fix::replace_text(FILE, 11, "@param timout?", "@param timeout?").suggested()
            )
        );
    }

    #[test]
    fn an_unknown_name_gets_no_fix() {
        let model = package([function("Net.F", &["first", "second"])
            .code(20)
            .doc(10, &["@param zzz"])]);
        let found = only(run(&model), Rule::ParamMismatch);
        assert_eq!(
            lines_of(&found, Rule::ParamMismatch),
            ["src/init.luau:11 `Net.F` documents `zzz`, which is not a parameter [Net.F]"]
        );
        assert_eq!(
            (found[0].help.as_ref(), found[0].fix.as_ref()),
            (None, None)
        );
    }

    #[test]
    fn a_function_without_parameters_says_so() {
        let model = package([function("Net.Start", &[])
            .code(20)
            .doc(10, &["@param player Player"])]);
        let found = only(run(&model), Rule::ParamMismatch);
        assert_eq!(
            found[0].message,
            "`Net.Start` documents `player`, which is not a parameter"
        );
        assert_eq!(
            found[0].help.as_deref(),
            Some("`Net.Start` takes no parameters")
        );
        assert_eq!(found[0].fix, None);
    }

    #[test]
    fn suggestions_that_are_taken_or_shared_get_no_fix() {
        // `player` is already documented.
        let taken = package([function("Net.F", &["player", "other"])
            .code(20)
            .doc(10, &["@param player", "@param playr"])]);
        let found = only(run(&taken), Rule::ParamMismatch);
        assert_eq!(found[0].help.as_deref(), Some("did you mean `player`?"));
        assert_eq!(found[0].fix, None);
        // Two tags would both be renamed to `player`.
        let shared = package([function("Net.G", &["player", "x1", "x2"])
            .code(20)
            .doc(10, &["@param playr", "@param plyer"])]);
        let found = only(run(&shared), Rule::ParamMismatch);
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|d| d.fix.is_none()), "{found:#?}");
    }

    #[test]
    fn out_of_order_anchors_do_not_pair() {
        let model = package([function("Net.F", &["a", "b", "c"])
            .code(20)
            .doc(10, &["@param c", "@param x", "@param a"])]);
        assert_eq!(
            findings(&model),
            ["src/init.luau:12 `Net.F` documents `x`, which is not a parameter [Net.F]"]
        );
    }

    #[test]
    fn varargs_are_matched_by_position_too() {
        let model = package([function("Net.Log", &["level: string", "...: any"])
            .code(20)
            .doc(10, &["@param level string", "@param args any"])]);
        let found = only(run(&model), Rule::ParamMismatch);
        assert_eq!(
            found[0].message,
            "`Net.Log` documents `args`; the parameter is `...`"
        );
        assert_eq!(
            found[0].fix,
            Some(Fix::replace_text(FILE, 12, "@param args", "@param ..."))
        );
    }

    #[test]
    fn self_is_only_skipped_for_methods() {
        let method_doc = package([method("Signal:Fire", &["value: any"])
            .code(20)
            .doc(10, &["@param self Signal", "@param value any"])]);
        assert!(findings(&method_doc).is_empty());
        let function_doc = package([function("Net.F", &["value: any"])
            .code(20)
            .doc(10, &["@param self Signal", "@param value any"])]);
        assert_eq!(
            findings(&function_doc),
            ["src/init.luau:11 `Net.F` documents `self`, which is not a parameter [Net.F]"]
        );
    }

    #[test]
    fn items_without_known_parameters_are_not_checked() {
        let model = package([
            function("Net.Alias", &[])
                .code(20)
                .no_declaration()
                .doc(10, &["@param x number"]),
            item("Net.Value", Kind::Property)
                .code(30)
                .doc(25, &["@param x number"]),
            item("Net.Hand", Kind::Function)
                .declared_in_docs(40, &["@within Net", "@function Hand", "@param x number"]),
        ]);
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
    }
}
