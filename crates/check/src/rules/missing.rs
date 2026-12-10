//! `missing-docs`: a public item with no prose, and the coverage figure built from the same
//! items. A plain `--` or `--[[ ]]` note is not docs; a suggested fix makes it a doc comment.

use gloss_model::{DocForm, DocSource, Item, Kind, PackageModel};

use super::{declaration_site, display, is_public_symbol, symbol};
use crate::{Coverage, Diagnostic, Fix, Rule};

pub(super) fn check(model: &PackageModel, item: &Item, out: &mut Vec<Diagnostic>) {
    if !is_public_symbol(model, item) {
        return;
    }
    field_notes(model, item, out);
    if model.docs_of(item).is_documented() {
        return;
    }
    let Some((file, line)) = declaration_site(item) else {
        return;
    };
    let message = format!(
        "{} `{}` has no description",
        kind_name(item),
        display(model, item)
    );
    let diagnostic = match &item.note {
        Some(note) => with_note(
            Diagnostic::new(Rule::MissingDocs, note.file.as_str(), note.line, message),
            note,
        ),
        None => {
            let diagnostic = Diagnostic::new(Rule::MissingDocs, file, line, message);
            if let Some(ty) = model.class_types.get(&item.id).and_then(|ty| model.get(ty)) {
                diagnostic.with_help(format!(
                    "a doc comment on the type `{}` it is made from documents it too",
                    ty.name
                ))
            } else if let Some(holder) = model.holders(item).next() {
                diagnostic.with_help(format!(
                    "a doc comment on the property `{}` holding it documents it too",
                    display(model, holder)
                ))
            } else {
                diagnostic
            }
        }
    };
    out.push(diagnostic.with_symbol(symbol(model, item)));
}

/// The fields of a type, or the entries of a data table, whose only comment is a note.
fn field_notes(model: &PackageModel, item: &Item, out: &mut Vec<Diagnostic>) {
    let what = if item.kind.is_type() { "field" } else { "entry" };
    for field in &item.fields {
        let Some(note) = &field.note else {
            continue;
        };
        let described = field.desc.as_deref().is_some_and(|desc| !desc.trim().is_empty());
        if described || field.name.starts_with('_') {
            continue;
        }
        let message = format!(
            "{what} `{}.{}` has no description, only a {} comment",
            symbol(model, item),
            field.name,
            plain_form(note)
        );
        let diagnostic = Diagnostic::new(Rule::MissingDocs, note.file.as_str(), note.line, message)
            .with_symbol(symbol(model, item));
        out.push(with_note(diagnostic, note));
    }
}

/// Adds the help for a plain comment, and a suggested fix that makes it a doc comment.
fn with_note(diagnostic: Diagnostic, note: &DocSource) -> Diagnostic {
    let file = note.file.as_str();
    if note.form == DocForm::DoubleDash {
        // A `--` note is a run of `--` lines, one comment per line.
        let fix = (note.line + 1..=note.end_line).fold(
            Fix::replace_text(file, note.line, "--", "---"),
            |fix, line| fix.and_replace_text(line, "--", "---"),
        );
        return diagnostic
            .with_help(
                "`--` comments are not published; make this one `---` if it is meant for readers",
            )
            .with_fix(fix.suggested());
    }
    let diagnostic = diagnostic.with_help(
        "`--[[ ]]` comments are not published; make this one `--[=[ ]=]` if it is meant for \
         readers",
    );
    // A `]=]` in the text, or a text ending in `]=`, would close the new `--[=[` early.
    let text = note.block.description.as_str();
    if !note.block.tags.is_empty() || text.contains("]=]") || text.ends_with("]=") {
        return diagnostic;
    }
    diagnostic.with_fix(
        Fix::replace_text(file, note.line, "--[[", "--[=[")
            .and_replace_text(note.end_line, "]]", "]=]")
            .suggested(),
    )
}

