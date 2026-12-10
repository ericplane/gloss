//! Where a block lives in the DataModel: a header comment or a `path=` attribute.

use std::fmt;

/// DataModel roots a header comment or a stubbed require may start with.
pub(crate) const ROOTS: [&str; 10] = [
    "ReplicatedStorage",
    "ServerScriptService",
    "ServerStorage",
    "StarterPlayer",
    "StarterPlayerScripts",
    "StarterCharacterScripts",
    "ReplicatedFirst",
    "Workspace",
    "StarterGui",
    "StarterPack",
];

/// The script class of a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Class {
    #[default]
    ModuleScript,
    Script,
    LocalScript,
}

impl Class {
    pub fn name(self) -> &'static str {
        match self {
            Class::ModuleScript => "ModuleScript",
            Class::Script => "Script",
            Class::LocalScript => "LocalScript",
        }
    }

    pub fn parse(text: &str) -> Option<Class> {
        match text {
            "ModuleScript" => Some(Class::ModuleScript),
            "Script" => Some(Class::Script),
            "LocalScript" => Some(Class::LocalScript),
            _ => None,
        }
    }
}

impl fmt::Display for Class {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A DataModel path (`ReplicatedStorage/Shared/Net/Shop`) and the class of the script there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Placement {
    pub path: String,
    pub class: Class,
}

/// The placement declared by a header comment (`-- ServerScriptService/Game.server.luau`).
pub(crate) fn header(lines: &[String]) -> Option<Placement> {
    for line in lines.iter().take(3) {
        let text = line.trim();
        if text.is_empty() || text.starts_with("--!") {
            continue;
        }
        return header_comment(text);
    }
    None
}

fn header_comment(text: &str) -> Option<Placement> {
    let rest = text.strip_prefix("--")?.trim_start();
    let mut segments = Vec::new();
    let mut cursor = rest;
    loop {
        let len = cursor
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(cursor.len());
        if len == 0 {
            return None;
        }
        segments.push(&cursor[..len]);
        cursor = &cursor[len..];
        match cursor.strip_prefix('/') {
            Some(next) => cursor = next,
            None => break,
        }
    }
    if segments.len() < 2 || !ROOTS.contains(&segments[0]) {
        return None;
    }
    let (kind, after_ext) = script_extension(cursor);
    let after = after_ext.trim_start();
    let (annotated, after) = match class_annotation(after) {
        Some((class, rest)) => (Some(class), rest),
        None => (None, after),
    };
    // A bare path followed by prose is not a header.
    if kind.is_none() && annotated.is_none() && !after.trim().is_empty() {
        return None;
    }
    let class = annotated.or(kind).unwrap_or_default();
    Some(Placement {
        path: rooted(segments.join("/")),
        class,
    })
}

/// The class a script extension at the start of `text` implies, and the rest of `text`.
fn script_extension(text: &str) -> (Option<Class>, &str) {
    for (suffix, class) in [
        (".server.luau", Class::Script),
        (".server.lua", Class::Script),
        (".client.luau", Class::LocalScript),
        (".client.lua", Class::LocalScript),
        (".luau", Class::ModuleScript),
        (".lua", Class::ModuleScript),
    ] {
        if let Some(rest) = text.strip_prefix(suffix)
            && !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        {
            return (Some(class), rest);
        }
    }
    (None, text)
}

fn class_annotation(text: &str) -> Option<(Class, &str)> {
    let inner = text.strip_prefix('(')?;
    let close = inner.find(')')?;
    Some((Class::parse(inner[..close].trim())?, &inner[close + 1..]))
}

/// The placement a `path=` value names; `None` if it has fewer than two segments.
pub(crate) fn path_attribute(value: &str, class: Option<Class>) -> Option<Placement> {
    let value = value.trim().trim_matches('/');
    let (stem, kind) = [
        (".server.luau", Class::Script),
        (".server.lua", Class::Script),
        (".client.luau", Class::LocalScript),
        (".client.lua", Class::LocalScript),
        (".luau", Class::ModuleScript),
        (".lua", Class::ModuleScript),
    ]
    .iter()
    .find_map(|(suffix, class)| value.strip_suffix(suffix).map(|stem| (stem, Some(*class))))
    .unwrap_or((value, None));
    let segments: Vec<&str> = stem.split('/').collect();
    if segments.len() < 2 || segments.iter().any(|s| s.trim().is_empty()) {
        return None;
    }
    Some(Placement {
        path: rooted(segments.join("/")),
        class: class.or(kind).unwrap_or_default(),
    })
}

/// `StarterPlayerScripts/X` lives under `StarterPlayer`.
fn rooted(path: String) -> String {
    if path.starts_with("StarterPlayerScripts/") || path.starts_with("StarterCharacterScripts/") {
        format!("StarterPlayer/{path}")
    } else {
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.split('\n').map(str::to_owned).collect()
    }

    fn placed(text: &str) -> Option<(String, Class)> {
        header(&lines(text)).map(|p| (p.path, p.class))
    }

    #[test]
    fn header_comments() {
        assert_eq!(
            placed("-- ReplicatedStorage/Shared/Net/Shop.luau\nlocal x = 1"),
            Some((
                "ReplicatedStorage/Shared/Net/Shop".into(),
                Class::ModuleScript
            ))
        );
        assert_eq!(
            placed("--!strict\n\n-- ServerScriptService/Game.server.luau"),
            Some(("ServerScriptService/Game".into(), Class::Script))
        );
        assert_eq!(
            placed("-- StarterPlayerScripts/Shoot.client.luau: a click casts a ray"),
            Some((
                "StarterPlayer/StarterPlayerScripts/Shoot".into(),
                Class::LocalScript
            ))
        );
        assert_eq!(
            placed("-- StarterPlayer/StarterPlayerScripts/MusicRequest (LocalScript)"),
            Some((
                "StarterPlayer/StarterPlayerScripts/MusicRequest".into(),
                Class::LocalScript
            ))
        );
        assert_eq!(
            placed("-- ServerScriptService/MusicCommand (Script)"),
            Some(("ServerScriptService/MusicCommand".into(), Class::Script))
        );
    }

    #[test]
    fn not_headers() {
        assert_eq!(
            placed("-- ReplicatedStorage/Shared is where modules go"),
            None
        );
        assert_eq!(placed("-- Somewhere/Else.luau"), None);
        assert_eq!(placed("-- ReplicatedStorage.luau"), None);
        assert_eq!(
            placed("local x = 1\n-- ReplicatedStorage/Shared/X.luau"),
            None
        );
        assert_eq!(placed("\n\n\n-- ReplicatedStorage/Shared/X.luau"), None);
    }

    #[test]
    fn path_attributes() {
        let p = path_attribute("ReplicatedStorage/Shared/GameData", None).unwrap();
        assert_eq!(
            (p.path.as_str(), p.class),
            ("ReplicatedStorage/Shared/GameData", Class::ModuleScript)
        );
        let s = path_attribute("ServerScriptService/Main.server.luau", None).unwrap();
        assert_eq!(
            (s.path.as_str(), s.class),
            ("ServerScriptService/Main", Class::Script)
        );
        let c = path_attribute("StarterPlayerScripts/Ui", Some(Class::LocalScript)).unwrap();
        assert_eq!(c.path, "StarterPlayer/StarterPlayerScripts/Ui");
        assert_eq!(path_attribute("Single", None), None);
    }
}
