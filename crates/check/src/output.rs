//! Output formats: text, JSON and GitHub Actions annotations.

use std::ffi::OsString;
use std::fmt::{self, Write as _};
use std::io::IsTerminal;
use std::str::FromStr;

use serde::Serialize;

use crate::coverage::{display_percent, format_number, percent_tenths};
use crate::report::View;
use crate::suggest::ParseNameError;
use crate::{Diagnostic, Level, Report, Summary};

/// How a [`Report`] is written out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Format {
    /// Aligned lines for a terminal, with a summary line. See [`Report::to_text`].
    #[default]
    Text,
    /// Versioned JSON for tools. See [`Report::to_json`].
    Json,
    /// GitHub Actions annotations. See [`Report::to_github`].
    Github,
}

static FORMAT_NAMES: [&str; 3] = ["text", "json", "github"];

impl Format {
    /// Every format.
    pub const ALL: [Format; 3] = [Format::Text, Format::Json, Format::Github];

    /// The name used on the command line: `text`, `json` or `github`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Format::Text => "text",
            Format::Json => "json",
            Format::Github => "github",
        }
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

impl FromStr for Format {
    type Err = ParseNameError;

    /// Parses `text`, `json` or `github`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Format::ALL
            .into_iter()
            .find(|format| format.as_str() == s)
            .ok_or_else(|| ParseNameError::new("output format", s, &FORMAT_NAMES))
    }
}

/// Whether stdout should use ANSI colour: it is a terminal and `NO_COLOR` is unset or empty.
pub fn color_enabled() -> bool {
    color_wanted(
        std::io::stdout().is_terminal(),
        std::env::var_os("NO_COLOR"),
    )
}

fn color_wanted(terminal: bool, no_color: Option<OsString>) -> bool {
    terminal && no_color.is_none_or(|value| value.is_empty())
}

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const RED: &str = "\x1b[1;31m";
const YELLOW: &str = "\x1b[1;33m";
const CYAN: &str = "\x1b[36m";
const HELP: &str = "\x1b[1;36m";

/// Gap between text columns.
const GAP: usize = 2;

/// Appends `text`, wrapped in `style` when colour is on.
fn paint(out: &mut String, text: &str, style: &str, color: bool) {
    if color && !text.is_empty() {
        out.push_str(style);
        out.push_str(text);
        out.push_str(RESET);
    } else {
        out.push_str(text);
    }
}

fn spaces(out: &mut String, count: usize) {
    out.extend(std::iter::repeat_n(' ', count));
}

fn width(text: &str) -> usize {
    text.chars().count()
}

/// The word for a level in output.
fn label(level: Level) -> &'static str {
    match level {
        Level::Deny => "error",
        Level::Warn => "warning",
        Level::Allow => "allowed",
    }
}

fn level_style(level: Level) -> &'static str {
    match level {
        Level::Deny => RED,
        Level::Warn => YELLOW,
        Level::Allow => "",
    }
}

