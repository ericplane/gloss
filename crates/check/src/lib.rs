//! The diagnostics framework behind `gloss check`: rules and their levels, the `[check]`
//! config, baselines, coverage and output formats. The model checks are in [`rules`].

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod baseline;
mod config;
mod coverage;
mod diagnostic;
mod glob;
mod level;
mod output;
mod report;
mod rule;
mod suggest;

pub mod rules;

pub use baseline::{Baseline, BaselineError, Filtered, Fingerprint};
pub use config::{CONFIG_FILE, CheckConfig, ConfigError, ConfigProblem, ExampleMode};
pub use coverage::Coverage;
pub use diagnostic::{Applicability, Diagnostic, Fix, FixEdit, FixRange};
pub use glob::{Glob, GlobError};
pub use level::Level;
pub use output::{Format, color_enabled};
pub use report::{Report, Summary};
pub use rule::{RULES, Rule, RuleInfo};
pub use suggest::{ParseNameError, suggest};
