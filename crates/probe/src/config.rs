//! The `[probe]` table of `gloss.toml`.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use serde::Deserialize;
use serde::de::{self, Deserializer, SeqAccess, Visitor};

/// Where the fixture goes in the example place unless `fixture_path` says otherwise.
pub const DEFAULT_FIXTURE_PATH: &str = "ReplicatedStorage/Shared/ProbeFixture";

/// Settings for type probes: the `[probe]` table of `gloss.toml`, paths relative to the project
/// root. Probes run in the example place, so `[example.mount]` must put the package in it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeConfig {
    /// A typed module that instantiates the package's API: a file, directory or Rojo project.
    pub fixture: PathBuf,
    /// The fixture's DataModel path. Default [`DEFAULT_FIXTURE_PATH`].
    #[serde(default = "default_fixture_path", alias = "fixture-path")]
    pub fixture_path: String,
    /// The probe module's first lines; packages whose root name they do not bind are not probed.
    #[serde(default, deserialize_with = "lines")]
    pub prelude: Vec<String>,
    /// How members are reached: expressions keyed by container ID, table `type` key or
    /// public-path prefix. A list of expressions probes each member once per expression.
    #[serde(default, deserialize_with = "expression_map")]
    pub roots: BTreeMap<String, Vec<String>>,
    /// Explicit expressions for single items, or `Type.field` fields, by ID; they win over `roots`.
    #[serde(default, deserialize_with = "expression_map")]
    pub expr: BTreeMap<String, Vec<String>>,
    /// Display names for types that are no alias, each mapped to an expression of that type.
    #[serde(default)]
    pub display: BTreeMap<String, String>,
    /// Doc type names only an instance can give, by scope then name; the most specific scope wins.
    /// `$root` in a type stands for the expression the member is reached from.
    #[serde(default)]
    pub placeholders: BTreeMap<String, BTreeMap<String, String>>,
    /// IDs of members whose docs sum up several signatures: probed, but their docs not checked.
    #[serde(default)]
    pub summaries: Vec<String>,
}

fn default_fixture_path() -> String {
    DEFAULT_FIXTURE_PATH.to_owned()
}

impl ProbeConfig {
    /// A config with `fixture` and the defaults.
    pub fn new(fixture: impl Into<PathBuf>) -> ProbeConfig {
        ProbeConfig {
            fixture: fixture.into(),
            fixture_path: default_fixture_path(),
            prelude: Vec::new(),
            roots: BTreeMap::new(),
            expr: BTreeMap::new(),
            display: BTreeMap::new(),
            placeholders: BTreeMap::new(),
            summaries: Vec::new(),
        }
    }

    /// Problems a parsed config can still have, such as empty keys or expressions.
    pub fn validate(&self) -> Result<(), String> {
        for (table, map) in [("roots", &self.roots), ("expr", &self.expr)] {
            for (key, exprs) in map {
                if key.trim().is_empty() {
                    return Err(format!("[probe.{table}] has an empty key"));
                }
                if exprs.is_empty() {
                    return Err(format!("[probe.{table}] \"{key}\" lists no expression"));
                }
                if exprs.iter().any(|e| e.trim().is_empty()) {
                    return Err(format!("[probe.{table}] \"{key}\" has an empty expression"));
                }
            }
        }
        for (name, expr) in &self.display {
            if name.trim().is_empty() || expr.trim().is_empty() {
                return Err(format!(
                    "[probe.display] \"{name}\" = \"{expr}\": both the name and the expression must be given"
                ));
            }
        }
        for (scope, names) in &self.placeholders {
            if scope.trim().is_empty() {
                return Err("[probe.placeholders] has an empty scope".to_owned());
            }
            for (name, ty) in names {
                if !is_identifier(name) {
                    return Err(format!(
                        "[probe.placeholders] \"{scope}\": `{name}` is not a type name"
                    ));
                }
                crate::module::check_type(&ty.replace(ROOT, "root")).map_err(|error| {
                    format!(
                        "[probe.placeholders] \"{scope}\" {name} = \"{ty}\" is not a Luau type: {error}"
                    )
                })?;
            }
        }
        if let Some(blank) = self.summaries.iter().find(|id| id.trim().is_empty()) {
            return Err(format!("[probe] summaries has an empty ID: \"{blank}\""));
        }
        if self.fixture.as_os_str().is_empty() {
            return Err("[probe] fixture is empty".to_owned());
        }
        Ok(())
    }
}

/// What `$root` in a placeholder stands for: the expression a member is reached from.
pub(crate) const ROOT: &str = "$root";

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A string or a list of strings, as a list.
struct OneOrMany(Vec<String>);

impl<'de> Deserialize<'de> for OneOrMany {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = OneOrMany;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an expression, or a list of expressions")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<OneOrMany, E> {
                Ok(OneOrMany(vec![value.to_owned()]))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<OneOrMany, A::Error> {
                let mut out = Vec::new();
                while let Some(value) = seq.next_element::<String>()? {
                    out.push(value);
                }
                Ok(OneOrMany(out))
            }
        }
        deserializer.deserialize_any(V)
    }
}

