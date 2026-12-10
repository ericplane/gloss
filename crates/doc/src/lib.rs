//! Doc comment reader: Moonwave tags, `---` comments and one-line summaries.
//!
//! Reads Moonwave's grammar; what Moonwave rejects is still read and reported as a [`Problem`].

use serde::{Deserialize, Serialize};

mod lines;
mod prose;
mod tags;
mod validate;

#[cfg(test)]
mod tests;

/// Which comment syntax a [`RawComment`] came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommentKind {
    /// A long comment, `--[=[ ... ]=]`. Moonwave reads only level 1.
    Block {
        /// Number of `=` signs; 0 for `--[[ ]]`.
        level: usize,
    },
    /// A group of consecutive `---` lines.
    TripleDash,
    /// A group of consecutive plain `--` lines.
    DoubleDash,
}

/// The text of one comment, as found by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawComment<'a> {
    /// Which syntax the comment used.
    pub kind: CommentKind,
    /// A block's body between its brackets, or every line of a group (separators included)
    /// with only its dashes removed, joined by `\n`.
    pub text: &'a str,
    /// 1-based file line of the first line of `text`.
    pub first_line: usize,
}

/// A parsed doc comment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocBlock {
    /// Every line that is not a tag, dedented, without blank lines at either end.
    pub description: String,
    /// The file line of each line of `description`.
    pub description_lines: Vec<usize>,
    /// The tags in source order.
    pub tags: Vec<Tag>,
    /// What was wrong or not portable, in line order.
    pub problems: Vec<Problem>,
    /// The description is indented deeper than the tags, so deleting them would dedent it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub description_indented: bool,
}

/// One tag line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tag {
    /// 1-based file line of the tag.
    pub line: usize,
    /// What the tag says.
    pub kind: TagKind,
}

/// A tag and its trimmed arguments. Below, `<x>` is required and `[x]` optional; a tag
/// missing a required argument is dropped and reported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TagKind {
    /// `@class <name>`. The name is the whole rest of the line.
    Class(String),
    /// `@within <class>`. The class is the whole rest of the line.
    Within(String),
    /// `@function <name>`.
    Function(String),
    /// `@method <name>`.
    Method(String),
    /// `@prop <name> [type]`. A `-- text` after the type is part of the type.
    Prop {
        name: String,
        /// Everything after the name.
        ty: Option<String>,
    },
    /// `@type <name> [type]`. Same shape as [`TagKind::Prop`].
    Type {
        /// May carry generics: `Map<K, V>`.
        name: String,
        /// Everything after the name.
        ty: Option<String>,
    },
    /// `@interface <name>`. Its fields are [`TagKind::Field`] tags.
    Interface(String),
    /// `@field <name> [type] [-- desc]`, or the shorthand `.name [type] [-- desc]`.
    Field {
        name: String,
        ty: Option<String>,
        /// Text after `--`.
        desc: Option<String>,
    },
    /// `@param <name> [type] [-- desc]`. A trailing `?` on the name is kept.
    Param {
        /// Parameter name, `...` for varargs.
        name: String,
        ty: Option<String>,
        /// Text after `--`.
        desc: Option<String>,
    },
    /// `@return [type] [-- desc]`, one per returned value.
    Return {
        ty: Option<String>,
        /// Text after `--`.
        desc: Option<String>,
    },
    /// `@error <type> [-- desc]`, one per error the function can raise.
    Error {
        /// Often a string literal such as `"NotFound"`.
        ty: String,
        /// Text after `--`.
        desc: Option<String>,
    },
    /// `@yields`: the function yields.
    Yields,
    /// `@server`: usable on the server only.
    Server,
    /// `@client`: usable on the client only.
    Client,
    /// `@plugin`: usable in plugins only.
    Plugin,
    /// `@private`: hidden unless private items are shown.
    Private,
    /// `@ignore`: left out of generated docs.
    Ignore,
    /// `@readonly`: a property that callers must not assign.
    Readonly,
    /// `@unreleased`: only in pre-release versions.
    Unreleased,
    /// `@since <version>`.
    Since(String),
    /// `@deprecated [version] [-- desc]`. Without `--`, all the text is the version.
    Deprecated {
        /// Text before `--`.
        version: Option<String>,
        /// Text after `--`.
        desc: Option<String>,
    },
    /// `@tag <name>`: a free-form label. The name is the whole rest of the line.
    Tag(String),
    /// `@external <name> <url>`: links a type name to outside documentation.
    External {
        name: String,
        url: String,
    },
    /// `@__index <name>`: the name of a class's `__index` table.
    Index(String),
    /// Any other `@name`, kept for diagnostics. `name` has no `@`.
    Unknown {
        name: String,
        /// The rest of the line, trimmed.
        rest: String,
    },
}

