//! `untyped-export`: a public function or method with a parameter that has no type
//! annotation, reported once at its declaration.

use gloss_model::{Item, Kind, PackageModel};

use super::{display, is_public_symbol, known_params, symbol};
use crate::suggest::list;
use crate::{Diagnostic, Rule};

pub(super) fn check(model: &PackageModel, item: &Item, out: &mut Vec<Diagnostic>) {
    if !matches!(item.kind, Kind::Function | Kind::Method) {
        return;
    }
    let (Some(code), Some(params)) = (&item.code, known_params(item)) else {
        return;
    };
    if !is_public_symbol(model, item) {
        return;
    }
    let untyped: Vec<&str> = params
        .iter()
        .filter(|param| param.ty.as_deref().is_none_or(|ty| ty.trim().is_empty()))
        .map(|param| param.name.as_str())
        .collect();
    let name = display(model, item);
    let message = match untyped.as_slice() {
        [] => return,
        ["..."] => format!("`{name}` has untyped `...`"),
        [one] => format!("`{name}` has an unannotated parameter `{one}`"),
        many => format!("`{name}` has unannotated parameters {}", list(many, "and")),
    };
    out.push(
        Diagnostic::new(Rule::UntypedExport, &code.file, code.line, message)
            .with_symbol(symbol(model, item)),
    );
}

#[cfg(test)]
mod tests {
    use gloss_model::Kind;

    use super::super::fixture::*;
    use super::super::run;
    use crate::{Level, Rule};

    fn findings(model: &gloss_model::PackageModel) -> Vec<String> {
        lines_of(&run(model), Rule::UntypedExport)
    }

    #[test]
    fn unannotated_parameters_are_listed_at_the_declaration() {
        let model = package([
            function("Server.Flush", &["player: Player", "opts"]).code(20),
            function("Net.Log", &["level", "...: any"]).code(30),
            function("Net.Print", &["..."]).code(40),
            method("Signal:Fire", &["a", "b", "..."]).code(50),
        ]);
        let found = only(run(&model), Rule::UntypedExport);
        assert_eq!(
            lines_of(&found, Rule::UntypedExport),
            [
                "src/init.luau:20 `Server.Flush` has an unannotated parameter `opts` [Server.Flush]",
                "src/init.luau:30 `Net.Log` has an unannotated parameter `level` [Net.Log]",
                "src/init.luau:40 `Net.Print` has untyped `...` [Net.Print]",
                "src/init.luau:50 `Signal:Fire` has unannotated parameters `a`, `b` and `...` [Signal:Fire]",
            ]
        );
        assert_eq!(found[0].level, Level::Allow);
    }

    #[test]
    fn typed_functions_and_self_produce_nothing() {
        let model = package([
            function("Net.Typed", &["x: number", "...: string"]).code(10),
            method("Signal:Connect", &["self", "fn: () -> ()"]).code(20),
            function("Net.None", &[]).code(30),
        ]);
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
    }

    #[test]
    fn only_public_functions_with_known_parameters_are_checked() {
        let model = package([
            function("Net._Helper", &["x"]).code(10),
            function("Data.Flush", &["x"]).code(20).not_public(),
            function("Net.Alias", &["x"]).code(30).no_declaration(),
            item("Net.Value", Kind::Property).code(40).params(&["x"]),
            item("Net.__call", Kind::Callable).code(50).params(&["x"]),
            function("Hidden.Run", &["x"]).code(60).parent("Hidden"),
            container("Hidden", Kind::Namespace).code(70).private(),
        ]);
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
    }
}