/// How a plain comment is written, for messages.
fn plain_form(note: &DocSource) -> &'static str {
    match note.form {
        DocForm::DoubleDash => "`--`",
        _ => "`--[[ ]]`",
    }
}

pub(super) fn coverage(model: &PackageModel) -> Coverage {
    Coverage::from_symbols(
        model
            .items
            .iter()
            .filter(|(_, item)| is_public_symbol(model, item))
            .map(|(id, item)| (id.as_str(), model.docs_of(item).is_documented())),
    )
}

/// What the message calls the item.
fn kind_name(item: &Item) -> &'static str {
    let exported = item.public_path.is_some();
    match item.kind {
        Kind::Namespace => "namespace",
        Kind::Class => "class",
        Kind::Function => "function",
        Kind::Method => "method",
        Kind::Callable => "callable",
        Kind::Property => "property",
        Kind::Type if exported => "exported type",
        Kind::Type => "type",
        Kind::TypeFunction if exported => "exported type function",
        Kind::TypeFunction => "type function",
    }
}

#[cfg(test)]
mod tests {
    use gloss_model::Kind;

    use super::super::fixture::*;
    use super::super::{coverage, run};
    use crate::{Applicability, Coverage, Fix, Level, Rule};

    fn findings(model: &gloss_model::PackageModel) -> Vec<String> {
        lines_of(&run(model), Rule::MissingDocs)
    }

    #[test]
    fn undocumented_public_items_are_reported_at_their_declaration() {
        let model = package([
            container("Server", Kind::Namespace)
                .code(10)
                .doc(8, &["The server."]),
            function("Server.Flush", &["player: Player"]).code(20),
            function("Server.Start", &[])
                .code(30)
                .doc(27, &["Starts it."]),
            item("type Net.ValueType", Kind::Type)
                .code(934)
                .ty("string | number"),
        ]);
        assert_eq!(
            findings(&model),
            [
                "src/init.luau:20 function `Server.Flush` has no description [Server.Flush]",
                "src/init.luau:934 exported type `ValueType` has no description [ValueType]",
            ]
        );
        let first = &run(&model)[0];
        assert_eq!(first.level, Level::Warn);
        assert_eq!((first.help.as_ref(), first.fix.as_ref()), (None, None));
    }

    #[test]
    fn every_kind_is_named() {
        let model = package([
            container("Signal", Kind::Class).code(1),
            method("Signal:Connect", &["fn: () -> ()"]).code(2),
            item("Net.Version", Kind::Property).code(3),
            item("Net.__call", Kind::Callable).code(4),
            item("type Net.Map", Kind::TypeFunction).code(5),
            item("type Server.Options", Kind::Type).code(6),
            item("type Net.Ghost", Kind::Type).declared_in_docs(7, &["@type Ghost string"]),
        ]);
        assert_eq!(
            findings(&model),
            [
                "src/init.luau:1 class `Signal` has no description [Signal]",
                "src/init.luau:2 method `Signal:Connect` has no description [Signal:Connect]",
                "src/init.luau:3 property `Net.Version` has no description [Net.Version]",
                "src/init.luau:4 callable `Net.__call` has no description [Net.__call]",
                "src/init.luau:5 exported type function `Map` has no description [Map]",
                "src/init.luau:6 exported type `Server.Options` has no description [Server.Options]",
                "src/init.luau:7 type `Ghost` has no description [Ghost]",
            ]
        );
    }

    #[test]
    fn a_method_declared_with_a_dot_is_named_as_written() {
        let model = package([method("Signal:Connect", &["self: any", "fn: () -> ()"]).code(164)]);
        assert_eq!(
            findings(&model),
            ["src/init.luau:164 method `Signal.Connect` has no description [Signal:Connect]"]
        );
    }

    #[test]
    fn documented_items_are_not_reported() {
        let model = package([
            function("Net.A", &[]).code(1).doc(0, &["Summary only."]),
            function("Net.B", &[])
                .code(5)
                .summary_comment(4, "Hover line."),
            function("Net.C", &[])
                .code(9)
                .description("Long form only."),
        ]);
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
    }

