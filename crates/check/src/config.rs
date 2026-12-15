//! The `[check]` table of `gloss.toml`.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use toml::Spanned;
use toml::de::{DeTable, DeValue};

use crate::coverage::format_number;
use crate::level::guess_level;
use crate::suggest::{ParseNameError, list, suggest};
use crate::{Diagnostic, Glob, Level, Rule};

/// The project config file; diagnostic paths are relative to its directory.
pub const CONFIG_FILE: &str = "gloss.toml";

/// Keys of `[check]` that are settings rather than rule ids.
const SETTINGS: [&str; 5] = ["coverage", "baseline", "ignore", "deny_warnings", "probe"];

static MODE_NAMES: [&str; 4] = ["off", "names", "typecheck", "run"];

const LEVELS: &str = r#""allow", "warn" and "deny""#;
const MODES: &str = r#""off", "names", "typecheck" and "run""#;
const EXAMPLE_FORMS: &str = r#"`example` takes a mode ("off", "names", "typecheck" or "run"), a level ("allow", "warn" or "deny"), or both, as in example = { mode = "typecheck", level = "deny" }"#;

/// How deeply the `example` rule checks code blocks, each mode adding to the one before.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum ExampleMode {
    /// Examples are not checked; the `example` rule is off.
    Off,
    /// The names an example uses must exist in the package's public API.
    #[default]
    Names,
    /// Examples are type-checked against the package with `luau-lsp analyze`.
    Typecheck,
    /// Examples are type-checked and then run under Lune.
    Run,
}

impl ExampleMode {
    /// Every mode, from least to most thorough.
    pub const ALL: [ExampleMode; 4] = [
        ExampleMode::Off,
        ExampleMode::Names,
        ExampleMode::Typecheck,
        ExampleMode::Run,
    ];

    /// The name used in `gloss.toml`.
    pub const fn as_str(self) -> &'static str {
        match self {
            ExampleMode::Off => "off",
            ExampleMode::Names => "names",
            ExampleMode::Typecheck => "typecheck",
            ExampleMode::Run => "run",
        }
    }
}

impl fmt::Display for ExampleMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

impl FromStr for ExampleMode {
    type Err = ParseNameError;

    /// Parses `"off"`, `"names"`, `"typecheck"` or `"run"`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ExampleMode::ALL
            .into_iter()
            .find(|mode| mode.as_str() == s)
            .ok_or_else(|| ParseNameError::new("example mode", s, &MODE_NAMES))
    }
}

/// Settings from the `[check]` table of `gloss.toml`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CheckConfig {
    /// Levels set in the config; [`CheckConfig::level`] gives the level in force.
    pub levels: BTreeMap<Rule, Level>,
    /// How the `example` rule checks code blocks.
    pub example_mode: ExampleMode,
    /// The minimum documentation coverage, in percent from 0 to 100.
    pub coverage: Option<f64>,
    /// The baseline file, relative to the project root.
    pub baseline: Option<PathBuf>,
    /// Paths to leave out of the check.
    pub ignore: Vec<Glob>,
    /// Whether warnings fail the check as errors do.
    pub deny_warnings: bool,
    /// Whether to run the `[probe]` type probes that the `probe-*` rules read.
    pub probe: bool,
}

impl CheckConfig {
    /// Reads the `[check]` table of a whole `gloss.toml`, or the defaults if it has none.
    /// The error lists every problem in the file.
    pub fn parse(source: &str) -> Result<CheckConfig, ConfigError> {
        parse_document(source, CONFIG_FILE)
    }

    /// Reads and parses a `gloss.toml` file; errors name it as `path` displays.
    pub fn load(path: impl AsRef<Path>) -> Result<CheckConfig, ConfigError> {
        let path = path.as_ref();
        let file = path.display().to_string();
        match std::fs::read_to_string(path) {
            Ok(source) => parse_document(&source, &file),
            Err(err) => Err(ConfigError {
                file,
                problems: vec![ConfigProblem {
                    line: None,
                    column: None,
                    message: format!("could not read the file: {err}"),
                    help: None,
                }],
            }),
        }
    }

    /// The level in force for `rule`; `example` is allowed when its mode is `off`.
    pub fn level(&self, rule: Rule) -> Level {
        if rule == Rule::Example && self.example_mode == ExampleMode::Off {
            return Level::Allow;
        }
        self.levels
            .get(&rule)
            .copied()
            .unwrap_or_else(|| rule.default_level())
    }

    /// Whether `path`, relative to the project root, matches an `ignore` pattern.
    pub fn is_ignored(&self, path: &str) -> bool {
        self.ignore.iter().any(|glob| glob.matches(path))
    }

