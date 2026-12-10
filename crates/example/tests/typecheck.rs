//! End to end through `luau-lsp analyze`. Needs luau-lsp, so it is ignored; run with
//! `GLOSS_EXAMPLE_DEFINITIONS=path/to/globalTypes.d.luau cargo test -p gloss-example -- --ignored`.

use std::path::{Path, PathBuf};

use gloss_check::{ExampleMode, Level, Rule};
use gloss_example::{ApiIndex, ExampleConfig, run};

#[test]
#[ignore = "needs luau-lsp and GLOSS_EXAMPLE_DEFINITIONS"]
fn guide_errors_are_reported_at_markdown_lines() {
    let Some(definitions) = std::env::var_os("GLOSS_EXAMPLE_DEFINITIONS") else {
        eprintln!("skipped: set GLOSS_EXAMPLE_DEFINITIONS to a globalTypes.d.luau");
        return;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/guide");
    let config = ExampleConfig {
        guides: vec!["docs/*.md".into()],
        definitions: Some(PathBuf::from(definitions)),
        mount: [(
            "ReplicatedStorage/Packages/Counter".to_owned(),
            PathBuf::from("src"),
        )]
        .into(),
        ..ExampleConfig::default()
    };
    let report = run(&root, &config, ExampleMode::Typecheck, &ApiIndex::new()).unwrap();
    for d in &report.diagnostics {
        eprintln!("{}  {}  {}", d.location(), d.rule.id(), d.message);
    }
    let errors: Vec<(u32, Option<u32>)> = report
        .diagnostics
        .iter()
        .filter(|d| d.rule == Rule::Example && !d.message.starts_with("no block or mount defines"))
        .map(|d| (d.line, d.column))
        .collect();
    let lines: Vec<u32> = errors.iter().map(|e| e.0).collect();
    // A type error, one in an admonition, an unmet `--! error`, one via a header, a parse error.
    assert_eq!(lines, [13, 21, 34, 46, 65], "{errors:?}");
    assert_eq!(
        errors[1].1,
        Some(26),
        "the admonition's indentation is counted"
    );
    assert_eq!((report.blocks, report.checked, report.failing), (10, 10, 5));
    assert!(report.expected_errors >= 2, "{}", report.expected_errors);
    assert_eq!(report.unmet_expectations, 1);
    assert_eq!(report.stubbed, ["ReplicatedStorage/Shared/Missing"]);
    let stub = report
        .diagnostics
        .iter()
        .find(|d| d.message.contains("ReplicatedStorage/Shared/Missing"))
        .unwrap();
    assert_eq!((stub.line, stub.level), (60, Level::Warn));
    assert!(report.work_dir.is_none());
}