    #[test]
    fn tags_without_prose_are_not_documentation() {
        let model = package([function("Net.A", &["x: number"])
            .code(5)
            .doc(1, &["@param x number", "@yields"])]);
        assert_eq!(
            findings(&model),
            ["src/init.luau:5 function `Net.A` has no description [Net.A]"]
        );
    }

    #[test]
    fn hidden_items_and_their_members_are_skipped() {
        let model = package([
            function("Net._Internal", &[]).code(1),
            function("Net.Secret", &[]).code(2).private(),
            function("Net.Skipped", &[]).code(5).doc(3, &["@ignore"]),
            container("_Impl", Kind::Namespace).code(10),
            function("_Impl.Run", &[]).code(11),
            container("Hidden", Kind::Class).code(20).private(),
            container("Hidden.Inner", Kind::Namespace)
                .code(21)
                .parent("Hidden"),
            function("Hidden.Inner.Deep", &[])
                .code(22)
                .parent("Hidden.Inner"),
        ]);
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
    }

    #[test]
    fn type_fields_and_unreachable_code_are_skipped() {
        let model = package([
            item("type Net.ReadyInfo", Kind::Type)
                .code(1)
                .doc(0, &["Ready."]),
            item("ReadyInfo.Player", Kind::Property)
                .code(2)
                .parent("type Net.ReadyInfo"),
            function("Data.Flush", &[]).code(30).not_public(),
        ]);
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
    }

    #[test]
    fn items_declared_in_docs_are_public_and_reported_at_their_docs() {
        let model =
            package([item("Value.Get", Kind::Method)
                .declared_in_docs(40, &["@within Value", "@method Get"])]);
        assert_eq!(
            findings(&model),
            ["src/init.luau:40 method `Value.Get` has no description [Value.Get]"]
        );
    }

    #[test]
    fn coverage_counts_public_items_by_id() {
        let model = package([
            container("Server", Kind::Namespace)
                .code(1)
                .doc(0, &["Server."]),
            function("Server.Flush", &[]).code(2),
            function("Server._Hidden", &[]).code(3),
            function("Data.Flush", &[]).code(4).not_public(),
            item("type Net.ValueType", Kind::Type).code(5),
            item("ValueType.Field", Kind::Property)
                .code(6)
                .parent("type Net.ValueType"),
            item("Value.Get", Kind::Method)
                .declared_in_docs(7, &["@within Value", "@method Get", "Gets it."]),
        ]);
        assert_eq!(
            coverage(&model),
            Coverage {
                documented: 2,
                total: 4,
                undocumented: vec!["Server.Flush".into(), "type Net.ValueType".into()],
            }
        );
        assert_eq!(coverage(&package([])), Coverage::new());
    }

    #[test]
    fn an_alias_is_left_to_the_item_it_stands_for() {
        // `Server.Exchange` holds the container `Exchange`, declared on the same line.
        let mut model = package([
            container("Exchange", Kind::Namespace).code(847),
            item("Server.Exchange", Kind::Property).code(847),
            item("Server.Missing", Kind::Property).code(900),
        ]);
        model
            .aliases
            .insert("Server.Exchange".into(), "Exchange".into());
        model.aliases.insert("Server.Missing".into(), "Gone".into());
        assert_eq!(
            findings(&model),
            [
                "src/init.luau:847 namespace `Exchange` has no description [Exchange]",
                "src/init.luau:900 property `Server.Missing` has no description [Server.Missing]",
            ],
            "an alias whose target is not in the model is still reported"
        );
        assert_eq!(
            only(run(&model), Rule::MissingDocs)[0].help.as_deref(),
            Some("a doc comment on the property `Server.Exchange` holding it documents it too")
        );
        assert_eq!(coverage(&model).total, 2);
    }

