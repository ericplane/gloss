//! Moonwave's rules for which tags may appear together.

use crate::{Problem, ProblemKind, Tag, TagKind};

/// Moonwave's tag types. `@function` and `@method` share one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    Param,
    Function,
    Prop,
    Class,
    Within,
    Type,
    Interface,
    Field,
    Unreleased,
    Server,
    Client,
    Plugin,
    Private,
    Ignore,
    Yields,
    Readonly,
    Return,
    Deprecated,
    Since,
    Tag,
    Error,
    Index,
    External,
}

fn key(kind: &TagKind) -> Option<Key> {
    Some(match kind {
        TagKind::Param { .. } => Key::Param,
        TagKind::Function(_) | TagKind::Method(_) => Key::Function,
        TagKind::Prop { .. } => Key::Prop,
        TagKind::Class(_) => Key::Class,
        TagKind::Within(_) => Key::Within,
        TagKind::Type { .. } => Key::Type,
        TagKind::Interface(_) => Key::Interface,
        TagKind::Field { .. } => Key::Field,
        TagKind::Unreleased => Key::Unreleased,
        TagKind::Server => Key::Server,
        TagKind::Client => Key::Client,
        TagKind::Plugin => Key::Plugin,
        TagKind::Private => Key::Private,
        TagKind::Ignore => Key::Ignore,
        TagKind::Yields => Key::Yields,
        TagKind::Readonly => Key::Readonly,
        TagKind::Return { .. } => Key::Return,
        TagKind::Deprecated { .. } => Key::Deprecated,
        TagKind::Since(_) => Key::Since,
        TagKind::Tag(_) => Key::Tag,
        TagKind::Error { .. } => Key::Error,
        TagKind::Index(_) => Key::Index,
        TagKind::External { .. } => Key::External,
        TagKind::Unknown { .. } => return None,
    })
}

/// Tags that may appear more than once in a comment.
const REPEATABLE: &[Key] = &[
    Key::Param,
    Key::Return,
    Key::Tag,
    Key::Field,
    Key::Error,
    Key::External,
];

/// Tags that may not appear together.
const EXCLUSIVE: &[(Key, Key)] = &[
    (Key::Prop, Key::Function),
    (Key::Prop, Key::Class),
    (Key::Function, Key::Class),
    (Key::Class, Key::Within),
    (Key::Index, Key::Prop),
    (Key::Index, Key::Function),
    (Key::Index, Key::Type),
    (Key::Param, Key::Prop),
    (Key::Param, Key::Class),
    (Key::Param, Key::Type),
    (Key::Return, Key::Prop),
    (Key::Return, Key::Class),
    (Key::Return, Key::Type),
    (Key::Error, Key::Prop),
    (Key::Yields, Key::Prop),
    (Key::Error, Key::Class),
    (Key::Yields, Key::Class),
    (Key::Unreleased, Key::Since),
    (Key::Unreleased, Key::Deprecated),
    (Key::Function, Key::Readonly),
];

/// Tags every kind of comment accepts.
const COMMON: &[Key] = &[
    // Moonwave removes these before building the entry.
    Key::Function,
    Key::Within,
    Key::Class,
    Key::Interface,
    Key::Deprecated,
    Key::Since,
    Key::Tag,
    Key::External,
    Key::Private,
    Key::Unreleased,
    Key::Ignore,
];

/// What else each kind of comment accepts, keyed by the tag that declares it.
fn accepts(declared_by: Key, key: Key) -> bool {
    if COMMON.contains(&key) {
        return true;
    }
    let realm = matches!(key, Key::Server | Key::Client | Key::Plugin);
    match declared_by {
        Key::Class => realm || key == Key::Index,
        Key::Function => {
            realm || matches!(key, Key::Param | Key::Return | Key::Error | Key::Yields)
        }
        Key::Prop => realm || matches!(key, Key::Prop | Key::Readonly),
        Key::Type | Key::Interface => matches!(key, Key::Type | Key::Field),
        _ => true,
    }
}

/// Reports tags Moonwave rejects together, and with `moonwave` a declaration it can't place.
pub(crate) fn check(tags: &[Tag], moonwave: bool, problems: &mut Vec<Problem>) {
    let keys: Vec<Option<Key>> = tags.iter().map(|tag| key(&tag.kind)).collect();
    let first = |key: Key| keys.iter().position(|&k| k == Some(key));
    let mut reported = vec![false; tags.len()];
    let mut report = |index: usize, message: String| {
        if !reported[index] {
            reported[index] = true;
            problems.push(Problem::new(
                tags[index].line,
                ProblemKind::Conflict,
                message,
            ));
        }
    };

    for (index, &key) in keys.iter().enumerate() {
        let Some(key) = key.filter(|key| !REPEATABLE.contains(key)) else {
            continue;
        };
        let Some(earlier) = first(key).filter(|&earlier| earlier < index) else {
            continue;
        };
        let line = tags[earlier].line;
        let message = if key == Key::Function {
            format!(
                "Only one of @function and @method is allowed per comment (first on line {line})"
            )
        } else {
            format!(
                "Only one @{} is allowed per comment (first on line {line})",
                tags[index].kind.name()
            )
        };
        report(index, message);
    }

    for &(a, b) in EXCLUSIVE {
        if let (Some(a), Some(b)) = (first(a), first(b)) {
            let (earlier, later) = if a < b { (a, b) } else { (b, a) };
            report(
                later,
                format!(
                    "@{} cannot be combined with @{} (line {})",
                    tags[later].kind.name(),
                    tags[earlier].kind.name(),
                    tags[earlier].line
                ),
            );
        }
    }

    let declaration = keys.iter().position(|key| {
        matches!(
            key,
            Some(Key::Class | Key::Function | Key::Prop | Key::Type | Key::Interface)
        )
    });
    let Some(declaration) = declaration else {
        return;
    };
    let declared_by = keys[declaration].unwrap_or(Key::Class);
    let declaring = tags[declaration].kind.name();
    for (index, key) in keys.iter().enumerate() {
        if let Some(key) = *key
            && !accepts(declared_by, key)
        {
            let tag = tags[index].kind.name();
            report(
                index,
                format!("@{tag} does not apply to an item declared with @{declaring}"),
            );
        }
    }

    let unplaced = declared_by != Key::Class
        && first(Key::Within).is_none()
        && !declared_name(&tags[declaration].kind).is_some_and(is_qualified);
    if moonwave && unplaced {
        problems.push(Problem::new(
            tags[declaration].line,
            ProblemKind::NotMoonwave,
            "Moonwave needs @within, or a qualified name such as `Class.member`, to place this",
        ));
    }
}

fn declared_name(kind: &TagKind) -> Option<&str> {
    match kind {
        TagKind::Function(name)
        | TagKind::Method(name)
        | TagKind::Interface(name)
        | TagKind::Prop { name, .. }
        | TagKind::Type { name, .. } => Some(name),
        _ => None,
    }
}

fn is_qualified(name: &str) -> bool {
    name.split_once('.')
        .is_some_and(|(owner, member)| !owner.is_empty() && !member.is_empty())
}
