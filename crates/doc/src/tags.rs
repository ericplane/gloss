//! The grammar of one tag line, as Moonwave reads it.

use crate::{Problem, ProblemKind, TagKind};

/// Whether a `.` line is the field shorthand `.name type`, not prose such as `...and more`.
pub(crate) fn is_field_line(line: &str) -> bool {
    line.strip_prefix('.')
        .and_then(|rest| rest.chars().next())
        .is_some_and(|c| c.is_alphabetic() || c == '_' || c == '[')
}

/// Parses a tag line; `None` when it lacks a required argument, which goes into `problems`.
pub(crate) fn parse_line(
    text: &str,
    line: usize,
    moonwave: bool,
    problems: &mut Vec<Problem>,
) -> Option<TagKind> {
    let mut out = Out {
        line,
        moonwave,
        problems,
    };
    if let Some(rest) = text.strip_prefix('.') {
        return field(rest, "a `.field` line", &mut out);
    }
    let body = text.strip_prefix('@').unwrap_or(text);
    let name_len = body.find(char::is_whitespace).unwrap_or(body.len());
    let (name, after) = body.split_at(name_len);
    let rest = after.trim();

    // Moonwave takes the tag name to be everything up to the first space.
    if KNOWN.contains(&name) && !rest.is_empty() && !after.starts_with(' ') {
        out.not_moonwave(format!(
            "Moonwave needs a space after `@{name}`, not a tab; it reads this as an unknown tag"
        ));
    }

    match name {
        "yields" => Some(marker(TagKind::Yields, name, rest, &mut out)),
        "server" => Some(marker(TagKind::Server, name, rest, &mut out)),
        "client" => Some(marker(TagKind::Client, name, rest, &mut out)),
        "plugin" => Some(marker(TagKind::Plugin, name, rest, &mut out)),
        "private" => Some(marker(TagKind::Private, name, rest, &mut out)),
        "ignore" => Some(marker(TagKind::Ignore, name, rest, &mut out)),
        "readonly" => Some(marker(TagKind::Readonly, name, rest, &mut out)),
        "unreleased" => Some(marker(TagKind::Unreleased, name, rest, &mut out)),

        "class" => whole(rest, "@class needs a class name", &mut out).map(TagKind::Class),
        "within" => whole(rest, "@within needs a class name", &mut out).map(TagKind::Within),
        "function" => {
            whole(rest, "@function needs a function name", &mut out).map(TagKind::Function)
        }
        "method" => whole(rest, "@method needs a method name", &mut out).map(TagKind::Method),
        "interface" => {
            whole(rest, "@interface needs an interface name", &mut out).map(TagKind::Interface)
        }
        "since" => whole(rest, "@since needs a version", &mut out).map(TagKind::Since),
        "tag" => whole(rest, "@tag needs a tag name", &mut out).map(TagKind::Tag),
        "__index" => whole(
            rest,
            "@__index needs the name of the `__index` table",
            &mut out,
        )
        .map(TagKind::Index),

        "prop" => named_type(rest, "prop", "property", &mut out)
            .map(|(name, ty)| TagKind::Prop { name, ty }),
        "type" => {
            named_type(rest, "type", "type", &mut out).map(|(name, ty)| TagKind::Type { name, ty })
        }
        "field" => field(rest, "@field", &mut out),
        "param" => param(rest, &mut out),
        "return" => return_tag(rest, &mut out),
        "error" => error_tag(rest, &mut out),
        // Moonwave wants a space after `@deprecated`, even with nothing after it.
        "deprecated" => Some(deprecated(rest, !after.contains(' '), &mut out)),
        "external" => external(rest, &mut out),

        _ => Some(TagKind::Unknown {
            name: name.to_owned(),
            rest: rest.to_owned(),
        }),
    }
}

/// Every tag name Moonwave accepts, without `@`.
const KNOWN: &[&str] = &[
    "yields",
    "server",
    "client",
    "plugin",
    "private",
    "ignore",
    "readonly",
    "unreleased",
    "class",
    "within",
    "function",
    "method",
    "interface",
    "since",
    "tag",
    "__index",
    "prop",
    "type",
    "field",
    "param",
    "return",
    "error",
    "deprecated",
    "external",
];

/// Where problems for the current line go.
struct Out<'p> {
    line: usize,
    moonwave: bool,
    problems: &'p mut Vec<Problem>,
}

impl Out<'_> {
    fn push(&mut self, kind: ProblemKind, message: impl Into<String>) {
        self.problems.push(Problem::new(self.line, kind, message));
    }

    fn missing(&mut self, message: impl Into<String>) -> Option<TagKind> {
        self.push(ProblemKind::MissingArgument, message);
        None
    }

    fn not_moonwave(&mut self, message: impl Into<String>) {
        if self.moonwave {
            self.push(ProblemKind::NotMoonwave, message);
        }
    }
}

/// A tag with no arguments.
fn marker(tag: TagKind, name: &str, rest: &str, out: &mut Out) -> TagKind {
    if !rest.is_empty() {
        out.push(
            ProblemKind::IgnoredText,
            format!("@{name} takes no argument, so `{rest}` is ignored"),
        );
    }
    tag
}

/// A tag whose argument is the whole rest of the line.
fn whole(rest: &str, missing: &str, out: &mut Out) -> Option<String> {
    if rest.is_empty() {
        out.missing(missing);
        return None;
    }
    Some(rest.to_owned())
}