    #[test]
    fn a_container_is_documented_by_the_property_holding_it() {
        let mut model = package([
            container("Datatypes", Kind::Namespace).code(8),
            item("Net.Datatypes", Kind::Property)
                .code(40)
                .doc(36, &["Field types."]),
            container("Client", Kind::Namespace).code(100),
            item("Client.Raw", Kind::Property)
                .code(120)
                .doc(118, &["The client itself."]),
        ]);
        model
            .aliases
            .insert("Net.Datatypes".into(), "Datatypes".into());
        model.aliases.insert("Client.Raw".into(), "Client".into());
        assert_eq!(
            findings(&model),
            ["src/init.luau:100 namespace `Client` has no description [Client]"],
            "a property of the container itself does not document it"
        );
        let coverage = coverage(&model);
        assert_eq!((coverage.documented, coverage.total), (1, 2));
    }

    #[test]
    fn a_class_made_from_a_documented_type_is_documented_by_it() {
        let mut model = package([
            container("Codecs", Kind::Namespace).code(181),
            item("type SignetCodecs.Codecs", Kind::Type)
                .code(40)
                .doc(38, &["Encoders and decoders for remote payloads."]),
            container("Calls", Kind::Namespace).code(78),
            item("type SignetPromise.Calls", Kind::Type).code(20),
        ]);
        model
            .class_types
            .insert("Codecs".into(), "type SignetCodecs.Codecs".into());
        model
            .class_types
            .insert("Calls".into(), "type SignetPromise.Calls".into());
        assert_eq!(
            findings(&model),
            ["src/init.luau:78 namespace `Calls` has no description [Calls]"],
            "with neither documented, the class is reported, not the type behind it"
        );
        let found = only(run(&model), Rule::MissingDocs);
        assert_eq!(
            found[0].help.as_deref(),
            Some("a doc comment on the type `Calls` it is made from documents it too")
        );
        let coverage = coverage(&model);
        assert_eq!((coverage.documented, coverage.total), (1, 2));
    }

    #[test]
    fn types_the_entry_does_not_export_are_not_counted() {
        let model = package([
            item("type Net.Options", Kind::Type).code(1),
            item("type Net.ConnectionSelf", Kind::Type)
                .code(365)
                .referenced(),
            item("type Net.Selector", Kind::TypeFunction)
                .code(400)
                .referenced(),
        ]);
        assert_eq!(
            findings(&model),
            ["src/init.luau:1 exported type `Options` has no description [Options]"]
        );
        let coverage = coverage(&model);
        assert_eq!((coverage.documented, coverage.total), (0, 1));
    }

