//! `stale-signature`: a docs-folder entry whose signature block differs from the code, or
//! that still has the review marker `gloss sync` leaves when it rewrites the block.

use gloss_model::{DocForm, Item, PackageModel, normalize_signature};

use super::symbol;
use crate::{Diagnostic, Rule};

pub(super) fn check(model: &PackageModel, item: &Item, out: &mut Vec<Diagnostic>) {
    let Some(doc) = item.doc.as_ref().filter(|doc| doc.form == DocForm::Entry) else {
        return;
    };
    let id = &item.id;
    if let (Some(written), Some(code)) = (&doc.signature, item.signature_block())
        && normalize_signature(written) != normalize_signature(&code)
    {
        out.push(
            Diagnostic::new(
                Rule::StaleSignature,
                &doc.file,
                doc.signature_line.unwrap_or(doc.line),
                format!("`{id}` changed since its docs were written"),
            )
            .with_symbol(symbol(model, item))
            .with_help("run `gloss sync`, then reread the text"),
        );
    }
    if let Some(was) = &doc.review {
        out.push(
            Diagnostic::new(
                Rule::StaleSignature,
                &doc.file,
                doc.review_line.unwrap_or(doc.line),
                format!(
                    "`{id}` changed since its docs were reviewed (was `{}`)",
                    normalize_signature(was)
                ),
            )
            .with_symbol(symbol(model, item))
            .with_help("reread the text, then delete the `<!-- gloss: … -->` marker"),
        );
    }
}

#[cfg(test)]
mod tests {
    use gloss_model::{DocForm, DocSource, Kind, PackageModel};

    use super::super::fixture::*;
    use super::super::run;
    use crate::{Level, Rule};

    const DOCS: &str = "docs/api/Net.md";

    /// Makes `id`'s doc an entry: heading on line 14, signature block on 16, review marker on 19.
    fn entry(model: &mut PackageModel, id: &str, signature: Option<&str>, review: Option<&str>) {
        let item = model.items.get_mut(id).expect("item");
        item.doc = Some(DocSource {
            file: DOCS.into(),
            line: 14,
            end_line: 20,
            form: DocForm::Entry,
            attached: false,
            block: gloss_doc::parse_entry("Flushes the queue.", 18),
            signature: signature.map(Into::into),
            review: review.map(Into::into),
            signature_line: signature.map(|_| 16),
            review_line: review.map(|_| 19),
        });
    }

    fn flush() -> PackageModel {
        package([
            container("Net", Kind::Namespace),
            function("Net.Flush", &["force: boolean"])
                .code(10)
                .returns("number"),
        ])
    }

    #[test]
    fn a_signature_block_the_code_no_longer_has_is_stale() {
        let mut model = flush();
        entry(
            &mut model,
            "Net.Flush",
            Some("function Net.Flush(): number"),
            None,
        );
        let found = only(run(&model), Rule::StaleSignature);
        assert_eq!(
            lines_of(&found, Rule::StaleSignature),
            ["docs/api/Net.md:16 `Net.Flush` changed since its docs were written [Net.Flush]"]
        );
        assert_eq!(found[0].level, Level::Warn);
        assert_eq!(
            found[0].help.as_deref(),
            Some("run `gloss sync`, then reread the text")
        );
    }

    #[test]
    fn reformatting_is_not_a_change() {
        let mut model = flush();
        entry(
            &mut model,
            "Net.Flush",
            Some("function Net.Flush(\r\n\tforce: boolean\r\n): number"),
            None,
        );
        assert!(only(run(&model), Rule::StaleSignature).is_empty());
    }

    #[test]
    fn a_review_marker_is_stale_until_deleted() {
        let mut model = flush();
        entry(
            &mut model,
            "Net.Flush",
            Some("function Net.Flush(force: boolean): number"),
            Some("function Net.Flush():\n  number"),
        );
        let found = only(run(&model), Rule::StaleSignature);
        assert_eq!(
            lines_of(&found, Rule::StaleSignature),
            [
                "docs/api/Net.md:19 `Net.Flush` changed since its docs were reviewed (was `function Net.Flush(): number`) [Net.Flush]"
            ]
        );
        assert_eq!(
            found[0].help.as_deref(),
            Some("reread the text, then delete the `<!-- gloss: … -->` marker")
        );

        // Changed again before the review: both.
        entry(
            &mut model,
            "Net.Flush",
            Some("function Net.Flush(): string"),
            Some("function Net.Flush(): number"),
        );
        assert_eq!(only(run(&model), Rule::StaleSignature).len(), 2);

        // Where the model does not record the lines, at the heading.
        if let Some(doc) = &mut model.items.get_mut("Net.Flush").expect("item").doc {
            doc.signature_line = None;
            doc.review_line = None;
        }
        let found = only(run(&model), Rule::StaleSignature);
        assert!(found.iter().all(|d| d.line == 14), "{found:?}");
    }

    #[test]
    fn only_entries_with_a_block_and_code_are_compared() {
        // No signature block.
        let mut model = flush();
        entry(&mut model, "Net.Flush", None, None);
        assert!(only(run(&model), Rule::StaleSignature).is_empty());

        // A doc comment, however its block was written, is not an entry.
        let mut model = flush();
        if let Some(doc) = &mut model.items.get_mut("Net.Flush").expect("item").doc {
            doc.signature = Some("function Net.Flush()".into());
        }
        assert!(only(run(&model), Rule::StaleSignature).is_empty());
        let mut model = package([
            container("Net", Kind::Namespace),
            function("Net.Flush", &[]).code(10).doc(7, &["Flushes."]),
        ]);
        model.items.get_mut("Net.Flush").expect("item").doc.as_mut().expect("doc").signature =
            Some("function Net.Flush(x)".into());
        assert!(only(run(&model), Rule::StaleSignature).is_empty());

        // An item declared in docs only has no code to compare with.
        let mut model = package([
            container("Net", Kind::Namespace),
            function("Net.Announce", &[]),
        ]);
        entry(
            &mut model,
            "Net.Announce",
            Some("function Net.Announce(text: string)"),
            None,
        );
        assert!(only(run(&model), Rule::StaleSignature).is_empty());
    }

    #[test]
    fn stubs_are_checked_too() {
        let mut model = flush();
        entry(
            &mut model,
            "Net.Flush",
            Some("function Net.Flush(): number"),
            None,
        );
        let item = model.items.get_mut("Net.Flush").expect("item");
        if let Some(doc) = &mut item.doc {
            doc.block = gloss_doc::parse_entry("", 18);
        }
        assert_eq!(only(run(&model), Rule::StaleSignature).len(), 1);
    }
}
