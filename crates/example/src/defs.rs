//! Global names: Luau's built-ins plus the Roblox definitions file.

use std::collections::{BTreeSet, HashSet};

const LUAU_VALUES: &[&str] = &[
    "assert",
    "error",
    "getmetatable",
    "ipairs",
    "next",
    "pairs",
    "pcall",
    "print",
    "rawequal",
    "rawget",
    "rawlen",
    "rawset",
    "select",
    "setmetatable",
    "tonumber",
    "tostring",
    "type",
    "typeof",
    "unpack",
    "xpcall",
    "require",
    "newproxy",
    "gcinfo",
    "getfenv",
    "setfenv",
    "loadstring",
    "_G",
    "_VERSION",
    "bit32",
    "buffer",
    "coroutine",
    "math",
    "os",
    "string",
    "table",
    "utf8",
    "vector",
    "debug",
    "self",
];

const LUAU_TYPES: &[&str] = &[
    "any", "nil", "number", "string", "boolean", "thread", "buffer", "unknown", "never",
    "userdata", "vector", "table", "true", "false",
];

/// Names that need no declaration in a block.
#[derive(Debug, Clone, Default)]
pub(crate) struct Globals {
    pub values: HashSet<String>,
    pub types: HashSet<String>,
    /// Service names from the definitions file's `--#METADATA#` line.
    pub services: BTreeSet<String>,
}

impl Globals {
    /// Luau's built-ins only.
    pub fn builtin() -> Globals {
        Globals {
            values: LUAU_VALUES.iter().map(|s| s.to_string()).collect(),
            types: LUAU_TYPES.iter().map(|s| s.to_string()).collect(),
            services: BTreeSet::new(),
        }
    }

    /// Luau's built-ins plus everything a definitions file declares.
    pub fn from_definitions(text: &str) -> Globals {
        let mut globals = Globals::builtin();
        for (index, line) in text.lines().enumerate() {
            if index == 0
                && let Some(json) = line.strip_prefix("--#METADATA#")
            {
                if let Ok(meta) = serde_json::from_str::<serde_json::Value>(json)
                    && let Some(services) = meta.get("SERVICES").and_then(|s| s.as_array())
                {
                    globals.services.extend(
                        services
                            .iter()
                            .filter_map(|s| s.as_str())
                            .map(str::to_owned),
                    );
                }
                continue;
            }
            if let Some(rest) = line.strip_prefix("declare ") {
                if let Some(rest) = rest
                    .strip_prefix("extern type ")
                    .or_else(|| rest.strip_prefix("class "))
                {
                    if let Some(name) = leading_identifier(rest) {
                        globals.types.insert(name.to_owned());
                    }
                    continue;
                }
                let rest = rest.strip_prefix("function ").unwrap_or(rest);
                if let Some(name) = leading_identifier(rest) {
                    globals.values.insert(name.to_owned());
                }
            } else if let Some(rest) = line
                .strip_prefix("export type ")
                .or_else(|| line.strip_prefix("type "))
                && let Some(name) = leading_identifier(rest)
            {
                globals.types.insert(name.to_owned());
            }
        }
        globals
    }
}

fn leading_identifier(text: &str) -> Option<&str> {
    let end = text
        .char_indices()
        .find(|&(i, c)| !(c == '_' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit())))
        .map_or(text.len(), |(i, _)| i);
    (end > 0).then(|| &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_values_types_and_services() {
        let defs = "--#METADATA#{\"CREATABLE_INSTANCES\": [], \"SERVICES\": [\"Players\", \"ReplicatedStorage\"]}\n\
                    type ContentId = string\n\
                    declare extern type Player extends Instance with\n\
                    end\n\
                    declare class Legacy\nend\n\
                    declare game: DataModel\n\
                    declare function warn<T...>(...: T...)\n\
                    declare Vector3: {\n}\n";
        let g = Globals::from_definitions(defs);
        for value in ["game", "warn", "Vector3", "print", "self"] {
            assert!(g.values.contains(value), "{value}");
        }
        for ty in ["ContentId", "Player", "Legacy", "number"] {
            assert!(g.types.contains(ty), "{ty}");
        }
        assert!(!g.values.contains("extern") && !g.values.contains("class"));
        assert_eq!(
            g.services.iter().collect::<Vec<_>>(),
            ["Players", "ReplicatedStorage"]
        );
    }
}
