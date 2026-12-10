//! Baselines: findings recorded so that only new ones fail CI.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::diagnostic::{normalize_path, report_order};
use crate::{Diagnostic, Level};

/// What identifies a finding across runs: rule, file, symbol and message, never its position.
/// Runs of digits in the message become `#` unless they continue a name (`Vector3`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fingerprint {
    /// The file, relative to the project root, with `/` separators.
    pub file: String,
    /// The rule id.
    pub rule: String,
    /// The symbol, if the finding names one.
    pub symbol: Option<String>,
    /// The message with its numbers replaced by `#`.
    pub message: String,
}

/// Findings that existed when the baseline was recorded, counted as a multiset.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Baseline {
    entries: BTreeMap<Fingerprint, usize>,
}

/// The result of [`Baseline::filter`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filtered<'a> {
    /// Findings the baseline does not cover, in report order (file, line, rule).
    pub new: Vec<&'a Diagnostic>,
    /// How many findings the baseline covered.
    pub baselined: usize,
}

/// A baseline file that could not be read, written or understood.
#[derive(Debug)]
#[non_exhaustive]
pub enum BaselineError {
    /// The file could not be read.
    Read {
        /// The baseline file.
        path: PathBuf,
        /// Why reading failed.
        source: io::Error,
    },
    /// The file could not be written.
    Write {
        /// The baseline file.
        path: PathBuf,
        /// Why writing failed.
        source: io::Error,
    },
    /// The text is not a baseline this version of gloss can read.
    Invalid {
        /// The baseline file, when the text came from one.
        path: Option<PathBuf>,
        /// What is wrong with it.
        reason: String,
    },
}

impl fmt::Display for BaselineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BaselineError::Read { path, source } => {
                write!(
                    f,
                    "could not read the baseline file `{}`: {source}",
                    path.display()
                )
            }
            BaselineError::Write { path, source } => {
                write!(
                    f,
                    "could not write the baseline file `{}`: {source}",
                    path.display()
                )
            }
            BaselineError::Invalid {
                path: Some(path),
                reason,
            } => write!(f, "`{}` is not a usable baseline: {reason}", path.display()),
            BaselineError::Invalid { path: None, reason } => {
                write!(f, "not a usable baseline: {reason}")
            }
        }
    }
}

impl std::error::Error for BaselineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            BaselineError::Read { source, .. } | BaselineError::Write { source, .. } => {
                Some(source)
            }
            BaselineError::Invalid { .. } => None,
        }
    }
}

/// The on-disk layout, for reading.
#[derive(Deserialize)]
struct FileIn {
    #[serde(default)]
    findings: Vec<EntryIn>,
}

#[derive(Deserialize)]
struct EntryIn {
    file: String,
    rule: String,
    #[serde(default)]
    symbol: Option<String>,
    message: String,
    #[serde(default = "one")]
    count: usize,
}

fn one() -> usize {
    1
}

/// The on-disk layout, for writing.
#[derive(Serialize)]
struct FileOut<'a> {
    version: u32,
    findings: Vec<EntryOut<'a>>,
}

#[derive(Serialize)]
struct EntryOut<'a> {
    file: &'a str,
    rule: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    symbol: Option<&'a str>,
    message: &'a str,
    count: usize,
}

impl Baseline {
    /// The format version written to, and required in, baseline files.
    pub const VERSION: u32 = 1;

    /// An empty baseline.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records every finding of a run, such as [`Report::findings`](crate::Report::findings),
    /// except those at [`Level::Allow`].
    pub fn from_diagnostics<'a, I>(diagnostics: I) -> Self
    where
        I: IntoIterator<Item = &'a Diagnostic>,
    {
        let mut entries = BTreeMap::new();
        for diagnostic in diagnostics {
            if diagnostic.level != Level::Allow {
                *entries.entry(diagnostic.fingerprint()).or_insert(0) += 1;
            }
        }
        Baseline { entries }
    }