impl TagKind {
    /// The tag's name without `@`. The `.name` shorthand is `field`.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            TagKind::Class(_) => "class",
            TagKind::Within(_) => "within",
            TagKind::Function(_) => "function",
            TagKind::Method(_) => "method",
            TagKind::Prop { .. } => "prop",
            TagKind::Type { .. } => "type",
            TagKind::Interface(_) => "interface",
            TagKind::Field { .. } => "field",
            TagKind::Param { .. } => "param",
            TagKind::Return { .. } => "return",
            TagKind::Error { .. } => "error",
            TagKind::Yields => "yields",
            TagKind::Server => "server",
            TagKind::Client => "client",
            TagKind::Plugin => "plugin",
            TagKind::Private => "private",
            TagKind::Ignore => "ignore",
            TagKind::Readonly => "readonly",
            TagKind::Unreleased => "unreleased",
            TagKind::Since(_) => "since",
            TagKind::Deprecated { .. } => "deprecated",
            TagKind::Tag(_) => "tag",
            TagKind::External { .. } => "external",
            TagKind::Index(_) => "__index",
            TagKind::Unknown { name, .. } => name,
        }
    }
}

/// Something wrong or not portable in a comment. The parse still succeeds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    /// 1-based file line it concerns.
    pub line: usize,
    pub kind: ProblemKind,
    /// A sentence for a human.
    pub message: String,
}

/// The category of a [`Problem`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemKind {
    /// A tag lacks a required argument, such as `@param` with no name; the tag is dropped.
    MissingArgument,
    /// Text after a tag that takes none, such as `@yields forever`; the text is ignored.
    IgnoredText,
    /// A tag repeated or combined with one Moonwave excludes, such as two `@within` tags.
    Conflict,
    /// A code fence that is never closed; the tags after it are still read.
    UnclosedFence,
    /// Read here, but rejected or read differently by Moonwave, such as `@prop` with no type.
    /// Only reported for `--[=[ ]=]` blocks and `---` groups.
    NotMoonwave,
}

/// The kind of item a comment declares with an explicit tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeclaredKind {
    /// `@class`.
    Class,
    /// `@function`.
    Function,
    /// `@method`.
    Method,
    /// `@prop`.
    Prop,
    /// `@type`.
    Type,
    /// `@interface`.
    Interface,
}

/// A `@param` tag, borrowed from a [`DocBlock`] by [`DocBlock::params`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParamRef<'a> {
    /// 1-based file line of the tag.
    pub line: usize,
    /// Parameter name as written, possibly ending in `?`.
    pub name: &'a str,
    #[serde(borrow)]
    pub ty: Option<&'a str>,
    /// Text after `--`.
    #[serde(borrow)]
    pub desc: Option<&'a str>,
}

/// A `@return` tag, borrowed from a [`DocBlock`] by [`DocBlock::returns`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReturnRef<'a> {
    /// 1-based file line of the tag.
    pub line: usize,
    #[serde(borrow)]
    pub ty: Option<&'a str>,
    /// Text after `--`.
    #[serde(borrow)]
    pub desc: Option<&'a str>,
}

