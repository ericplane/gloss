//! The [`Report`]: what one run found, its summary and its exit code.

use serde::Serialize;

use crate::diagnostic::report_order;
use crate::output;
use crate::{Baseline, Coverage, Diagnostic, Format, Level};

/// Everything one `gloss check` run found, ready to render. The baseline applies when the
/// report is read, so calls can come in any order.
#[derive(Debug, Clone, Default)]
pub struct Report {
    findings: Vec<Diagnostic>,
    baseline: Option<Baseline>,
    coverage: Option<Coverage>,
    minimum_coverage: Option<f64>,
    /// The failed coverage minimum, kept apart so the baseline never hides it.
    threshold: Option<Diagnostic>,
}

/// The counts in a report's summary line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct Summary {
    /// Reported findings at [`Level::Deny`], including a failed coverage minimum.
    pub errors: usize,
    /// Reported findings at [`Level::Warn`].
    pub warnings: usize,
    /// Findings not reported because the baseline records them.
    pub baselined: usize,
}

/// A report as rendered: the reported diagnostics in order, and their counts.
pub(crate) struct View<'a> {
    pub(crate) diagnostics: Vec<&'a Diagnostic>,
    pub(crate) summary: Summary,
}

impl Report {
    /// The format version of [`Report::to_json`].
    pub const JSON_VERSION: u32 = 1;

    /// An empty report.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a finding, unless it is at [`Level::Allow`].
    pub fn push(&mut self, diagnostic: Diagnostic) {
        if diagnostic.level != Level::Allow {
            self.findings.push(diagnostic);
        }
    }

    /// Sets the baseline; findings it records are counted as baselined, not reported.
    pub fn set_baseline(&mut self, baseline: Baseline) {
        self.baseline = Some(baseline);
    }

    /// Sets the coverage and minimum; a failed minimum is an error the baseline never hides.
    pub fn set_coverage(&mut self, coverage: Coverage, minimum: Option<f64>) {
        self.threshold = minimum.and_then(|minimum| coverage.check_threshold(minimum));
        self.coverage = Some(coverage);
        self.minimum_coverage = minimum;
    }

    /// Every finding pushed, in push order, before the baseline and without the coverage
    /// error: what [`Baseline::from_diagnostics`] should record.
    pub fn findings(&self) -> &[Diagnostic] {
        &self.findings
    }

    /// The findings the baseline does not record, plus any coverage error, in report order.
    pub fn diagnostics(&self) -> Vec<&Diagnostic> {
        self.view().diagnostics
    }

    /// The coverage, if it was set.
    pub fn coverage(&self) -> Option<&Coverage> {
        self.coverage.as_ref()
    }

    /// The minimum coverage, in percent, if one was set.
    pub fn minimum_coverage(&self) -> Option<f64> {
        self.minimum_coverage
    }

    /// Counts of errors, warnings and baselined findings.
    pub fn summary(&self) -> Summary {
        self.view().summary
    }

    /// Whether any error, or with `deny_warnings` any warning, is reported.
    pub fn failed(&self, deny_warnings: bool) -> bool {
        let summary = self.summary();
        summary.errors > 0 || (deny_warnings && summary.warnings > 0)
    }

    /// The process exit code: 1 if the check [failed](Report::failed), otherwise 0.
    pub fn exit_code(&self, deny_warnings: bool) -> u8 {
        u8::from(self.failed(deny_warnings))
    }

    /// Renders the report in `format`; `color` applies to [`Format::Text`] only.
    pub fn render(&self, format: Format, color: bool) -> String {
        match format {
            Format::Text => self.to_text(color),
            Format::Json => self.to_json(),
            Format::Github => self.to_github(),
        }
    }

    /// Aligned text for a terminal, coloured with `color`, ending with a summary line.
    pub fn to_text(&self, color: bool) -> String {
        output::text(self, color)
    }

    /// Versioned, pretty-printed JSON for tools: the diagnostics, summary and coverage.
    pub fn to_json(&self) -> String {
        output::json(self)
    }

    /// GitHub Actions workflow commands, one annotation per diagnostic, then the summary line.
    pub fn to_github(&self) -> String {
        output::github(self)
    }

    /// The reported diagnostics, in order, with their counts.
    pub(crate) fn view(&self) -> View<'_> {
        let (mut diagnostics, baselined) = match &self.baseline {
            Some(baseline) => {
                let filtered = baseline.filter(&self.findings);
                (filtered.new, filtered.baselined)
            }
            None => (self.findings.iter().collect(), 0),
        };
        diagnostics.extend(self.threshold.as_ref());
        diagnostics.sort_by(|a, b| report_order(a, b));
        let count = |level| diagnostics.iter().filter(|d| d.level == level).count();
        let summary = Summary {
            errors: count(Level::Deny),
            warnings: count(Level::Warn),
            baselined,
        };
        View {
            diagnostics,
            summary,
        }
    }
}

impl Extend<Diagnostic> for Report {
    /// Pushes each finding, as [`Report::push`] does.
    fn extend<I: IntoIterator<Item = Diagnostic>>(&mut self, diagnostics: I) {
        for diagnostic in diagnostics {
            self.push(diagnostic);
        }
    }
}

