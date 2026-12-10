//! Documentation coverage.

use serde::{Deserialize, Serialize};

use crate::{CONFIG_FILE, Diagnostic, Level, Rule};

/// How many public symbols are documented.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coverage {
    /// Public symbols that have a description.
    pub documented: usize,
    /// All public symbols.
    pub total: usize,
    /// The public symbols that have no description, in the order they were recorded.
    pub undocumented: Vec<String>,
}

impl Coverage {
    /// No symbols yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Counts one public symbol.
    pub fn record(&mut self, symbol: impl Into<String>, documented: bool) {
        self.total += 1;
        if documented {
            self.documented += 1;
        } else {
            self.undocumented.push(symbol.into());
        }
    }

    /// Counts every `(symbol, documented)` pair.
    pub fn from_symbols<I, S>(symbols: I) -> Self
    where
        I: IntoIterator<Item = (S, bool)>,
        S: Into<String>,
    {
        let mut coverage = Coverage::new();
        for (symbol, documented) in symbols {
            coverage.record(symbol, documented);
        }
        coverage
    }

    /// The documented share, from 0 to 100; 100 when there are no public symbols.
    pub fn percent(&self) -> f64 {
        percent(self.documented, self.total)
    }

    /// Whether at least `minimum` percent of public symbols are documented.
    pub fn meets(&self, minimum: f64) -> bool {
        meets(self.documented, self.total, minimum)
    }

    /// The `missing-docs` error for coverage below `minimum` percent; `None` when met or NaN.
    /// A gate, not a finding: do not pass it through `CheckConfig::apply` or a baseline.
    pub fn check_threshold(&self, minimum: f64) -> Option<Diagnostic> {
        if minimum.is_nan() || self.meets(minimum) {
            return None;
        }
        let needed = self.needed_for(minimum);
        let minimum = format_number(minimum);
        let message = format!(
            "documentation coverage is {}% ({} of {} public symbols), below the minimum of {minimum}%",
            display_percent(self),
            self.documented,
            self.total,
        );
        let help = format!(
            "document {needed} more public symbol{} to reach {minimum}%",
            if needed == 1 { "" } else { "s" }
        );
        Some(
            Diagnostic::new(Rule::MissingDocs, CONFIG_FILE, 0, message)
                .with_level(Level::Deny)
                .with_help(help),
        )
    }

    /// How many more symbols must be documented to meet `minimum`.
    fn needed_for(&self, minimum: f64) -> usize {
        let target = (minimum / 100.0 * self.total as f64).ceil();
        let mut needed = (target.max(0.0) as usize).saturating_sub(self.documented);
        // Correct for floating-point error in `target` using the same test as `meets`.
        while needed > 0 && meets(self.documented + needed - 1, self.total, minimum) {
            needed -= 1;
        }
        while self.documented + needed < self.total
            && !meets(self.documented + needed, self.total, minimum)
        {
            needed += 1;
        }
        needed
    }
}

fn percent(documented: usize, total: usize) -> f64 {
    if total == 0 {
        100.0
    } else {
        documented as f64 * 100.0 / total as f64
    }
}

fn meets(documented: usize, total: usize, minimum: f64) -> bool {
    // The tolerance absorbs floating-point error in thresholds such as 33.3.
    total == 0 || percent(documented, total) + 1e-9 >= minimum
}

/// Coverage in tenths of a percent, rounded down: 918 for 91.87%.
pub(crate) fn percent_tenths(coverage: &Coverage) -> u64 {
    if coverage.total == 0 {
        1000
    } else {
        (coverage.documented as u128 * 1000 / coverage.total as u128) as u64
    }
}

/// Coverage as shown to people: one decimal place, rounded down, such as `91.8`.
pub(crate) fn display_percent(coverage: &Coverage) -> String {
    let tenths = percent_tenths(coverage);
    format!("{}.{}", tenths / 10, tenths % 10)
}

