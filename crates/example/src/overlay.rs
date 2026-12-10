//! Block annotations kept outside the Markdown: a JSON object keyed by
//! `"<markdown path>:<fence line>"` (the first code line also matches), whose entries hold
//! `path`, `class`, `flags` (`no-check`, `fails`), `expect-lines` and `hidden` lines.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use gloss_check::{Diagnostic, Level, Rule, suggest};
use serde::Deserialize;

use crate::error::ExampleError;
use crate::markdown::Block;
use crate::paths::compare_key;
use crate::place::{self, Class};

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawEntry {
    path: Option<String>,
    class: Option<String>,
    flags: Vec<String>,
    #[serde(rename = "expect-lines", alias = "expect_lines")]
    expect_lines: Vec<u32>,
    hidden: Vec<String>,
}

/// One entry, validated.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    /// The key as written.
    key: String,
    /// [`compare_key`] of the Markdown path.
    md: String,
    line: u32,
    /// The entry's line in the overlay file, for warnings.
    at: u32,
    path: Option<String>,
    class: Option<Class>,
    no_check: bool,
    fails: bool,
    expect_lines: Vec<u32>,
    hidden: Vec<String>,
}

/// A loaded overlay file.
#[derive(Debug, Clone)]
pub(crate) struct Overlay {
    /// The file as diagnostics name it.
    display: String,
    entries: Vec<Entry>,
}

const FLAGS: [&str; 2] = ["no-check", "fails"];
const CLASSES: [&str; 3] = ["ModuleScript", "Script", "LocalScript"];

/// Reads and validates the overlay at `path`. `display` names it in diagnostics.
pub(crate) fn load(path: &Path, display: String) -> Result<Overlay, ExampleError> {
    let text = fs::read_to_string(path).map_err(|e| ExampleError::io(path, e))?;
    parse(&text, path, display)
}

fn parse(text: &str, path: &Path, display: String) -> Result<Overlay, ExampleError> {
    let invalid = |message: String| ExampleError::Overlay {
        path: PathBuf::from(path),
        message,
    };
    let raw: BTreeMap<String, RawEntry> = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| invalid(e.to_string()))?;
    let mut entries = Vec::new();
    for (key, raw) in raw {
        let Some((md, line)) = key
            .rsplit_once(':')
            .and_then(|(md, line)| Some((md, line.trim().parse::<u32>().ok()?)))
            .filter(|(md, _)| !md.is_empty())
        else {
            return Err(invalid(format!(
                "key `{key}` is not `<markdown path>:<line>`, like \"docs/intro.md:42\""
            )));
        };
        let mut entry = Entry {
            md: compare_key(md),
            line,
            at: line_of(text, &key),
            path: None,
            class: None,
            no_check: false,
            fails: false,
            expect_lines: raw.expect_lines,
            hidden: raw.hidden,
            key: key.clone(),
        };
        for flag in &raw.flags {
            match flag.as_str() {
                "no-check" => entry.no_check = true,
                "fails" => entry.fails = true,
                _ => {
                    let hint = suggest(flag, FLAGS)
                        .map(|s| format!("; did you mean \"{s}\"?"))
                        .unwrap_or_default();
                    return Err(invalid(format!(
                        "`{key}`: unknown flag \"{flag}\"{hint} Flags are \"no-check\" and \"fails\""
                    )));
                }
            }
        }
        if let Some(class) = &raw.class {
            match Class::parse(class) {
                Some(class) => entry.class = Some(class),
                None => {
                    let hint = suggest(class, CLASSES)
                        .map(|s| format!("; did you mean \"{s}\"?"))
                        .unwrap_or_default();
                    return Err(invalid(format!("`{key}`: unknown class \"{class}\"{hint}")));
                }
            }
        }
        if let Some(path) = &raw.path {
            if place::path_attribute(path, entry.class).is_none() {
                return Err(invalid(format!(
                    "`{key}`: \"{path}\" is not a DataModel path like \"ReplicatedStorage/Shared/Module\""
                )));
            }
            entry.path = Some(path.clone());
        }
        entries.push(entry);
    }
    Ok(Overlay { display, entries })
}