    /// Reads a baseline file; a missing one is a [`BaselineError::Read`] whose source is
    /// [`NotFound`](io::ErrorKind::NotFound).
    pub fn load(path: impl AsRef<Path>) -> Result<Self, BaselineError> {
        let path = path.as_ref();
        let json = fs::read_to_string(path).map_err(|source| BaselineError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        parse(&json, Some(path))
    }

    /// Writes the baseline file, creating its directory if needed.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), BaselineError> {
        let path = path.as_ref();
        let write_error = |source| BaselineError::Write {
            path: path.to_path_buf(),
            source,
        };
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            fs::create_dir_all(dir).map_err(write_error)?;
        }
        fs::write(path, self.to_json()).map_err(write_error)
    }

    /// Parses the JSON of a baseline file.
    pub fn from_json(json: &str) -> Result<Self, BaselineError> {
        parse(json, None)
    }

    /// The baseline file's JSON: versioned, sorted and pretty-printed, with a final newline.
    pub fn to_json(&self) -> String {
        let file = FileOut {
            version: Self::VERSION,
            findings: self
                .entries
                .iter()
                .map(|(print, &count)| EntryOut {
                    file: &print.file,
                    rule: &print.rule,
                    symbol: print.symbol.as_deref(),
                    message: &print.message,
                    count,
                })
                .collect(),
        };
        let mut json = serde_json::to_string_pretty(&file).expect("a baseline always serializes");
        json.push('\n');
        json
    }

    /// How many findings the baseline records, counting repeats.
    pub fn len(&self) -> usize {
        self.entries.values().sum()
    }

    /// Whether the baseline records no findings.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Splits `diagnostics` into findings the baseline does not cover and a count of those it
    /// does. Of more copies than recorded, the last in report order are new.
    pub fn filter<'a, I>(&self, diagnostics: I) -> Filtered<'a>
    where
        I: IntoIterator<Item = &'a Diagnostic>,
    {
        let mut sorted: Vec<&'a Diagnostic> = diagnostics.into_iter().collect();
        sorted.sort_by(|a, b| report_order(a, b));
        let mut remaining = self.entries.clone();
        let mut new = Vec::new();
        let mut baselined = 0;
        for diagnostic in sorted {
            match remaining.get_mut(&diagnostic.fingerprint()) {
                Some(count) if *count > 0 => {
                    *count -= 1;
                    baselined += 1;
                }
                _ => new.push(diagnostic),
            }
        }
        Filtered { new, baselined }
    }
}

fn parse(json: &str, path: Option<&Path>) -> Result<Baseline, BaselineError> {
    let invalid = |reason: String| BaselineError::Invalid {
        path: path.map(Path::to_path_buf),
        reason,
    };
    let value: serde_json::Value = serde_json::from_str(json)
        .map_err(|err| invalid(format!("it is not valid JSON ({err})")))?;
    let Some(object) = value.as_object() else {
        return Err(invalid("it is not a JSON object".into()));
    };
    let supported = u64::from(Baseline::VERSION);
    match object.get("version") {
        None => return Err(invalid("it has no `version` field".into())),
        Some(version) if version.as_u64() == Some(supported) => {}
        Some(version) if version.as_u64().is_some_and(|v| v > supported) => {
            return Err(invalid(format!(
                "it uses format version {version}, but this version of gloss reads version \
                 {supported}; upgrade gloss"
            )));
        }
        Some(version) => {
            return Err(invalid(format!(
                "format version {version} is not supported; this version of gloss reads \
                 version {supported}"
            )));
        }
    }
    let file: FileIn = serde_json::from_value(value)
        .map_err(|err| invalid(format!("its findings are malformed ({err})")))?;
    let mut entries = BTreeMap::new();
    for entry in file.findings.into_iter().filter(|entry| entry.count > 0) {
        let print = Fingerprint {
            file: normalize_path(&entry.file),
            rule: entry.rule,
            symbol: entry.symbol,
            message: normalize_message(&entry.message),
        };
        *entries.entry(print).or_insert(0) += entry.count;
    }
    Ok(Baseline { entries })
}