/// A config number as people write it: `90` rather than `90.0`, but `92.5` as is.
pub(crate) fn format_number(number: f64) -> String {
    if number.fract() == 0.0 && number.abs() < 1e15 {
        format!("{}", number as i64)
    } else {
        format!("{number}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coverage(documented: usize, total: usize) -> Coverage {
        Coverage::from_symbols((0..total).map(|i| (format!("S{i}"), i < documented)))
    }

    #[test]
    fn percent_and_display() {
        assert_eq!(coverage(181, 197).percent(), 181.0 * 100.0 / 197.0);
        assert_eq!(display_percent(&coverage(181, 197)), "91.8");
        assert_eq!(
            display_percent(&coverage(2, 3)),
            "66.6",
            "truncated, not rounded"
        );
        assert_eq!(display_percent(&coverage(999, 1000)), "99.9");
        assert_eq!(
            display_percent(&coverage(9995, 10000)),
            "99.9",
            "never shows 100 when short"
        );
        assert_eq!(display_percent(&coverage(1, 1)), "100.0");
        assert_eq!(display_percent(&coverage(0, 4)), "0.0");
    }

    #[test]
    fn an_empty_package_is_fully_documented() {
        let empty = Coverage::new();
        assert_eq!(empty.percent(), 100.0);
        assert_eq!(display_percent(&empty), "100.0");
        assert!(empty.meets(100.0));
        assert_eq!(empty.check_threshold(100.0), None);
    }

    #[test]
    fn meeting_the_minimum_exactly_passes() {
        assert!(coverage(9, 10).meets(90.0));
        assert!(!coverage(8, 10).meets(90.0));
        assert!(coverage(333, 1000).meets(33.3));
        assert!(!coverage(332, 1000).meets(33.3));
        assert!(coverage(10, 10).meets(100.0));
        assert!(!coverage(9995, 10000).meets(100.0));
    }

    #[test]
    fn threshold_diagnostic_golden() {
        let d = coverage(170, 197)
            .check_threshold(90.0)
            .expect("86.2% is below 90%");
        assert_eq!(d.rule, Rule::MissingDocs);
        assert_eq!(d.level, Level::Deny);
        assert_eq!((d.file.as_str(), d.line, d.column), ("gloss.toml", 0, None));
        assert_eq!(d.symbol, None);
        assert_eq!(
            d.message,
            "documentation coverage is 86.2% (170 of 197 public symbols), below the minimum of 90%"
        );
        assert_eq!(
            d.help.as_deref(),
            Some("document 8 more public symbols to reach 90%")
        );
    }

    #[test]
    fn threshold_help_counts_exactly_what_is_needed() {
        // 177 of 197 is 89.8%, 178 is 90.4%.
        assert_eq!(coverage(177, 197).needed_for(90.0), 1);
        assert_eq!(
            coverage(177, 197)
                .check_threshold(90.0)
                .unwrap()
                .help
                .as_deref(),
            Some("document 1 more public symbol to reach 90%")
        );
        assert_eq!(coverage(0, 3).needed_for(100.0), 3);
        assert_eq!(coverage(332, 1000).needed_for(33.3), 1);
        assert_eq!(coverage(0, 8).needed_for(12.5), 1);
        let fractional = coverage(1, 8).check_threshold(92.5).unwrap();
        assert!(
            fractional.message.ends_with("below the minimum of 92.5%"),
            "{}",
            fractional.message
        );
    }

    #[test]
    fn no_diagnostic_when_met_or_nan() {
        assert_eq!(coverage(9, 10).check_threshold(90.0), None);
        assert_eq!(coverage(0, 10).check_threshold(0.0), None);
        assert_eq!(coverage(0, 10).check_threshold(f64::NAN), None);
    }

    #[test]
    fn numbers_are_formatted_as_written() {
        assert_eq!(format_number(90.0), "90");
        assert_eq!(format_number(92.5), "92.5");
        assert_eq!(format_number(0.0), "0");
        assert_eq!(format_number(33.3), "33.3");
    }
}