    #[test]
    fn a_plain_comment_is_a_note_with_a_suggested_fix() {
        let model = package([
            function("Net.All", &[])
                .code(31)
                .note(30, &["Runs guards in order until one refuses the event."]),
            function("Net.Long", &[])
                .code(42)
                .note(40, &["Keeps the original arity", "for existing callers."]),
            function("Net.Old", &[])
                .code(51)
                .block_note(50, "Kept for old callers."),
            // A hover line below a doc block: documented by the block.
            function("Net.Ready", &[])
                .code(66)
                .doc(60, &["Waits until the player is ready."])
                .note(65, &["Yields until ready."]),
        ]);
        let found = only(run(&model), Rule::MissingDocs);
        // Reported at the note, where the fix applies.
        assert_eq!(
            lines_of(&found, Rule::MissingDocs),
            [
                "src/init.luau:30 function `Net.All` has no description [Net.All]",
                "src/init.luau:40 function `Net.Long` has no description [Net.Long]",
                "src/init.luau:50 function `Net.Old` has no description [Net.Old]",
            ]
        );
        assert_eq!(
            found[0].help.as_deref(),
            Some("`--` comments are not published; make this one `---` if it is meant for readers")
        );
        let fix = found[0].fix.as_ref().expect("a note gets a fix");
        assert_eq!(fix, &Fix::replace_text(FILE, 30, "--", "---").suggested());
        assert_eq!(fix.applicability, Applicability::Suggested);
        let fixed = Fix::replace_text(FILE, 2, "--", "---")
            .apply("local Net = {}\n\t-- Runs guards.\nfunction Net.All() end\n");
        assert_eq!(
            fixed.as_deref(),
            Some("local Net = {}\n\t--- Runs guards.\nfunction Net.All() end\n")
        );

        // Several `--` lines: each becomes `---`, in one fix.
        assert_eq!(found[1].help, found[0].help);
        assert_eq!(
            found[1].fix,
            Some(
                Fix::replace_text(FILE, 40, "--", "---")
                    .and_replace_text(41, "--", "---")
                    .suggested()
            )
        );
        let two_lines = "-- Keeps the original arity\n-- for existing callers.\nfunction f() end\n";
        let fix = Fix::replace_text(FILE, 1, "--", "---").and_replace_text(2, "--", "---");
        assert_eq!(
            fix.apply(two_lines).as_deref(),
            Some("--- Keeps the original arity\n--- for existing callers.\nfunction f() end\n")
        );

        // `--[[ ]]` becomes `--[=[ ]=]`: both delimiters, or neither.
        assert_eq!(
            found[2].help.as_deref(),
            Some(
                "`--[[ ]]` comments are not published; make this one `--[=[ ]=]` if it is \
                 meant for readers"
            )
        );
        assert_eq!(
            found[2].fix,
            Some(
                Fix::replace_text(FILE, 50, "--[[", "--[=[")
                    .and_replace_text(50, "]]", "]=]")
                    .suggested()
            )
        );
        let block = Fix::replace_text(FILE, 1, "--[[", "--[=[").and_replace_text(3, "]]", "]=]");
        assert_eq!(
            block.apply("--[[\n\tKept for old callers.\n]]\nfunction f() end\n").as_deref(),
            Some("--[=[\n\tKept for old callers.\n]=]\nfunction f() end\n")
        );
        assert_eq!(
            block.apply("--[[\n\tKept for old callers.\nfunction f() end\n"),
            None,
            "no closing `]]` where expected: nothing applies"
        );
    }

    #[test]
    fn a_block_note_whose_text_would_close_the_new_comment_gets_no_fix() {
        let model = package([function("Net.Odd", &[])
            .code(51)
            .block_note(50, "Indexes t[a[=]=] directly.")]);
        let found = only(run(&model), Rule::MissingDocs);
        assert_eq!(found.len(), 1);
        assert!(found[0].help.is_some());
        assert_eq!(found[0].fix, None);
    }

    #[test]
    fn fields_described_only_by_a_note_are_reported() {
        let model = package([
            item("type Net.Kit", Kind::Type)
                .code(10)
                .doc(5, &["The guard kit."])
                .field("All", 12, None)
                .field_note("Runs guards in order until one refuses the event.")
                .field("Any", 14, Some("Runs guards until one accepts."))
                .field_note("Kept for old callers.")
                .field("Not", 15, None)
                .field("_cache", 17, None)
                .field_note("Internal."),
            item("Net.Reason", Kind::Property)
                .code(30)
                .doc(28, &["Why a player was kicked."])
                .field("Kicked", 32, None)
                .field_note("Removed by a moderator."),
            // A type users cannot write: its fields are not counted either.
            item("type Net.Hidden", Kind::Type)
                .code(40)
                .referenced()
                .field("Value", 42, None)
                .field_note("The value."),
        ]);
        let found = only(run(&model), Rule::MissingDocs);
        assert_eq!(
            lines_of(&found, Rule::MissingDocs),
            [
                "src/init.luau:11 field `Kit.All` has no description, only a `--` comment [Kit]",
                "src/init.luau:31 entry `Net.Reason.Kicked` has no description, only a `--` comment [Net.Reason]",
            ]
        );
        assert_eq!(
            found[0].fix,
            Some(Fix::replace_text(FILE, 11, "--", "---").suggested())
        );
        assert_eq!(coverage(&model).total, 2, "fields are not symbols");
    }
}