/// Parses one doc comment. Never fails: anything odd ends up in [`DocBlock::problems`].
#[must_use]
pub fn parse(raw: &RawComment) -> DocBlock {
    let layout = match raw.kind {
        CommentKind::Block { .. } => lines::Layout::Block,
        CommentKind::TripleDash | CommentKind::DoubleDash => lines::Layout::LineComment,
    };
    let moonwave = matches!(
        raw.kind,
        CommentKind::Block { level: 1 } | CommentKind::TripleDash
    );
    parse_text(raw.text, raw.first_line, layout, moonwave)
}

/// Parses a docs-folder entry, the text under a symbol's heading, with the grammar of [`parse`].
#[must_use]
pub fn parse_entry(text: &str, first_line: usize) -> DocBlock {
    parse_text(text, first_line, lines::Layout::Plain, false)
}

fn parse_text(text: &str, first_line: usize, layout: lines::Layout, moonwave: bool) -> DocBlock {
    let laid = lines::lay_out(text, first_line, layout);
    let mut problems = Vec::new();

    if moonwave {
        if let Some(line) = laid.opener_text {
            problems.push(Problem::new(
                line,
                ProblemKind::NotMoonwave,
                "Moonwave needs a line break after `--[=[`; it rejects text on the opening line",
            ));
        }
        if let Some(line) = laid.mixed_indent {
            problems.push(Problem::new(
                line,
                ProblemKind::NotMoonwave,
                "This line is not indented like the first one; Moonwave rejects mixed indentation",
            ));
        }
    }
    for &line in &laid.unclosed_fences {
        problems.push(Problem::new(
            line,
            ProblemKind::UnclosedFence,
            "This code fence is never closed, so the rest of the description renders as code",
        ));
    }

    let mut tags = Vec::new();
    let mut desc: Vec<(usize, &str)> = Vec::new();
    for line in &laid.lines {
        if line.skip {
            continue;
        }
        let text = line.text;
        let tag_like = line.is_base() && (text.starts_with('@') || text.starts_with('.'));
        if line.fenced || !tag_like {
            if moonwave && line.fenced && tag_like {
                problems.push(Problem::new(
                    line.number,
                    ProblemKind::NotMoonwave,
                    "Moonwave reads this line as a tag even though it is inside a code fence",
                ));
            }
            desc.push((line.number, if line.is_blank() { "" } else { text }));
            continue;
        }
        if text.starts_with('.') && !tags::is_field_line(text) {
            if moonwave {
                problems.push(Problem::new(
                    line.number,
                    ProblemKind::NotMoonwave,
                    "Moonwave reads every line starting with `.` as a field",
                ));
            }
            desc.push((line.number, text));
            continue;
        }
        if let Some(kind) = tags::parse_line(text, line.number, moonwave, &mut problems) {
            tags.push(Tag {
                line: line.number,
                kind,
            });
        }
    }

    let start = desc
        .iter()
        .position(|(_, t)| !t.is_empty())
        .unwrap_or(desc.len());
    let end = desc
        .iter()
        .rposition(|(_, t)| !t.is_empty())
        .map_or(start, |i| i + 1);
    let desc = &desc[start..end];

    validate::check(&tags, moonwave, &mut problems);
    problems.sort_by_key(|p| p.line);

    let description_indented =
        !desc.is_empty() && desc.iter().filter(|(_, t)| !t.is_empty()).all(|(_, t)| t.starts_with([' ', '\t']));
    DocBlock {
        description: desc.iter().map(|(_, t)| *t).collect::<Vec<_>>().join("\n"),
        description_lines: desc.iter().map(|(n, _)| *n).collect(),
        tags,
        problems,
        description_indented,
    }
}

impl Problem {
    fn new(line: usize, kind: ProblemKind, message: impl Into<String>) -> Self {
        Problem {
            line,
            kind,
            message: message.into(),
        }
    }
}

