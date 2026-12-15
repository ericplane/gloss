//! `gloss dts`: roblox-ts declarations (`.d.ts`) checked against the Luau docs model.

use std::collections::BTreeMap;

use serde::Deserialize;

mod check;
pub mod doc;
pub mod guard;
mod layout;
pub mod parse;
#[cfg(test)]
mod tests;

pub use check::{Input, Outcome, check};

/// The `[dts]` table of `gloss.toml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DtsConfig {
    /// What doc comments must hold; each package may override it.
    #[serde(default)]
    pub docs: DocsMode,
    #[serde(default)]
    pub packages: Vec<PackageConfig>,
}

/// `sync`: comments match the Luau docs. `fill`: only missing comments are reported and written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocsMode {
    #[default]
    Sync,
    Fill,
}

/// One package's declaration files and how their names map to Luau.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageConfig {
    /// The package's name or short name; may be left out when the project has one package.
    pub package: Option<String>,
    /// Declaration files, relative to the project root.
    pub files: Vec<String>,
    /// Luau names mapped to declaration paths, where the names differ.
    #[serde(default)]
    pub names: BTreeMap<String, Names>,
    /// Luau names, and declaration paths, left out of the checks.
    #[serde(default)]
    pub skip: Vec<String>,
    pub docs: Option<DocsMode>,
}

/// One declaration path, or several.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Names {
    One(String),
    Many(Vec<String>),
}

impl Names {
    pub fn paths(&self) -> Vec<String> {
        match self {
            Names::One(path) => vec![path.clone()],
            Names::Many(paths) => paths.clone(),
        }
    }
}