fn expression_map<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, Vec<String>>, D::Error> {
    let map = BTreeMap::<String, OneOrMany>::deserialize(deserializer)?;
    Ok(map.into_iter().map(|(key, value)| (key, value.0)).collect())
}

/// A list of lines, or one string split into lines.
fn lines<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    let OneOrMany(entries) = OneOrMany::deserialize(deserializer)?;
    Ok(entries
        .iter()
        .flat_map(|entry| entry.lines())
        .map(|line| line.trim_end().to_owned())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<ProbeConfig, String> {
        let table: toml::Table = text.parse().map_err(|e| format!("{e}"))?;
        let probe = table.get("probe").cloned().ok_or("no [probe]")?;
        probe.try_into().map_err(|e: toml::de::Error| e.to_string())
    }

    #[test]
    fn reads_the_full_table() {
        let config = parse(
            r#"
            [probe]
            fixture = "docs/probe.luau"
            prelude = ["local Data = require(ReplicatedStorage.Shared.ProbeFixture)", "local player: Player = nil :: any"]
            [probe.roots]
            "Scribe.new()" = "Data"
            Value = ["node.Coins", "node.Music"]
            "type Net.ServerListenerArgs" = "Bundle.Server.Move"
            [probe.expr]
            "Scribe.__call" = "Scribe.new"
            [probe.display]
            "Value<Data>" = "node"
            "#,
        )
        .unwrap();
        assert_eq!(config.fixture, PathBuf::from("docs/probe.luau"));
        assert_eq!(config.fixture_path, DEFAULT_FIXTURE_PATH);
        assert_eq!(config.prelude.len(), 2);
        assert_eq!(config.roots["Scribe.new()"], ["Data"]);
        assert_eq!(config.roots["Value"], ["node.Coins", "node.Music"]);
        assert_eq!(
            config.roots["type Net.ServerListenerArgs"],
            ["Bundle.Server.Move"]
        );
        assert_eq!(config.expr["Scribe.__call"], ["Scribe.new"]);
        assert_eq!(config.display["Value<Data>"], "node");
        assert!(config.validate().is_ok());
    }

    #[test]
    fn prelude_may_be_one_string_and_paths_kebab_case() {
        let config = parse(
            "[probe]\nfixture = 'f.luau'\nfixture-path = 'ReplicatedStorage/Fixture'\n\
             prelude = \"\"\"\nlocal A = 1\nlocal B = 2\n\"\"\"\n",
        )
        .unwrap();
        assert_eq!(config.prelude, ["local A = 1", "local B = 2"]);
        assert_eq!(config.fixture_path, "ReplicatedStorage/Fixture");
    }

    #[test]
    fn rejects_unknown_keys_bad_values_and_empty_expressions() {
        let unknown = parse("[probe]\nfixture = 'f.luau'\nroot = 1\n").unwrap_err();
        assert!(unknown.contains("unknown field `root`"), "{unknown}");
        let number = parse("[probe]\nfixture = 'f.luau'\n[probe.roots]\nValue = 3\n").unwrap_err();
        assert!(
            number.contains("an expression, or a list of expressions"),
            "{number}"
        );
        assert!(
            parse("[probe]\nprelude = []\n")
                .unwrap_err()
                .contains("fixture")
        );
        let empty = parse("[probe]\nfixture = 'f.luau'\n[probe.roots]\nValue = []\n").unwrap();
        assert!(
            empty
                .validate()
                .unwrap_err()
                .contains("lists no expression")
        );
        let blank = parse("[probe]\nfixture = 'f.luau'\n[probe.expr]\nX = ' '\n").unwrap();
        assert!(blank.validate().unwrap_err().contains("empty expression"));
    }

    #[test]
    fn placeholders_and_summaries() {
        let config = parse(
            r#"
            [probe]
            fixture = "f.luau"
            summaries = ["Value.Toggle", "Value.Child"]
            [probe.placeholders]
            Value = { T = "typeof($root.Get())", K = "any" }
            [probe.placeholders."Value.OnKeyAdded"]
            T = "typeof($root.Get()[(nil :: any)])"
            "#,
        )
        .unwrap();
        assert_eq!(config.summaries, ["Value.Toggle", "Value.Child"]);
        assert_eq!(config.placeholders["Value"]["T"], "typeof($root.Get())");
        assert_eq!(
            config.placeholders["Value.OnKeyAdded"]["T"],
            "typeof($root.Get()[(nil :: any)])"
        );
        assert!(config.validate().is_ok());

        let with = |name: &str, ty: &str| {
            let mut config = config.clone();
            config
                .placeholders
                .get_mut("Value")
                .unwrap()
                .insert(name.into(), ty.into());
            config.validate()
        };
        assert!(with("T", "typeof(").unwrap_err().contains("is not a Luau type"));
        assert!(with("T", "number local x = 1").unwrap_err().contains("is not a Luau type"));
        assert!(with("T...", "any").unwrap_err().contains("is not a type name"));
        let mut blank = config.clone();
        blank.summaries.push(" ".into());
        assert!(blank.validate().unwrap_err().contains("empty ID"));
    }
}