    /// Gives a finding the configured level; `None` if its rule is allowed or its file ignored.
    pub fn apply(&self, mut diagnostic: Diagnostic) -> Option<Diagnostic> {
        if self.is_ignored(&diagnostic.file) {
            return None;
        }
        diagnostic.level = self.level(diagnostic.rule);
        (diagnostic.level != Level::Allow).then_some(diagnostic)
    }
}

/// Why a `gloss.toml` could not be used: every problem, as `path:line:col: message` lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    /// The config file as messages show it.
    pub file: String,
    /// What is wrong, in source order. Never empty.
    pub problems: Vec<ConfigProblem>,
}

/// One problem in a `gloss.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigProblem {
    /// The 1-based line, when the problem is at a place in the file.
    pub line: Option<u32>,
    /// The 1-based column, in characters.
    pub column: Option<u32>,
    /// What is wrong.
    pub message: String,
    /// How to fix it.
    pub help: Option<String>,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, problem) in self.problems.iter().enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            f.write_str(&self.file)?;
            if let Some(line) = problem.line {
                write!(f, ":{line}")?;
                if let Some(column) = problem.column {
                    write!(f, ":{column}")?;
                }
            }
            write!(f, ": {}", problem.message)?;
            if let Some(help) = &problem.help {
                write!(f, "\n  help: {help}")?;
            }
        }
        Ok(())
    }
}

impl std::error::Error for ConfigError {}

fn parse_document(source: &str, file: &str) -> Result<CheckConfig, ConfigError> {
    let root = DeTable::parse(source).map_err(|err| {
        let (line, column) = err.span().map(|span| line_col(source, span.start)).unzip();
        ConfigError {
            file: file.to_owned(),
            problems: vec![ConfigProblem {
                line,
                column,
                message: format!("invalid TOML: {}", err.message().trim()),
                help: None,
            }],
        }
    })?;
    let mut parser = Parser {
        source,
        problems: Vec::new(),
    };
    let config = match root.get_ref().get("check") {
        Some(check) => parser.check(check),
        None => CheckConfig::default(),
    };
    if parser.problems.is_empty() {
        Ok(config)
    } else {
        parser
            .problems
            .sort_by_key(|problem| (problem.line, problem.column));
        Err(ConfigError {
            file: file.to_owned(),
            problems: parser.problems,
        })
    }
}

type Value<'i> = Spanned<DeValue<'i>>;
type Key<'i> = Spanned<Cow<'i, str>>;

/// Walks the `[check]` table, collecting every problem rather than stopping at the first.
struct Parser<'s> {
    source: &'s str,
    problems: Vec<ConfigProblem>,
}