/// Replaces each run of ASCII digits with `#`, unless it continues a name.
pub(crate) fn normalize_message(message: &str) -> String {
    let mut normalized = String::with_capacity(message.len());
    let mut previous: Option<char> = None;
    let mut chars = message.chars().peekable();
    while let Some(c) = chars.next() {
        let continues_name = previous.is_some_and(|p| p.is_alphanumeric() || p == '_');
        if c.is_ascii_digit() && !continues_name {
            while chars.next_if(char::is_ascii_digit).is_some() {}
            normalized.push('#');
        } else {
            normalized.push(c);
        }
        previous = Some(c);
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rule;

    fn missing(line: u32, symbol: &str) -> Diagnostic {
        Diagnostic::new(
            Rule::MissingDocs,
            "src/init.luau",
            line,
            format!("`{symbol}` has no description"),
        )
        .with_symbol(symbol)
    }

    /// A fresh directory under the system temp dir, removed when dropped.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("gloss-check-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn digits_are_normalised_except_inside_names() {
        assert_eq!(
            normalize_message("16 exported types undocumented"),
            "# exported types undocumented"
        );
        assert_eq!(
            normalize_message("coverage 91.9% of 197"),
            "coverage #.#% of #"
        );
        assert_eq!(
            normalize_message("first documented at Server.md:212"),
            "first documented at Server.md:#"
        );
        assert_eq!(
            normalize_message("`Vector3.new` is not exported"),
            "`Vector3.new` is not exported"
        );
        assert_eq!(normalize_message("utf8 and v2_1"), "utf8 and v2_1");
        assert_eq!(normalize_message("(-12)"), "(-#)");
        assert_eq!(normalize_message("no digits"), "no digits");
    }

    #[test]
    fn fingerprints_ignore_position_level_help_and_fix() {
        let a = missing(10, "Server.Flush");
        let b = missing(99, "Server.Flush")
            .with_column(4)
            .with_level(Level::Deny)
            .with_help("add a description")
            .with_fix(crate::Fix::replace_bytes("src/init.luau", 0..0, "--- x\n"));
        assert_eq!(a.fingerprint(), b.fingerprint());
        assert_eq!(
            a.fingerprint(),
            Fingerprint {
                file: "src/init.luau".into(),
                rule: "missing-docs".into(),
                symbol: Some("Server.Flush".into()),
                message: "`Server.Flush` has no description".into(),
            }
        );
    }

    #[test]
    fn fingerprints_keep_rule_file_symbol_and_message() {
        let base = missing(1, "Server.Flush");
        let other_rule = Diagnostic {
            rule: Rule::ParamMismatch,
            ..base.clone()
        };
        let other_file = Diagnostic {
            file: "src/other.luau".into(),
            ..base.clone()
        };
        let other_symbol = base.clone().with_symbol("Server.Start");
        let other_message = Diagnostic {
            message: "something else".into(),
            ..base.clone()
        };
        for other in [other_rule, other_file, other_symbol, other_message] {
            assert_ne!(base.fingerprint(), other.fingerprint());
        }
    }

    #[test]
    fn line_shifts_and_changed_counts_stay_baselined() {
        let old = Diagnostic::new(
            Rule::MissingDocs,
            "src/init.luau",
            934,
            "16 exported types have no description",
        );
        let baseline = Baseline::from_diagnostics([&old]);
        let new = Diagnostic::new(
            Rule::MissingDocs,
            "src/init.luau",
            951,
            "17 exported types have no description",
        );
        let filtered = baseline.filter([&new]);
        assert_eq!(filtered.baselined, 1);
        assert!(filtered.new.is_empty());
    }

    #[test]
    fn multiset_two_recorded_three_current_one_new() {
        let baseline = Baseline::from_diagnostics(&[missing(10, "A"), missing(20, "A")]);
        assert_eq!(baseline.len(), 2);
        let current = [missing(30, "A"), missing(5, "A"), missing(15, "A")];
        let filtered = baseline.filter(&current);
        assert_eq!(filtered.baselined, 2);
        assert_eq!(
            filtered.new,
            vec![&current[0]],
            "the last in report order is new"
        );
    }

    #[test]
    fn fewer_current_findings_than_recorded_is_fine() {
        let baseline =
            Baseline::from_diagnostics(&[missing(1, "A"), missing(2, "A"), missing(3, "B")]);
        let current = [missing(7, "A")];
        let filtered = baseline.filter(&current);
        assert_eq!((filtered.new.len(), filtered.baselined), (0, 1));
    }

    #[test]
    fn unrecorded_findings_are_new_and_sorted() {
        let baseline = Baseline::from_diagnostics(&[missing(1, "A")]);
        let current = [
            missing(9, "C"),
            Diagnostic::new(Rule::OrphanDoc, "docs/api/A.md", 3, "gone"),
            missing(1, "A"),
            missing(2, "B"),
        ];
        let filtered = baseline.filter(&current);
        assert_eq!(filtered.baselined, 1);
        let new: Vec<_> = filtered.new.iter().map(|d| d.location()).collect();
        assert_eq!(
            new,
            ["docs/api/A.md:3", "src/init.luau:2", "src/init.luau:9"]
        );
    }

    #[test]
    fn allowed_findings_are_not_recorded() {
        let allowed = missing(1, "A").with_level(Level::Allow);
        let baseline = Baseline::from_diagnostics([&allowed]);
        assert!(baseline.is_empty());
        assert_eq!(baseline.len(), 0);
    }

    #[test]
    fn golden_json_is_versioned_sorted_and_readable() {
        let diagnostics = [
            missing(40, "Server.Start"),
            Diagnostic::new(
                Rule::ParseError,
                "src/Broken.luau",
                0,
                "unexpected token at line 3",
            ),
            missing(12, "Server.Flush"),
            missing(13, "Server.Flush"),
            Diagnostic::new(
                Rule::OrphanDoc,
                "docs/api/Server.md",
                340,
                "`Server.GetRank` does not exist",
            )
            .with_symbol("Server.GetRank"),
        ];
        let expected = r#"{
  "version": 1,
  "findings": [
    {
      "file": "docs/api/Server.md",
      "rule": "orphan-doc",
      "symbol": "Server.GetRank",
      "message": "`Server.GetRank` does not exist",
      "count": 1
    },
    {
      "file": "src/Broken.luau",
      "rule": "parse-error",
      "message": "unexpected token at line #",
      "count": 1
    },
    {
      "file": "src/init.luau",
      "rule": "missing-docs",
      "symbol": "Server.Flush",
      "message": "`Server.Flush` has no description",
      "count": 2
    },
    {
      "file": "src/init.luau",
      "rule": "missing-docs",
      "symbol": "Server.Start",
      "message": "`Server.Start` has no description",
      "count": 1
    }
  ]
}
"#;
        let baseline = Baseline::from_diagnostics(&diagnostics);
        assert_eq!(baseline.to_json(), expected);
        assert_eq!(Baseline::from_json(expected).unwrap(), baseline);
    }

    #[test]
    fn empty_baseline_json() {
        assert_eq!(
            Baseline::new().to_json(),
            "{\n  \"version\": 1,\n  \"findings\": []\n}\n"
        );
    }

    #[test]
    fn reading_is_lenient_about_hand_edits() {
        let json = r##"{"version": 1, "findings": [
            {"file": ".\\src\\init.luau", "rule": "missing-docs", "message": "16 undocumented"},
            {"file": "src/init.luau", "rule": "missing-docs", "message": "# undocumented", "count": 2},
            {"file": "src/init.luau", "rule": "missing-docs", "message": "ignored", "count": 0},
            {"file": "src/x.luau", "rule": "some-future-rule", "message": "kept"}
        ]}"##;
        let baseline = Baseline::from_json(json).unwrap();
        assert_eq!(
            baseline.len(),
            4,
            "1 + 2 merged, the zero dropped, the unknown rule kept"
        );
        let current = Diagnostic::new(Rule::MissingDocs, "src/init.luau", 1, "3 undocumented");
        assert_eq!(baseline.filter([&current]).baselined, 1);
    }

    #[test]
    fn unusable_json_is_explained() {
        let reason = |json: &str| match Baseline::from_json(json).unwrap_err() {
            BaselineError::Invalid { reason, path: None } => reason,
            other => panic!("unexpected {other:?}"),
        };
        assert!(reason("{").starts_with("it is not valid JSON"));
        assert_eq!(reason("[]"), "it is not a JSON object");
        assert_eq!(reason(r#"{"findings": []}"#), "it has no `version` field");
        assert_eq!(
            reason(r#"{"version": 2, "findings": []}"#),
            "it uses format version 2, but this version of gloss reads version 1; upgrade gloss"
        );
        assert_eq!(
            reason(r#"{"version": "1", "findings": []}"#),
            "format version \"1\" is not supported; this version of gloss reads version 1"
        );
        assert!(
            reason(r#"{"version": 1, "findings": [{"file": "a"}]}"#)
                .starts_with("its findings are malformed")
        );
        assert_eq!(
            Baseline::from_json("[]").unwrap_err().to_string(),
            "not a usable baseline: it is not a JSON object"
        );
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = TempDir::new("baseline-roundtrip");
        let path = dir.0.join("ci").join("gloss-baseline.json");
        let baseline =
            Baseline::from_diagnostics(&[missing(1, "A"), missing(2, "A"), missing(3, "B")]);
        baseline.save(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), baseline.to_json());
        assert_eq!(Baseline::load(&path).unwrap(), baseline);
    }

    #[test]
    fn load_errors_name_the_file() {
        let dir = TempDir::new("baseline-errors");
        let missing_file = dir.0.join("nope.json");
        let err = Baseline::load(&missing_file).unwrap_err();
        assert!(
            matches!(&err, BaselineError::Read { source, .. } if source.kind() == io::ErrorKind::NotFound)
        );
        assert!(
            err.to_string()
                .starts_with("could not read the baseline file `"),
            "{err}"
        );
        assert!(std::error::Error::source(&err).is_some());

        fs::create_dir_all(&dir.0).unwrap();
        let bad = dir.0.join("bad.json");
        fs::write(&bad, "[]").unwrap();
        let err = Baseline::load(&bad).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "`{}` is not a usable baseline: it is not a JSON object",
                bad.display()
            )
        );
    }
}
