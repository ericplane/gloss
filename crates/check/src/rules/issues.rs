//! The model builder's issues and parse errors as diagnostics; an issue's suggestion becomes a
//! suggested fix.

use gloss_model::{IssueKind, PackageModel};

use super::symbol_for_id;
use crate::{Diagnostic, Fix, Rule};

pub(super) fn check(model: &PackageModel, out: &mut Vec<Diagnostic>) {
    for issue in &model.issues {
        let mut diagnostic =
            Diagnostic::new(rule(issue.kind), &issue.file, issue.line, &issue.message);
        if let Some(id) = &issue.id {
            diagnostic = diagnostic.with_symbol(symbol_for_id(model, id));
        }
        if let Some(help) = &issue.help {
            diagnostic = diagnostic.with_help(help.clone());
        }
        if let Some(suggestion) = issue
            .suggestion
            .as_ref()
            .filter(|s| !s.text.is_empty() && issue.line > 0)
        {
            let fix = Fix::replace_text(
                &issue.file,
                issue.line,
                &suggestion.text,
                &suggestion.replacement,
            );
            diagnostic = diagnostic.with_fix(fix.suggested());
        }
        out.push(diagnostic);
    }
    for note in &model.parse_errors {
        let mut diagnostic =
            Diagnostic::new(Rule::ParseError, &note.file, note.line, &note.message);
        if let Some(path) = &note.path {
            diagnostic = diagnostic.with_help(format!(
                "the docs for `{path}` are incomplete until this file parses"
            ));
        }
        out.push(diagnostic);
    }
}

fn rule(kind: IssueKind) -> Rule {
    match kind {
        IssueKind::Duplicate => Rule::DuplicateDoc,
        IssueKind::Orphan | IssueKind::Unplaced => Rule::OrphanDoc,
        IssueKind::Conflict => Rule::Conflict,
        IssueKind::DocProblem => Rule::DocSyntax,
    }
}

#[cfg(test)]
mod tests {
    use gloss_model::{Issue, IssueKind, Note, Suggestion};

    use super::super::fixture::*;
    use super::super::run;
    use crate::{Applicability, Level, Rule};

    fn issue(
        kind: IssueKind,
        id: Option<&str>,
        line: u32,
        message: &str,
        help: Option<&str>,
    ) -> Issue {
        Issue {
            kind,
            id: id.map(Into::into),
            file: "docs\\api\\Server.md".into(),
            line,
            message: message.into(),
            help: help.map(Into::into),
            suggestion: None,
        }
    }

    #[test]
    fn each_issue_kind_maps_to_its_rule() {
        let mut model = package([]);
        model.issues = vec![
            issue(
                IssueKind::Orphan,
                Some("Server.GetRank"),
                340,
                "`Server.GetRank` does not exist",
                Some("did you mean `Server.GetMyRank`?"),
            ),
            issue(
                IssueKind::Duplicate,
                Some("Server.Start"),
                12,
                "`Server.Start` is documented twice",
                None,
            ),
            issue(
                IssueKind::Conflict,
                Some("type Net.ReadyInfo"),
                20,
                "`ReadyInfo` is described in source and in the docs folder",
                None,
            ),
            issue(
                IssueKind::Unplaced,
                None,
                30,
                "these tags could not be placed",
                None,
            ),
            issue(
                IssueKind::DocProblem,
                None,
                40,
                "@param needs a parameter name",
                None,
            ),
        ];
        let found = run(&model);
        let summary: Vec<_> = found
            .iter()
            .map(|d| {
                (
                    d.line,
                    d.rule,
                    d.level,
                    d.symbol.as_deref(),
                    d.help.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                (
                    12,
                    Rule::DuplicateDoc,
                    Level::Deny,
                    Some("Server.Start"),
                    None
                ),
                (20, Rule::Conflict, Level::Deny, Some("ReadyInfo"), None),
                (30, Rule::OrphanDoc, Level::Deny, None, None),
                (40, Rule::DocSyntax, Level::Warn, None, None),
                (
                    340,
                    Rule::OrphanDoc,
                    Level::Deny,
                    Some("Server.GetRank"),
                    Some("did you mean `Server.GetMyRank`?")
                ),
            ]
        );
        assert!(found.iter().all(|d| d.file == "docs/api/Server.md"));
        assert_eq!(found[4].message, "`Server.GetRank` does not exist");
    }

    #[test]
    fn parse_errors_are_reported_where_the_parser_stopped() {
        let mut model = package([]);
        model.parse_errors = vec![
            Note {
                file: "src/Broken.luau".into(),
                line: 3,
                message: "unexpected token `)`".into(),
                path: Some("Net.Broken".into()),
            },
            Note {
                file: "src/Other.luau".into(),
                line: 0,
                message: "could not read the file".into(),
                path: None,
            },
        ];
        let found = run(&model);
        assert_eq!(
            found.iter().map(|d| d.location()).collect::<Vec<_>>(),
            ["src/Broken.luau:3", "src/Other.luau"]
        );
        assert!(
            found
                .iter()
                .all(|d| d.rule == Rule::ParseError && d.level == Level::Deny)
        );
        assert_eq!(found[0].message, "unexpected token `)`");
        assert_eq!(
            found[0].help.as_deref(),
            Some("the docs for `Net.Broken` are incomplete until this file parses")
        );
        assert_eq!(found[1].help, None);
    }

    #[test]
    fn a_suggestion_is_a_suggested_fix() {
        let mut model = package([]);
        let mut orphan = issue(
            IssueKind::Orphan,
            None,
            14,
            "`Server.Strat` names no item, so this entry documents nothing",
            Some("did you mean `Server.Start`?"),
        );
        orphan.suggestion = Some(Suggestion {
            text: "Server.Strat".into(),
            replacement: "Server.Start".into(),
        });
        model.issues.push(orphan);
        model.issues.push(issue(IssueKind::Orphan, None, 20, "`X.Y` names no item", None));
        let found = only(run(&model), Rule::OrphanDoc);
        assert_eq!(found.len(), 2);
        let fix = found[0].fix.as_ref().expect("fix");
        assert_eq!(fix.applicability, Applicability::Suggested);
        assert_eq!(fix.file, "docs/api/Server.md");
        let text = "# `Server`
".to_string() + &"
".repeat(12) + "### `Server.Strat`

A typo.
";
        let fixed = fix.apply(&text).expect("applies");
        assert!(fixed.contains("### `Server.Start`
"), "{fixed}");
        assert!(found[1].fix.is_none());
    }

    #[test]
    fn an_empty_model_has_no_findings() {
        assert!(run(&package([])).is_empty());
    }
}