impl Parser<'_> {
    fn report(&mut self, span: Range<usize>, message: String, help: Option<String>) {
        let (line, column) = line_col(self.source, span.start);
        self.problems.push(ConfigProblem {
            line: Some(line),
            column: Some(column),
            message,
            help,
        });
    }

    fn check(&mut self, check: &Value<'_>) -> CheckConfig {
        let mut config = CheckConfig::default();
        let DeValue::Table(table) = check.get_ref() else {
            self.report(
                check.span(),
                format!("`check` must be a table, not {}", a_type(check.get_ref())),
                Some("put the settings under a [check] header".into()),
            );
            return config;
        };
        for (key, value) in in_source_order(table) {
            let name: &str = key.get_ref();
            match name {
                "coverage" => config.coverage = self.coverage(value),
                "baseline" => config.baseline = self.baseline(value),
                "ignore" => config.ignore = self.ignore(value),
                "deny_warnings" => config.deny_warnings = self.boolean(name, value),
                "probe" => config.probe = self.switch(name, value),
                "example" => self.example(value, &mut config),
                _ => match Rule::from_id(name) {
                    Some(rule) => {
                        if let Some(level) = self.level(name, value) {
                            config.levels.insert(rule, level);
                        }
                    }
                    None => self.unknown_key(name, key.span()),
                },
            }
        }
        config
    }

    fn unknown_key(&mut self, name: &str, span: Range<usize>) {
        let candidates = Rule::ids().iter().chain(&SETTINGS);
        let (message, help) = match suggest(name, candidates) {
            Some(setting) if SETTINGS.contains(&setting.as_str()) => (
                format!("unknown setting `{name}` in [check]"),
                format!("did you mean `{setting}`?"),
            ),
            Some(rule) => (
                format!("unknown rule `{name}` in [check]"),
                format!("did you mean `{rule}`?"),
            ),
            None => (
                format!("unknown rule `{name}` in [check]"),
                format!(
                    "the rules are {}; the settings are {}",
                    list(Rule::ids(), "and"),
                    list(&SETTINGS, "and")
                ),
            ),
        };
        self.report(span, message, Some(help));
    }

    /// A rule's level. `key` names the setting in messages.
    fn level(&mut self, key: &str, value: &Value<'_>) -> Option<Level> {
        match value.get_ref() {
            DeValue::String(text) => match text.parse::<Level>() {
                Ok(level) => Some(level),
                Err(_) => {
                    let help = match guess_level(text) {
                        Some(level) => format!("did you mean \"{level}\"? Levels are {LEVELS}"),
                        None => format!("levels are {LEVELS}"),
                    };
                    self.report(
                        value.span(),
                        format!("unknown level {text:?} for `{key}`"),
                        Some(help),
                    );
                    None
                }
            },
            DeValue::Boolean(on) => {
                let help = if *on {
                    format!(r#"to turn the rule on, write {key} = "warn" or {key} = "deny""#)
                } else {
                    format!(r#"to turn the rule off, write {key} = "allow""#)
                };
                self.report(
                    value.span(),
                    format!("`{key}` takes a level, not a boolean"),
                    Some(help),
                );
                None
            }
            other => {
                self.report(
                    value.span(),
                    format!("`{key}` takes a level, not {}", a_type(other)),
                    Some(format!(r#"write {key} = "allow", "warn" or "deny""#)),
                );
                None
            }
        }
    }

    fn example(&mut self, value: &Value<'_>, config: &mut CheckConfig) {
        match value.get_ref() {
            DeValue::String(text) => {
                if let Ok(level) = text.parse::<Level>() {
                    config.levels.insert(Rule::Example, level);
                } else if let Ok(mode) = text.parse::<ExampleMode>() {
                    config.example_mode = mode;
                } else {
                    let candidates = MODE_NAMES.iter().chain(&crate::level::NAMES);
                    let guess = suggest(text, candidates)
                        .or_else(|| guess_level(text).map(|level| level.as_str().to_owned()));
                    let help = match guess {
                        Some(guess) => format!("did you mean {guess:?}? {EXAMPLE_FORMS}"),
                        None => EXAMPLE_FORMS.to_owned(),
                    };
                    self.report(
                        value.span(),
                        format!("unknown value {text:?} for `example`"),
                        Some(help),
                    );
                }
            }
            DeValue::Table(table) => {
                for (key, item) in in_source_order(table) {
                    let name: &str = key.get_ref();
                    match name {
                        "mode" => {
                            if let Some(mode) = self.example_mode(item) {
                                config.example_mode = mode;
                            }
                        }
                        "level" => {
                            if let Some(level) = self.example_level(item) {
                                config.levels.insert(Rule::Example, level);
                            }
                        }
                        _ => {
                            let help = match suggest(name, ["mode", "level"]) {
                                Some(guess) => format!(
                                    "did you mean `{guess}`? The `example` table takes `mode` and `level`"
                                ),
                                None => "the `example` table takes `mode` and `level`".to_owned(),
                            };
                            self.report(
                                key.span(),
                                format!("unknown key `{name}` in `example`"),
                                Some(help),
                            );
                        }
                    }
                }
            }
            other => self.report(
                value.span(),
                format!(
                    "`example` must be a string or a table, not {}",
                    a_type(other)
                ),
                Some(EXAMPLE_FORMS.to_owned()),
            ),
        }
    }

    fn example_mode(&mut self, value: &Value<'_>) -> Option<ExampleMode> {
        let DeValue::String(text) = value.get_ref() else {
            self.report(
                value.span(),
                format!(
                    "`example.mode` must be a string, not {}",
                    a_type(value.get_ref())
                ),
                Some(format!("modes are {MODES}")),
            );
            return None;
        };
        match text.parse::<ExampleMode>() {
            Ok(mode) => Some(mode),
            Err(err) => {
                let (message, help) = if text.parse::<Level>().is_ok() {
                    (
                        format!("{text:?} is a level, not a mode"),
                        format!("write level = {text:?} to set the level; modes are {MODES}"),
                    )
                } else {
                    let help = match err.suggestion {
                        Some(guess) => format!("did you mean {guess:?}? Modes are {MODES}"),
                        None => format!("modes are {MODES}"),
                    };
                    (format!("unknown mode {text:?} for `example`"), help)
                };
                self.report(value.span(), message, Some(help));
                None
            }
        }
    }

    fn example_level(&mut self, value: &Value<'_>) -> Option<Level> {
        if let DeValue::String(text) = value.get_ref()
            && text.parse::<ExampleMode>().is_ok()
        {
            self.report(
                value.span(),
                format!("{text:?} is a mode, not a level"),
                Some(format!(
                    "write mode = {text:?} to set the mode; levels are {LEVELS}"
                )),
            );
            return None;
        }
        self.level("example.level", value)
    }

    fn coverage(&mut self, value: &Value<'_>) -> Option<f64> {
        let number = match value.get_ref() {
            DeValue::Integer(integer) => i64::from_str_radix(integer.as_str(), integer.radix())
                .ok()
                .map(|n| n as f64),
            DeValue::Float(float) => float.as_str().parse::<f64>().ok(),
            DeValue::String(text) => {
                let bare = text.trim().trim_end_matches('%').trim();
                let help = match bare.parse::<f64>() {
                    Ok(number) if (0.0..=100.0).contains(&number) => format!(
                        "write coverage = {}, a number without quotes or %",
                        format_number(number)
                    ),
                    _ => "write a number from 0 to 100, such as coverage = 90".to_owned(),
                };
                self.report(
                    value.span(),
                    "`coverage` must be a number, not a string".to_owned(),
                    Some(help),
                );
                return None;
            }
            other => {
                self.report(
                    value.span(),
                    format!("`coverage` must be a number, not {}", a_type(other)),
                    Some("write a number from 0 to 100, such as coverage = 90".to_owned()),
                );
                return None;
            }
        };
        match number {
            Some(number) if (0.0..=100.0).contains(&number) => Some(number),
            _ => {
                let written = self.source.get(value.span()).unwrap_or("that");
                self.report(
                    value.span(),
                    format!("`coverage` must be between 0 and 100, not {written}"),
                    Some(
                        "it is the minimum percentage of public symbols that must be documented"
                            .to_owned(),
                    ),
                );
                None
            }
        }
    }

    fn baseline(&mut self, value: &Value<'_>) -> Option<PathBuf> {
        match value.get_ref() {
            DeValue::String(path) if !path.trim().is_empty() => Some(PathBuf::from(&**path)),
            DeValue::String(_) => {
                self.report(
                    value.span(),
                    "`baseline` is empty".to_owned(),
                    Some(
                        r#"give the baseline file, such as baseline = "gloss-baseline.json", or remove the line"#
                            .to_owned(),
                    ),
                );
                None
            }
            other => {
                self.report(
                    value.span(),
                    format!("`baseline` must be a path, not {}", a_type(other)),
                    Some(
                        r#"write the path in quotes, such as baseline = "gloss-baseline.json""#
                            .to_owned(),
                    ),
                );
                None
            }
        }
    }

    fn ignore(&mut self, value: &Value<'_>) -> Vec<Glob> {
        let items = match value.get_ref() {
            DeValue::Array(items) => items,
            DeValue::String(pattern) => {
                self.report(
                    value.span(),
                    "`ignore` must be a list of patterns, not a single string".to_owned(),
                    Some(format!("wrap it in brackets: ignore = [{pattern:?}]")),
                );
                return Vec::new();
            }
            other => {
                self.report(
                    value.span(),
                    format!("`ignore` must be a list of patterns, not {}", a_type(other)),
                    Some(r#"for example, ignore = ["src/vendor", "*.spec.luau"]"#.to_owned()),
                );
                return Vec::new();
            }
        };
        let mut globs = Vec::new();
        for item in items {
            match item.get_ref() {
                DeValue::String(pattern) => match Glob::new(pattern) {
                    Ok(glob) => globs.push(glob),
                    Err(err) => self.report(
                        item.span(),
                        format!("invalid pattern {pattern:?} in `ignore`: {}", err.reason),
                        None,
                    ),
                },
                other => self.report(
                    item.span(),
                    format!("`ignore` patterns must be strings, not {}", a_type(other)),
                    Some(r#"quote each pattern, such as "src/vendor""#.to_owned()),
                ),
            }
        }
        globs
    }

    /// `"on"` or `"off"`; `true` and `false` are read too.
    fn switch(&mut self, key: &str, value: &Value<'_>) -> bool {
        match value.get_ref() {
            DeValue::String(text) if &**text == "on" => true,
            DeValue::String(text) if &**text == "off" => false,
            DeValue::Boolean(flag) => *flag,
            other => {
                let shown = match other {
                    DeValue::String(text) => format!("{text:?}"),
                    other => a_type(other).to_owned(),
                };
                self.report(
                    value.span(),
                    format!("`{key}` must be \"on\" or \"off\", not {shown}"),
                    Some(format!(r#"write {key} = "on" or {key} = "off""#)),
                );
                false
            }
        }
    }

    fn boolean(&mut self, key: &str, value: &Value<'_>) -> bool {
        match value.get_ref() {
            DeValue::Boolean(flag) => *flag,
            DeValue::String(text) if matches!(&**text, "true" | "false") => {
                self.report(
                    value.span(),
                    format!("`{key}` must be true or false, not a string"),
                    Some(format!("write {key} = {text}, without quotes")),
                );
                false
            }
            other => {
                self.report(
                    value.span(),
                    format!("`{key}` must be true or false, not {}", a_type(other)),
                    None,
                );
                false
            }
        }
    }
}

/// A table's entries in the order they appear in the file (the map itself is sorted by key).
fn in_source_order<'t, 'i>(table: &'t DeTable<'i>) -> Vec<(&'t Key<'i>, &'t Value<'i>)> {
    let mut entries: Vec<_> = table.iter().collect();
    entries.sort_by_key(|(key, _)| key.span().start);
    entries
}

fn a_type(value: &DeValue<'_>) -> &'static str {
    match value {
        DeValue::String(_) => "a string",
        DeValue::Integer(_) => "an integer",
        DeValue::Float(_) => "a float",
        DeValue::Boolean(_) => "a boolean",
        DeValue::Datetime(_) => "a date",
        DeValue::Array(_) => "an array",
        DeValue::Table(_) => "a table",
    }
}

/// The 1-based line and character column of a byte offset.
fn line_col(source: &str, offset: usize) -> (u32, u32) {
    let mut offset = offset.min(source.len());
    while !source.is_char_boundary(offset) {
        offset -= 1;
    }
    let before = &source[..offset];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    (line as u32, column as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(body: &str) -> CheckConfig {
        CheckConfig::parse(&format!("[check]\n{body}")).unwrap()
    }

    /// The error text for a `[check]` table with `body`, which starts on line 2.
    fn error(body: &str) -> String {
        CheckConfig::parse(&format!("[check]\n{body}"))
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn no_check_table_gives_the_defaults() {
        let config = CheckConfig::parse("").unwrap();
        assert_eq!(config, CheckConfig::default());
        let other_tables =
            CheckConfig::parse("[package]\nentry = \"src/init.luau\"\n[docs]\nmode = \"split\"\n")
                .unwrap();
        assert_eq!(other_tables, CheckConfig::default());
        for rule in Rule::ALL {
            assert_eq!(config.level(rule), rule.default_level());
        }
        assert_eq!(config.example_mode, ExampleMode::Names);
        assert_eq!(
            (config.coverage, &config.baseline, config.deny_warnings),
            (None, &None, false)
        );
    }

    #[test]
    fn rule_levels() {
        let config =
            parse("missing-docs = \"deny\"\norphan-doc = \"warn\"\nredundant-tag = \"warn\"\n");
        assert_eq!(config.level(Rule::MissingDocs), Level::Deny);
        assert_eq!(config.level(Rule::OrphanDoc), Level::Warn);
        assert_eq!(config.level(Rule::RedundantTag), Level::Warn);
        assert_eq!(
            config.level(Rule::BrokenLink),
            Level::Deny,
            "unlisted rules keep the default"
        );
        assert_eq!(config.levels.len(), 3);
    }

    #[test]
    fn quoted_and_dotted_keys_work() {
        let config =
            CheckConfig::parse("check.missing-docs = \"allow\"\n[check.example]\nmode = \"run\"\n")
                .unwrap();
        assert_eq!(config.level(Rule::MissingDocs), Level::Allow);
        assert_eq!(config.example_mode, ExampleMode::Run);
        assert_eq!(
            parse("\"param-mismatch\" = \"deny\"").level(Rule::ParamMismatch),
            Level::Deny
        );
    }

    #[test]
    fn example_string_form_takes_a_mode_or_a_level() {
        let mode = parse("example = \"typecheck\"");
        assert_eq!(
            (mode.example_mode, mode.level(Rule::Example)),
            (ExampleMode::Typecheck, Level::Warn)
        );
        let level = parse("example = \"deny\"");
        assert_eq!(
            (level.example_mode, level.level(Rule::Example)),
            (ExampleMode::Names, Level::Deny)
        );
    }

    #[test]
    fn example_table_form() {
        let both = parse("example = { mode = \"run\", level = \"deny\" }");
        assert_eq!(
            (both.example_mode, both.level(Rule::Example)),
            (ExampleMode::Run, Level::Deny)
        );
        let only_level = parse("example = { level = \"allow\" }");
        assert_eq!(
            (only_level.example_mode, only_level.level(Rule::Example)),
            (ExampleMode::Names, Level::Allow)
        );
        let header =
            CheckConfig::parse("[check.example]\nmode = \"names\"\nlevel = \"deny\"\n").unwrap();
        assert_eq!(
            (header.example_mode, header.level(Rule::Example)),
            (ExampleMode::Names, Level::Deny)
        );
    }

    #[test]
    fn example_mode_off_turns_the_rule_off() {
        let config = parse("example = { mode = \"off\", level = \"deny\" }");
        assert_eq!(config.level(Rule::Example), Level::Allow);
        assert_eq!(
            parse("example = \"off\"").level(Rule::Example),
            Level::Allow
        );
    }

    #[test]
    fn settings() {
        let config = parse(
            "coverage = 92.5\nbaseline = \"ci/gloss-baseline.json\"\nignore = [\"src/vendor\", \"*.spec.luau\"]\ndeny_warnings = true\n",
        );
        assert_eq!(config.coverage, Some(92.5));
        assert_eq!(
            config.baseline,
            Some(PathBuf::from("ci/gloss-baseline.json"))
        );
        assert_eq!(
            config.ignore.iter().map(Glob::as_str).collect::<Vec<_>>(),
            ["src/vendor", "*.spec.luau"]
        );
        assert!(config.deny_warnings);
        assert_eq!(parse("coverage = 90").coverage, Some(90.0));
        assert_eq!(parse("coverage = 0").coverage, Some(0.0));
        assert_eq!(parse("coverage = 1_00").coverage, Some(100.0));
    }

    #[test]
    fn apply_sets_the_level_and_drops_allowed_or_ignored_findings() {
        let config = parse(
            "missing-docs = \"deny\"\nparam-mismatch = \"allow\"\nignore = [\"src/vendor\"]\n",
        );
        let missing = Diagnostic::new(Rule::MissingDocs, "src/init.luau", 1, "m");
        assert_eq!(missing.level, Level::Warn);
        assert_eq!(config.apply(missing).map(|d| d.level), Some(Level::Deny));
        assert_eq!(
            config.apply(Diagnostic::new(
                Rule::ParamMismatch,
                "src/init.luau",
                1,
                "m"
            )),
            None
        );
        assert_eq!(
            config.apply(Diagnostic::new(
                Rule::OrphanDoc,
                "src/vendor/x.luau",
                1,
                "m"
            )),
            None
        );
        assert!(config.is_ignored("src/vendor/deep/y.luau"));
        assert!(!config.is_ignored("src/vendored.luau"));
        let downgraded =
            Diagnostic::new(Rule::OrphanDoc, "docs/a.md", 1, "m").with_level(Level::Allow);
        assert_eq!(
            config.apply(downgraded).map(|d| d.level),
            Some(Level::Deny),
            "the config decides"
        );
    }

    #[test]
    fn unknown_rule_with_a_suggestion() {
        assert_eq!(
            error("misisng-docs = \"warn\""),
            "gloss.toml:2:1: unknown rule `misisng-docs` in [check]\n  help: did you mean `missing-docs`?"
        );
        assert_eq!(
            error("missing_docs = \"warn\""),
            "gloss.toml:2:1: unknown rule `missing_docs` in [check]\n  help: did you mean `missing-docs`?"
        );
    }

    #[test]
    fn unknown_setting_with_a_suggestion() {
        assert_eq!(
            error("coverag = 90"),
            "gloss.toml:2:1: unknown setting `coverag` in [check]\n  help: did you mean `coverage`?"
        );
        assert_eq!(
            error("deny-warnings = true"),
            "gloss.toml:2:1: unknown setting `deny-warnings` in [check]\n  help: did you mean `deny_warnings`?"
        );
    }

    #[test]
    fn unknown_rule_without_a_suggestion_lists_the_keys() {
        assert_eq!(
            error("frobnicate = \"warn\""),
            "gloss.toml:2:1: unknown rule `frobnicate` in [check]\n  help: the rules are `missing-docs`, \
             `param-mismatch`, `return-mismatch`, `redundant-tag`, `stale-signature`, `orphan-doc`, \
             `duplicate-doc`, `conflict`, `broken-link`, `unknown-member`, `example`, `untyped-export`, \
             `parse-error`, `doc-syntax`, `field-line`, `probe-mismatch`, `probe-imprecise`, \
             `probe-param-name`, `probe-missing`, `dts-missing`, `dts-unknown`, `dts-param-name` \
             and `dts-docs`; the settings are `coverage`, `baseline`, `ignore`, `deny_warnings` \
             and `probe`"
        );
    }

    #[test]
    fn probes_are_on_or_off() {
        assert!(!parse("").probe);
        assert!(parse("probe = \"on\"").probe);
        assert!(!parse("probe = \"off\"").probe);
        assert!(parse("probe = true").probe);
        assert_eq!(
            error("probe = \"yes\""),
            "gloss.toml:2:9: `probe` must be \"on\" or \"off\", not \"yes\"\n  help: write probe = \"on\" or probe = \"off\""
        );
        assert_eq!(
            error("prob = \"on\""),
            "gloss.toml:2:1: unknown setting `prob` in [check]\n  help: did you mean `probe`?"
        );
    }

    #[test]
    fn bad_levels_are_explained() {
        assert_eq!(
            error("param-mismatch = \"error\""),
            "gloss.toml:2:18: unknown level \"error\" for `param-mismatch`\n  help: did you mean \"deny\"? \
             Levels are \"allow\", \"warn\" and \"deny\""
        );
        assert_eq!(
            error("param-mismatch = \"loud\""),
            "gloss.toml:2:18: unknown level \"loud\" for `param-mismatch`\n  help: levels are \"allow\", \
             \"warn\" and \"deny\""
        );
        assert_eq!(
            error("missing-docs = false"),
            "gloss.toml:2:16: `missing-docs` takes a level, not a boolean\n  help: to turn the rule off, \
             write missing-docs = \"allow\""
        );
        assert_eq!(
            error("missing-docs = true"),
            "gloss.toml:2:16: `missing-docs` takes a level, not a boolean\n  help: to turn the rule on, \
             write missing-docs = \"warn\" or missing-docs = \"deny\""
        );
        assert_eq!(
            error("missing-docs = 2"),
            "gloss.toml:2:16: `missing-docs` takes a level, not an integer\n  help: write missing-docs = \
             \"allow\", \"warn\" or \"deny\""
        );
    }

    #[test]
    fn bad_example_values_are_explained() {
        assert_eq!(
            error("example = \"typechek\""),
            format!(
                "gloss.toml:2:11: unknown value \"typechek\" for `example`\n  help: did you mean \"typecheck\"? {EXAMPLE_FORMS}"
            )
        );
        assert_eq!(
            error("example = \"error\""),
            format!(
                "gloss.toml:2:11: unknown value \"error\" for `example`\n  help: did you mean \"deny\"? {EXAMPLE_FORMS}"
            )
        );
        assert_eq!(
            error("example = 3"),
            format!(
                "gloss.toml:2:11: `example` must be a string or a table, not an integer\n  help: {EXAMPLE_FORMS}"
            )
        );
        assert_eq!(
            error("example = { mode = \"warn\" }"),
            "gloss.toml:2:20: \"warn\" is a level, not a mode\n  help: write level = \"warn\" to set the level; \
             modes are \"off\", \"names\", \"typecheck\" and \"run\""
        );
        assert_eq!(
            error("example = { level = \"run\" }"),
            "gloss.toml:2:21: \"run\" is a mode, not a level\n  help: write mode = \"run\" to set the mode; \
             levels are \"allow\", \"warn\" and \"deny\""
        );
        assert_eq!(
            error("example = { mode = \"nams\" }"),
            "gloss.toml:2:20: unknown mode \"nams\" for `example`\n  help: did you mean \"names\"? Modes are \
             \"off\", \"names\", \"typecheck\" and \"run\""
        );
        assert_eq!(
            error("example = { level = \"strict\" }"),
            "gloss.toml:2:21: unknown level \"strict\" for `example.level`\n  help: did you mean \"deny\"? \
             Levels are \"allow\", \"warn\" and \"deny\""
        );
        assert_eq!(
            error("example = { mod = \"run\" }"),
            "gloss.toml:2:13: unknown key `mod` in `example`\n  help: did you mean `mode`? The `example` table \
             takes `mode` and `level`"
        );
    }

    #[test]
    fn bad_settings_are_explained() {
        assert_eq!(
            error("coverage = \"90%\""),
            "gloss.toml:2:12: `coverage` must be a number, not a string\n  help: write coverage = 90, a number \
             without quotes or %"
        );
        assert_eq!(
            error("coverage = 120"),
            "gloss.toml:2:12: `coverage` must be between 0 and 100, not 120\n  help: it is the minimum \
             percentage of public symbols that must be documented"
        );
        assert_eq!(
            error("coverage = nan"),
            "gloss.toml:2:12: `coverage` must be between 0 and 100, not nan\n  help: it is the minimum \
             percentage of public symbols that must be documented"
        );
        assert_eq!(
            error("coverage = true"),
            "gloss.toml:2:12: `coverage` must be a number, not a boolean\n  help: write a number from 0 to \
             100, such as coverage = 90"
        );
        assert_eq!(
            error("baseline = \"\""),
            "gloss.toml:2:12: `baseline` is empty\n  help: give the baseline file, such as baseline = \
             \"gloss-baseline.json\", or remove the line"
        );
        assert_eq!(
            error("baseline = false"),
            "gloss.toml:2:12: `baseline` must be a path, not a boolean\n  help: write the path in quotes, \
             such as baseline = \"gloss-baseline.json\""
        );
        assert_eq!(
            error("ignore = \"src/vendor\""),
            "gloss.toml:2:10: `ignore` must be a list of patterns, not a single string\n  help: wrap it in \
             brackets: ignore = [\"src/vendor\"]"
        );
        assert_eq!(
            error("ignore = [\"ok/**\", 7, \"src/[abc\"]"),
            "gloss.toml:2:20: `ignore` patterns must be strings, not an integer\n  help: quote each pattern, \
             such as \"src/vendor\"\ngloss.toml:2:23: invalid pattern \"src/[abc\" in `ignore`: `[` is not \
             closed by a matching `]`"
        );
        assert_eq!(
            error("deny_warnings = \"true\""),
            "gloss.toml:2:17: `deny_warnings` must be true or false, not a string\n  help: write \
             deny_warnings = true, without quotes"
        );
    }

    #[test]
    fn check_must_be_a_table() {
        assert_eq!(
            CheckConfig::parse("check = 5\n").unwrap_err().to_string(),
            "gloss.toml:1:9: `check` must be a table, not an integer\n  help: put the settings under a [check] header"
        );
    }

    #[test]
    fn every_problem_is_reported_in_source_order() {
        let err = CheckConfig::parse(
            "[check]\nzzz-unknown = \"warn\"\nmissing-docs = \"warning\"\naaa-unknown = 1\ncoverage = 101\n",
        )
        .unwrap_err();
        let lines: Vec<_> = err.problems.iter().map(|p| p.line.unwrap()).collect();
        assert_eq!(lines, [2, 3, 4, 5]);
        assert_eq!(
            err.problems[1].help.as_deref(),
            Some("did you mean \"warn\"? Levels are \"allow\", \"warn\" and \"deny\"")
        );
    }

    #[test]
    fn toml_syntax_errors_have_a_location() {
        let err = CheckConfig::parse("[check]\nmissing-docs = warn\n").unwrap_err();
        assert_eq!(
            err.to_string(),
            "gloss.toml:2:16: invalid TOML: string values must be quoted, expected literal string"
        );
        assert_eq!(err.problems.len(), 1);
    }

    #[test]
    fn columns_count_characters_and_crlf_is_fine() {
        let err = CheckConfig::parse("# é\r\n[check]\r\nmissing-docs = \"é\"\r\n").unwrap_err();
        assert_eq!(err.problems[0].line, Some(3));
        assert_eq!(err.problems[0].column, Some(16));
        assert_eq!(line_col("ab\ncé\nx", 7), (3, 1));
        assert_eq!(
            line_col("é", 1),
            (1, 1),
            "an offset inside a character snaps back"
        );
        assert_eq!(line_col("abc", 99), (1, 4));
    }

    #[test]
    fn load_reads_a_file_and_names_it_in_errors() {
        let dir = std::env::temp_dir().join(format!("gloss-check-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("gloss.toml");
        std::fs::write(&path, "[check]\nmissing-docs = \"deny\"\n").unwrap();
        assert_eq!(
            CheckConfig::load(&path).unwrap().level(Rule::MissingDocs),
            Level::Deny
        );
        std::fs::write(&path, "[check]\nmissing-docs = \"nope\"\n").unwrap();
        let err = CheckConfig::load(&path).unwrap_err();
        assert_eq!(err.file, path.display().to_string());
        assert!(
            err.to_string()
                .starts_with(&format!("{}:2:16: unknown level", path.display()))
        );
        std::fs::remove_dir_all(&dir).unwrap();
        let err = CheckConfig::load(&path).unwrap_err();
        assert!(err.to_string().contains("could not read the file"), "{err}");
    }

    #[test]
    fn example_modes_parse_and_display() {
        for mode in ExampleMode::ALL {
            assert_eq!(mode.to_string().parse::<ExampleMode>(), Ok(mode));
            assert_eq!(serde_json::to_string(&mode).unwrap(), format!("\"{mode}\""));
        }
        assert_eq!(
            "type-check".parse::<ExampleMode>().unwrap_err().to_string(),
            "unknown example mode `type-check`; did you mean `typecheck`?"
        );
        assert_eq!(ExampleMode::default(), ExampleMode::Names);
    }
}