/// The 1-based line of `"key"` in the overlay text, or 0.
fn line_of(text: &str, key: &str) -> u32 {
    let quoted = format!("\"{key}\"");
    text.lines()
        .position(|line| line.contains(&quoted))
        .map_or(0, |index| index as u32 + 1)
}

impl Overlay {
    /// Applies the entries to their blocks, returning a warning for each that matches none.
    pub fn apply(&self, blocks: &mut [Block]) -> Vec<Diagnostic> {
        let mut warnings = Vec::new();
        for entry in &self.entries {
            let target = blocks
                .iter()
                .position(|b| b.fence_line == entry.line && compare_key(&b.md) == entry.md)
                .or_else(|| {
                    blocks
                        .iter()
                        .position(|b| b.first_line == entry.line && compare_key(&b.md) == entry.md)
                });
            let Some(index) = target else {
                warnings.push(
                    Diagnostic::new(
                        Rule::Example,
                        self.display.clone(),
                        entry.at,
                        format!("overlay entry `{}` matches no Luau code block", entry.key),
                    )
                    .with_level(Level::Warn)
                    .with_help("key entries by the line of the block's opening fence; update or remove this one"),
                );
                continue;
            };
            let block = &mut blocks[index];
            block.info.no_check |= entry.no_check;
            block.info.fails |= entry.fails;
            if entry.path.is_some() {
                block.info.path = entry.path.clone();
            }
            if entry.class.is_some() {
                block.info.class = entry.class;
            }
            block
                .expect_lines
                .extend(entry.expect_lines.iter().copied());
            block.hidden.extend(entry.hidden.iter().cloned());
        }
        warnings
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::extract;

    const OVERLAY: &str = r#"{
  "docs/a.md:1": { "path": "ReplicatedStorage/Shared/GameData" },
  "docs/a.md:6": { "flags": ["no-check", "fails"], "expect_lines": [7] },
  "docs/a.md:11": { "hidden": ["local x = 1"], "class": "Script" },
  "docs/gone.md:3": { "flags": ["fails"] }
}"#;

    #[test]
    fn entries_apply_by_fence_or_first_line() {
        let md =
            "```lua\nlocal a = 1\n```\n\n```lua\nlocal b = 2\n```\n\n```lua\nlocal c = 3\n```\n";
        let mut blocks = extract("docs/a.md", md);
        assert_eq!(
            blocks.iter().map(|b| b.fence_line).collect::<Vec<_>>(),
            [1, 5, 9]
        );
        let overlay = parse(OVERLAY, Path::new("overlay.json"), "overlay.json".into()).unwrap();
        let warnings = overlay.apply(&mut blocks);
        assert_eq!(
            blocks[0].info.path.as_deref(),
            Some("ReplicatedStorage/Shared/GameData")
        );
        assert!(blocks[1].info.no_check && blocks[1].info.fails);
        assert!(blocks[1].expect_lines.contains(&7));
        // Line 11 matches no block: the third one's fence is line 9 and its code line 10.
        assert!(blocks[2].hidden.is_empty());
        assert_eq!(warnings.len(), 2);
        assert_eq!(warnings[0].location(), "overlay.json:4");
        assert!(warnings[1].message.contains("docs/gone.md:3"));
    }

    #[test]
    fn invalid_overlays_are_errors() {
        let bad_flag = r#"{ "a.md:1": { "flags": ["nocheck"] } }"#;
        let error = parse(bad_flag, Path::new("o.json"), "o.json".into()).unwrap_err();
        assert!(
            error.to_string().contains("did you mean \"no-check\"?"),
            "{error}"
        );
        let bad_key = r#"{ "a.md": {} }"#;
        assert!(parse(bad_key, Path::new("o.json"), "o.json".into()).is_err());
        let unknown_field = r#"{ "a.md:1": { "flag": [] } }"#;
        assert!(parse(unknown_field, Path::new("o.json"), "o.json".into()).is_err());
        let bad_path = r#"{ "a.md:1": { "path": "Lonely" } }"#;
        assert!(parse(bad_path, Path::new("o.json"), "o.json".into()).is_err());
    }
}