impl DocBlock {
    /// The description's first prose paragraph on one line; empty when there is none.
    #[must_use]
    pub fn summary(&self) -> String {
        prose::summary(&self.description)
    }

    /// The first sentence of [`summary`](Self::summary), or all of it when it has no stop.
    #[must_use]
    pub fn first_sentence(&self) -> String {
        prose::first_sentence(&self.summary())
    }

    /// The file line of the first description line, if there is a description.
    #[must_use]
    pub fn description_line(&self) -> Option<usize> {
        self.description_lines.first().copied()
    }

    /// The class the comment belongs to: its `@within`, else `Signal` for `@function Signal.new`.
    #[must_use]
    pub fn within(&self) -> Option<&str> {
        self.explicit_within()
            .or_else(|| self.qualified_name().map(|(owner, _)| owner))
    }

    /// The `@param` tags in order.
    pub fn params(&self) -> impl Iterator<Item = ParamRef<'_>> {
        self.tags.iter().filter_map(|tag| match &tag.kind {
            TagKind::Param { name, ty, desc } => Some(ParamRef {
                line: tag.line,
                name,
                ty: ty.as_deref(),
                desc: desc.as_deref(),
            }),
            _ => None,
        })
    }

    /// The `@return` tags in order, one per returned value.
    pub fn returns(&self) -> impl Iterator<Item = ReturnRef<'_>> {
        self.tags.iter().filter_map(|tag| match &tag.kind {
            TagKind::Return { ty, desc } => Some(ReturnRef {
                line: tag.line,
                ty: ty.as_deref(),
                desc: desc.as_deref(),
            }),
            _ => None,
        })
    }

    /// Whether the comment has `@ignore`.
    #[must_use]
    pub fn is_ignored(&self) -> bool {
        self.tags.iter().any(|tag| tag.kind == TagKind::Ignore)
    }

    /// Whether the comment has `@private`.
    #[must_use]
    pub fn is_private(&self) -> bool {
        self.tags.iter().any(|tag| tag.kind == TagKind::Private)
    }

    /// What the comment's first kind tag (`@class`, `@function`, ...) declares, if it has one.
    #[must_use]
    pub fn declared_kind(&self) -> Option<DeclaredKind> {
        self.declaration().map(|(kind, _)| kind)
    }

    /// The declared name, without a `Class.` prefix that stands in for `@within`.
    #[must_use]
    pub fn declared_name(&self) -> Option<&str> {
        let (_, name) = self.declaration()?;
        if self.explicit_within().is_none()
            && let Some((_, member)) = self.qualified_name()
        {
            return Some(member);
        }
        Some(name)
    }

    fn explicit_within(&self) -> Option<&str> {
        self.tags.iter().find_map(|tag| match &tag.kind {
            TagKind::Within(class) => Some(class.as_str()),
            _ => None,
        })
    }

    fn declaration(&self) -> Option<(DeclaredKind, &str)> {
        self.tags.iter().find_map(|tag| match &tag.kind {
            TagKind::Class(name) => Some((DeclaredKind::Class, name.as_str())),
            TagKind::Function(name) => Some((DeclaredKind::Function, name.as_str())),
            TagKind::Method(name) => Some((DeclaredKind::Method, name.as_str())),
            TagKind::Prop { name, .. } => Some((DeclaredKind::Prop, name.as_str())),
            TagKind::Type { name, .. } => Some((DeclaredKind::Type, name.as_str())),
            TagKind::Interface(name) => Some((DeclaredKind::Interface, name.as_str())),
            _ => None,
        })
    }

    /// `Owner.member` split at the first `.`, for every declaration but a class.
    fn qualified_name(&self) -> Option<(&str, &str)> {
        match self.declaration()? {
            (DeclaredKind::Class, _) => None,
            (_, name) => name
                .split_once('.')
                .filter(|(owner, member)| !owner.is_empty() && !member.is_empty()),
        }
    }
}