pub(crate) fn text(report: &Report, color: bool) -> String {
    let view = report.view();
    let rows: Vec<(String, &Diagnostic)> = view
        .diagnostics
        .iter()
        .map(|diagnostic| (diagnostic.location(), *diagnostic))
        .collect();
    let location_width = rows
        .iter()
        .map(|(location, _)| width(location))
        .max()
        .unwrap_or(0);
    let label_width = rows
        .iter()
        .map(|(_, d)| label(d.level).len())
        .max()
        .unwrap_or(0);
    let rule_width = rows
        .iter()
        .map(|(_, d)| d.rule.id().len())
        .max()
        .unwrap_or(0);

    let mut out = String::new();
    for (location, diagnostic) in &rows {
        paint(&mut out, location, BOLD, color);
        spaces(&mut out, location_width - width(location) + GAP);
        let level = label(diagnostic.level);
        paint(&mut out, level, level_style(diagnostic.level), color);
        spaces(&mut out, label_width - level.len() + GAP);
        let rule = diagnostic.rule.id();
        paint(&mut out, rule, CYAN, color);
        spaces(&mut out, rule_width - rule.len() + GAP);
        let mut message = diagnostic.message.lines();
        out.push_str(message.next().unwrap_or_default());
        for line in message {
            out.push_str("\n  ");
            out.push_str(line);
        }
        out.push('\n');
        if let Some(help) = &diagnostic.help {
            for (index, line) in help.lines().enumerate() {
                if index == 0 {
                    out.push_str("  ");
                    paint(&mut out, "help:", HELP, color);
                    out.push(' ');
                } else {
                    out.push_str("        ");
                }
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    if !rows.is_empty() {
        out.push('\n');
    }
    out.push_str(&summary_line(report, &view, color));
    out.push('\n');
    out
}

/// The summary line: the counts, then the coverage if set.
fn summary_line(report: &Report, view: &View<'_>, color: bool) -> String {
    let Summary {
        errors,
        warnings,
        baselined,
    } = view.summary;
    let mut line = String::new();
    paint(
        &mut line,
        &plural(errors, "error"),
        RED,
        color && errors > 0,
    );
    line.push_str(", ");
    paint(
        &mut line,
        &plural(warnings, "warning"),
        YELLOW,
        color && warnings > 0,
    );
    if baselined > 0 {
        let _ = write!(line, ", {baselined} baselined");
    }
    if let Some(coverage) = report.coverage() {
        let _ = write!(
            line,
            "; coverage: {} of {} public symbols documented ({}%",
            coverage.documented,
            coverage.total,
            display_percent(coverage)
        );
        if let Some(minimum) = report.minimum_coverage() {
            let _ = write!(line, ", minimum {}%", format_number(minimum));
        }
        line.push(')');
    }
    line
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

#[derive(Serialize)]
struct JsonReport<'a> {
    version: u32,
    diagnostics: Vec<&'a Diagnostic>,
    summary: Summary,
    coverage: Option<JsonCoverage<'a>>,
}

#[derive(Serialize)]
struct JsonCoverage<'a> {
    documented: usize,
    total: usize,
    percent: f64,
    minimum: Option<f64>,
    undocumented: Vec<&'a str>,
}

pub(crate) fn json(report: &Report) -> String {
    let view = report.view();
    let coverage = report.coverage().map(|coverage| {
        let mut undocumented: Vec<&str> =
            coverage.undocumented.iter().map(String::as_str).collect();
        undocumented.sort_unstable();
        JsonCoverage {
            documented: coverage.documented,
            total: coverage.total,
            percent: percent_tenths(coverage) as f64 / 10.0,
            minimum: report.minimum_coverage(),
            undocumented,
        }
    });
    let document = JsonReport {
        version: Report::JSON_VERSION,
        diagnostics: view.diagnostics,
        summary: view.summary,
        coverage,
    };
    let mut out = serde_json::to_string_pretty(&document).expect("a report always serializes");
    out.push('\n');
    out
}

pub(crate) fn github(report: &Report) -> String {
    let view = report.view();
    let mut out = String::new();
    for diagnostic in &view.diagnostics {
        let command = match diagnostic.level {
            Level::Deny => "error",
            Level::Warn => "warning",
            Level::Allow => "notice",
        };
        let mut properties = vec![format!("file={}", escape_property(&diagnostic.file))];
        if diagnostic.line > 0 {
            properties.push(format!("line={}", diagnostic.line));
            if let Some(column) = diagnostic.column {
                properties.push(format!("col={column}"));
            }
        }
        properties.push(format!("title={}", escape_property(diagnostic.rule.id())));
        let mut message = diagnostic.message.clone();
        if let Some(help) = &diagnostic.help {
            message.push_str("\nhelp: ");
            message.push_str(help);
        }
        let _ = writeln!(
            out,
            "::{command} {}::{}",
            properties.join(","),
            escape_data(&message)
        );
    }
    out.push_str(&summary_line(report, &view, false));
    out.push('\n');
    out
}

/// Escapes a workflow command's message.
fn escape_data(text: &str) -> String {
    text.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

/// Escapes a workflow command property value.
fn escape_property(text: &str) -> String {
    escape_data(text).replace(':', "%3A").replace(',', "%2C")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Baseline, Coverage, Fix, Rule};

    /// Findings of each shape, including a file-level one and two that the baseline hides.
    fn sample() -> Report {
        let baselined = [
            Diagnostic::new(
                Rule::MissingDocs,
                "src/init.luau",
                10,
                "`Server.Start` has no description",
            )
            .with_symbol("Server.Start"),
            Diagnostic::new(
                Rule::BrokenLink,
                "docs/guide/intro.md",
                5,
                "`[Server.Ready]` does not resolve",
            ),
        ];
        let mut report = Report::new();
        report.extend(baselined.iter().cloned());
        report.push(
            Diagnostic::new(
                Rule::MissingDocs,
                "src/init.luau",
                934,
                "exported type `ValueType` has no description",
            )
            .with_symbol("ValueType"),
        );
        report.push(
            Diagnostic::new(
                Rule::OrphanDoc,
                "docs/api/Server.md",
                340,
                "`Server.GetRank` does not exist",
            )
            .with_symbol("Server.GetRank")
            .with_help("did you mean `Server.GetMyRank`?"),
        );
        report.push(
            Diagnostic::new(
                Rule::ParamMismatch,
                "src/Internal/Signal.luau",
                148,
                "`Signal.Connect` documents `handler`; the parameter is `fn`",
            )
            .with_column(5)
            .with_symbol("Signal:Connect")
            .with_level(Level::Deny),
        );
        report.push(Diagnostic::new(
            Rule::ParseError,
            "src/Broken.luau",
            0,
            "unexpected token `)`",
        ));
        report.set_baseline(Baseline::from_diagnostics(&baselined));
        report.set_coverage(
            Coverage {
                documented: 181,
                total: 197,
                undocumented: Vec::new(),
            },
            Some(90.0),
        );
        report
    }

    #[test]
    fn text_golden() {
        let expected = "\
docs/api/Server.md:340          error    orphan-doc      `Server.GetRank` does not exist
  help: did you mean `Server.GetMyRank`?
src/Broken.luau                 error    parse-error     unexpected token `)`
src/Internal/Signal.luau:148:5  error    param-mismatch  `Signal.Connect` documents `handler`; the parameter is `fn`
src/init.luau:934               warning  missing-docs    exported type `ValueType` has no description

3 errors, 1 warning, 2 baselined; coverage: 181 of 197 public symbols documented (91.8%, minimum 90%)
";
        assert_eq!(sample().to_text(false), expected);
    }

    #[test]
    fn text_golden_with_color() {
        let mut report = Report::new();
        report.push(
            Diagnostic::new(
                Rule::OrphanDoc,
                "docs/api/Server.md",
                340,
                "`Server.GetRank` does not exist",
            )
            .with_help("did you mean `Server.GetMyRank`?"),
        );
        report.push(Diagnostic::new(
            Rule::MissingDocs,
            "src/init.luau",
            9,
            "`Server.Flush` has no description",
        ));
        let expected = "\
\x1b[1mdocs/api/Server.md:340\x1b[0m  \x1b[1;31merror\x1b[0m    \x1b[36morphan-doc\x1b[0m    `Server.GetRank` does not exist
  \x1b[1;36mhelp:\x1b[0m did you mean `Server.GetMyRank`?
\x1b[1msrc/init.luau:9\x1b[0m         \x1b[1;33mwarning\x1b[0m  \x1b[36mmissing-docs\x1b[0m  `Server.Flush` has no description

\x1b[1;31m1 error\x1b[0m, \x1b[1;33m1 warning\x1b[0m
";
        assert_eq!(report.to_text(true), expected);
    }

    #[test]
    fn text_golden_for_a_clean_run() {
        assert_eq!(Report::new().to_text(false), "0 errors, 0 warnings\n");
        assert_eq!(
            Report::new().to_text(true),
            "0 errors, 0 warnings\n",
            "no colour for zero counts"
        );
        let mut covered = Report::new();
        covered.set_coverage(Coverage::from_symbols([("A", true)]), None);
        assert_eq!(
            covered.to_text(false),
            "0 errors, 0 warnings; coverage: 1 of 1 public symbols documented (100.0%)\n"
        );
    }

    #[test]
    fn text_coverage_gate_appears_as_an_error_on_gloss_toml() {
        let mut report = Report::new();
        report.set_coverage(
            Coverage {
                documented: 170,
                total: 197,
                undocumented: Vec::new(),
            },
            Some(90.0),
        );
        let expected = "\
gloss.toml  error  missing-docs  documentation coverage is 86.2% (170 of 197 public symbols), below the minimum of 90%
  help: document 8 more public symbols to reach 90%

1 error, 0 warnings; coverage: 170 of 197 public symbols documented (86.2%, minimum 90%)
";
        assert_eq!(report.to_text(false), expected);
    }

    #[test]
    fn text_indents_multi_line_messages_and_help() {
        let report: Report = [Diagnostic::new(
            Rule::Example,
            "docs/guide/a.md",
            3,
            "example failed\nline 2: unknown global `foo`",
        )
        .with_help("define `foo` first\nor import it")]
        .into_iter()
        .collect();
        let expected = "\
docs/guide/a.md:3  warning  example  example failed
  line 2: unknown global `foo`
  help: define `foo` first
        or import it

0 errors, 1 warning
";
        assert_eq!(report.to_text(false), expected);
    }

    #[test]
    fn json_golden() {
        let mut report = Report::new();
        report.push(
            Diagnostic::new(
                Rule::BrokenLink,
                "docs/guide/intro.md",
                12,
                "`[Server.WaitReady]` does not resolve",
            )
            .with_column(7)
            .with_symbol("Server.WaitReady")
            .with_help("did you mean `Server.WaitUntilReady`?")
            .with_fix(Fix::replace_bytes(
                "docs/guide/intro.md",
                120..138,
                "[Server.WaitUntilReady]",
            )),
        );
        report.push(
            Diagnostic::new(
                Rule::MissingDocs,
                "src/init.luau",
                3,
                "`Server.Flush` has no description",
            )
            .with_symbol("Server.Flush"),
        );
        report.set_coverage(
            Coverage::from_symbols([
                ("Server.Start", true),
                ("Server.Stop", false),
                ("Server.Flush", false),
            ]),
            Some(30.0),
        );
        let expected = r#"{
  "version": 1,
  "diagnostics": [
    {
      "rule": "broken-link",
      "level": "deny",
      "file": "docs/guide/intro.md",
      "line": 12,
      "column": 7,
      "symbol": "Server.WaitReady",
      "message": "`[Server.WaitReady]` does not resolve",
      "help": "did you mean `Server.WaitUntilReady`?",
      "fix": {
        "file": "docs/guide/intro.md",
        "range": {
          "kind": "bytes",
          "start": 120,
          "end": 138
        },
        "replacement": "[Server.WaitUntilReady]"
      }
    },
    {
      "rule": "missing-docs",
      "level": "warn",
      "file": "src/init.luau",
      "line": 3,
      "column": null,
      "symbol": "Server.Flush",
      "message": "`Server.Flush` has no description",
      "help": null,
      "fix": null
    }
  ],
  "summary": {
    "errors": 1,
    "warnings": 1,
    "baselined": 0
  },
  "coverage": {
    "documented": 1,
    "total": 3,
    "percent": 33.3,
    "minimum": 30.0,
    "undocumented": [
      "Server.Flush",
      "Server.Stop"
    ]
  }
}
"#;
        assert_eq!(report.to_json(), expected);
        let parsed: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
        assert_eq!(parsed["diagnostics"][0]["fix"]["range"]["kind"], "bytes");
    }

    #[test]
    fn json_golden_for_a_clean_run() {
        let expected = r#"{
  "version": 1,
  "diagnostics": [],
  "summary": {
    "errors": 0,
    "warnings": 0,
    "baselined": 0
  },
  "coverage": null
}
"#;
        assert_eq!(Report::new().to_json(), expected);
    }

    #[test]
    fn json_counts_baselined_findings() {
        let parsed: serde_json::Value = serde_json::from_str(&sample().to_json()).unwrap();
        assert_eq!(
            parsed["summary"],
            serde_json::json!({"errors": 3, "warnings": 1, "baselined": 2})
        );
        assert_eq!(parsed["diagnostics"].as_array().unwrap().len(), 4);
        assert_eq!(parsed["coverage"]["percent"], 91.8);
    }

    #[test]
    fn github_golden() {
        let expected = "\
::error file=docs/api/Server.md,line=340,title=orphan-doc::`Server.GetRank` does not exist%0Ahelp: did you mean `Server.GetMyRank`?
::error file=src/Broken.luau,title=parse-error::unexpected token `)`
::error file=src/Internal/Signal.luau,line=148,col=5,title=param-mismatch::`Signal.Connect` documents `handler`; the parameter is `fn`
::warning file=src/init.luau,line=934,title=missing-docs::exported type `ValueType` has no description
3 errors, 1 warning, 2 baselined; coverage: 181 of 197 public symbols documented (91.8%, minimum 90%)
";
        assert_eq!(sample().to_github(), expected);
    }

    #[test]
    fn github_escapes_messages_and_properties() {
        let report: Report = [Diagnostic::new(
            Rule::MissingDocs,
            "src/odd,name:v2.luau",
            7,
            "100% sure\r\nsecond line",
        )
        .with_column(2)
        .with_help("a, b: c")]
        .into_iter()
        .collect();
        let expected = "\
::warning file=src/odd%2Cname%3Av2.luau,line=7,col=2,title=missing-docs::100%25 sure%0D%0Asecond line%0Ahelp: a, b: c
0 errors, 1 warning
";
        assert_eq!(report.to_github(), expected);
        assert_eq!(escape_data("50%\n"), "50%25%0A");
        assert_eq!(escape_property("a:b,c%\r"), "a%3Ab%2Cc%25%0D");
    }

    #[test]
    fn github_golden_for_a_clean_run() {
        assert_eq!(Report::new().to_github(), "0 errors, 0 warnings\n");
    }

    #[test]
    fn formats_parse_and_display() {
        for format in Format::ALL {
            assert_eq!(format.to_string().parse::<Format>(), Ok(format));
        }
        assert_eq!(Format::default(), Format::Text);
        assert_eq!(
            "jsno".parse::<Format>().unwrap_err().to_string(),
            "unknown output format `jsno`; did you mean `json`?"
        );
        assert_eq!(
            "GitHub"
                .parse::<Format>()
                .unwrap_err()
                .suggestion
                .as_deref(),
            Some("github")
        );
        assert_eq!(
            "sarif".parse::<Format>().unwrap_err().to_string(),
            "unknown output format `sarif`; expected `text`, `json` or `github`"
        );
    }

    #[test]
    fn color_needs_a_terminal_and_no_no_color() {
        assert!(color_wanted(true, None));
        assert!(
            color_wanted(true, Some(OsString::new())),
            "an empty NO_COLOR does not count"
        );
        assert!(!color_wanted(true, Some(OsString::from("1"))));
        assert!(!color_wanted(false, None));
    }
}