impl FromIterator<Diagnostic> for Report {
    fn from_iter<I: IntoIterator<Item = Diagnostic>>(diagnostics: I) -> Self {
        let mut report = Report::new();
        report.extend(diagnostics);
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rule;

    fn finding(rule: Rule, file: &str, line: u32) -> Diagnostic {
        Diagnostic::new(rule, file, line, format!("{rule} at {line}"))
    }

    #[test]
    fn allowed_findings_are_dropped() {
        let mut report = Report::new();
        report.push(finding(Rule::RedundantTag, "src/a.luau", 1));
        report.push(finding(Rule::MissingDocs, "src/a.luau", 2).with_level(Level::Allow));
        report.push(finding(Rule::MissingDocs, "src/a.luau", 3));
        assert_eq!(report.findings().len(), 1);
        assert_eq!(
            report.summary(),
            Summary {
                errors: 0,
                warnings: 1,
                baselined: 0
            }
        );
    }

    #[test]
    fn diagnostics_are_sorted_whatever_the_push_order() {
        let list = [
            finding(Rule::OrphanDoc, "src/b.luau", 1),
            finding(Rule::MissingDocs, "src/a.luau", 9),
            finding(Rule::BrokenLink, "src/a.luau", 9),
            finding(Rule::ParseError, "src/a.luau", 0),
        ];
        let forward: Report = list.iter().cloned().collect();
        let backward: Report = list.iter().rev().cloned().collect();
        let order = |report: &Report| {
            report
                .diagnostics()
                .iter()
                .map(|d| format!("{} {}", d.location(), d.rule))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            order(&forward),
            [
                "src/a.luau parse-error",
                "src/a.luau:9 broken-link",
                "src/a.luau:9 missing-docs",
                "src/b.luau:1 orphan-doc"
            ]
        );
        assert_eq!(order(&forward), order(&backward));
        assert_eq!(forward.to_text(false), backward.to_text(false));
    }

    #[test]
    fn baseline_hides_recorded_findings_in_any_call_order() {
        let old = finding(Rule::OrphanDoc, "docs/a.md", 4);
        let new = finding(Rule::OrphanDoc, "docs/b.md", 4);
        let baseline = Baseline::from_diagnostics([&old]);

        let mut before = Report::new();
        before.set_baseline(baseline.clone());
        before.extend([old.clone(), new.clone()]);

        let mut after = Report::new();
        after.extend([old.clone(), new.clone()]);
        after.set_baseline(baseline);

        for report in [&before, &after] {
            assert_eq!(report.diagnostics(), [&new]);
            assert_eq!(
                report.summary(),
                Summary {
                    errors: 1,
                    warnings: 0,
                    baselined: 1
                }
            );
            assert_eq!(
                report.findings(),
                [old.clone(), new.clone()],
                "findings stay unfiltered"
            );
        }
    }

    #[test]
    fn coverage_minimum_adds_an_error_the_baseline_cannot_hide() {
        let coverage = Coverage::from_symbols([("A", true), ("B", false)]);
        let gate = coverage.check_threshold(90.0).unwrap();
        let mut report = Report::new();
        report.set_coverage(coverage.clone(), Some(90.0));
        report.set_baseline(Baseline::from_diagnostics([&gate]));
        assert_eq!(report.diagnostics(), [&gate]);
        assert_eq!(
            report.summary(),
            Summary {
                errors: 1,
                warnings: 0,
                baselined: 0
            }
        );
        assert!(
            report.findings().is_empty(),
            "the gate is not a finding to record"
        );
        assert_eq!(report.exit_code(false), 1);
        assert_eq!(report.coverage(), Some(&coverage));
        assert_eq!(report.minimum_coverage(), Some(90.0));
    }

    #[test]
    fn coverage_without_a_minimum_or_meeting_it_adds_nothing() {
        let mut report = Report::new();
        report.set_coverage(Coverage::from_symbols([("A", false)]), None);
        assert!(report.diagnostics().is_empty());
        report.set_coverage(Coverage::from_symbols([("A", true)]), Some(100.0));
        assert!(report.diagnostics().is_empty());
        assert_eq!(report.exit_code(true), 0);
    }

    #[test]
    fn exit_codes() {
        let empty = Report::new();
        assert_eq!((empty.exit_code(false), empty.exit_code(true)), (0, 0));

        let warnings: Report = [finding(Rule::MissingDocs, "a", 1)].into_iter().collect();
        assert_eq!(
            (warnings.exit_code(false), warnings.exit_code(true)),
            (0, 1)
        );

        let errors: Report = [finding(Rule::OrphanDoc, "a", 1)].into_iter().collect();
        assert_eq!((errors.exit_code(false), errors.exit_code(true)), (1, 1));
        assert!(errors.failed(false));

        let mut baselined: Report = [
            finding(Rule::OrphanDoc, "a", 1),
            finding(Rule::MissingDocs, "a", 2),
        ]
        .into_iter()
        .collect();
        baselined.set_baseline(Baseline::from_diagnostics(baselined.findings()));
        assert_eq!(
            (baselined.exit_code(false), baselined.exit_code(true)),
            (0, 0)
        );
        assert_eq!(baselined.summary().baselined, 2);
    }
}