/// `@prop` and `@type`: a name, then the type. There is no description.
fn named_type(
    rest: &str,
    tag: &str,
    noun: &str,
    out: &mut Out,
) -> Option<(String, Option<String>)> {
    let (name, ty) = split_name(rest);
    if name.is_empty() {
        out.missing(format!("@{tag} needs a {noun} name"));
        return None;
    }
    if ty.is_none() {
        out.not_moonwave(format!("Moonwave requires a type after the {noun} name"));
    }
    Some((name.to_owned(), ty.map(str::to_owned)))
}

/// `@field` and `.field`: a name, an optional type, an optional description.
fn field(rest: &str, form: &str, out: &mut Out) -> Option<TagKind> {
    let (head, desc) = split_desc(rest);
    let (name, ty) = split_name(head);
    if name.is_empty() {
        return out.missing(format!("{form} needs a field name"));
    }
    if ty.is_none() {
        out.not_moonwave("Moonwave requires a type after the field name");
    }
    Some(TagKind::Field {
        name: name.to_owned(),
        ty: ty.map(str::to_owned),
        desc: desc.map(str::to_owned),
    })
}

fn param(rest: &str, out: &mut Out) -> Option<TagKind> {
    let (head, desc) = split_desc(rest);
    let (name, ty) = split_name(head);
    if name.is_empty() {
        return out.missing("@param needs a parameter name");
    }
    Some(TagKind::Param {
        name: name.to_owned(),
        ty: ty.map(str::to_owned),
        desc: desc.map(str::to_owned),
    })
}

fn return_tag(rest: &str, out: &mut Out) -> Option<TagKind> {
    let (ty, desc) = split_desc(rest);
    let ty = non_empty(ty);
    if ty.is_none() {
        if desc.is_none() {
            return out.missing("@return needs a type or a `-- description`");
        }
        out.not_moonwave("Moonwave requires a type before the `--` of a @return");
    }
    Some(TagKind::Return {
        ty: ty.map(str::to_owned),
        desc: desc.map(str::to_owned),
    })
}

fn error_tag(rest: &str, out: &mut Out) -> Option<TagKind> {
    let (ty, desc) = split_desc(rest);
    if ty.is_empty() {
        return out.missing("@error needs an error type, such as `\"NotFound\"`");
    }
    Some(TagKind::Error {
        ty: ty.to_owned(),
        desc: desc.map(str::to_owned),
    })
}

/// `@deprecated [version] [-- desc]`; `bare` when no space follows the tag name.
fn deprecated(rest: &str, bare: bool, out: &mut Out) -> TagKind {
    if bare {
        out.not_moonwave("Moonwave requires text after @deprecated, such as the version");
    }
    let (version, desc) = split_desc(rest);
    TagKind::Deprecated {
        version: non_empty(version).map(str::to_owned),
        desc: desc.map(str::to_owned),
    }
}

fn external(rest: &str, out: &mut Out) -> Option<TagKind> {
    let (name, url) = match rest.split_once(char::is_whitespace) {
        Some((name, url)) => (name, url.trim()),
        None => (rest, ""),
    };
    if name.is_empty() {
        return out.missing("@external needs a type name and a URL");
    }
    if url.is_empty() {
        return out.missing(format!("@external needs a URL after `{name}`"));
    }
    Some(TagKind::External {
        name: name.to_owned(),
        url: url.to_owned(),
    })
}

fn non_empty(text: &str) -> Option<&str> {
    Some(text).filter(|text| !text.is_empty())
}

/// Splits `type -- description` at the first `--` outside a string literal, both sides trimmed.
pub(crate) fn split_desc(text: &str) -> (&str, Option<&str>) {
    match separator(text) {
        Some(at) => (text[..at].trim(), non_empty(text[at + 2..].trim())),
        None => (text.trim(), None),
    }
}

fn separator(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        match quote {
            Some(_) if byte == b'\\' => i += 1,
            Some(q) if byte == q => quote = None,
            None if byte == b'-' && bytes.get(i + 1) == Some(&b'-') => return Some(i),
            None if (byte == b'"' || byte == b'\'') && opens_literal(bytes, i) => {
                quote = Some(byte);
            }
            _ => {}
        }
        i += 1;
    }
    // An unclosed literal swallowed every `--`: use the first one after all.
    text.find("--")
}

/// Whether a quote at `at` can open a string literal, which the one in `don't` cannot.
fn opens_literal(bytes: &[u8], at: usize) -> bool {
    at == 0
        || matches!(
            bytes[at - 1],
            b' ' | b'\t' | b'(' | b'[' | b'{' | b'<' | b'|' | b'&' | b',' | b':' | b'=' | b'?'
        )
}

/// Splits `name type` at the first whitespace outside brackets, so `Map<K, V>` stays whole.
pub(crate) fn split_name(text: &str) -> (&str, Option<&str>) {
    let text = text.trim();
    let mut depth = 0usize;
    for (i, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' | '>' => depth = depth.saturating_sub(1),
            c if c.is_whitespace() && depth == 0 => {
                return (&text[..i], non_empty(text[i..].trim()));
            }
            _ => {}
        }
    }
    if depth > 0
        && let Some((name, ty)) = text.split_once(char::is_whitespace)
    {
        return (name, non_empty(ty.trim()));
    }
    (text, None)
}
