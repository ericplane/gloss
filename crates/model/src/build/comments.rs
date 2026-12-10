//! The comments of one file as units: `--[=[ ]=]` blocks and `---` groups are doc units;
//! `--[[ ]]` blocks and `--` groups are plain units, never docs but maybe a note. A *gap* is
//! the run of comments between two code tokens; units never cross gaps.

use std::collections::HashMap;

use gloss_doc::{CommentKind as DocKind, DocBlock, RawComment};
use gloss_syntax::{Comment, CommentKind, DeclKind, FileSyntax, Leading, Owner, Value};

use crate::DocForm;

/// A gap: `(file, first comment, end comment)`.
pub(super) type GapKey = (usize, usize, usize);

/// One file of the surface, with its units and gaps.
pub(super) struct FileInfo<'a> {
    pub rel: String,
    pub syntax: &'a FileSyntax,
    /// What each gap sits above (the first owner when several share it).
    pub owner_of: HashMap<(usize, usize), Owner>,
    /// Whether a blank line separates each gap from the code below it.
    pub blank_after: HashMap<(usize, usize), bool>,
    /// Comments ending before this line are the file header.
    pub first_code_line: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UnitKind {
    /// `--[=[ ]=]` (any level above 0) or `---` lines.
    Doc,
    /// `--[[ ]]` or `--` lines.
    Plain,
    /// An entry in a docs-folder Markdown file; it has no source file and no gap.
    Entry,
}

/// One comment the docs can come from.
pub(super) struct Unit {
    pub file: usize,
    /// One past the index of the unit's last comment in the file.
    pub end: usize,
    pub kind: UnitKind,
    pub form: DocForm,
    pub start_line: u32,
    pub end_line: u32,
    pub gap: Option<GapKey>,
    pub block: DocBlock,
    /// The comment's lines after the dashes, for the plain-comment filters.
    pub lines: Vec<String>,
    /// A `--!strict` or tool directive (`-- selene: allow(...)`) line.
    pub directive: bool,
    /// For an entry: its docs-folder file and index there; `file` is then meaningless.
    pub entry: Option<(usize, usize)>,
}

impl Unit {
    /// One line of prose and no tags.
    pub fn is_one_line(&self) -> bool {
        let text = self.block.description.trim();
        !text.is_empty() && !text.contains('\n') && self.block.tags.is_empty()
    }
}

/// Reads the gaps and units of `syntax`. Units are appended to `units`.
pub(super) fn analyze<'a>(
    index: usize,
    rel: String,
    syntax: &'a FileSyntax,
    sites: &[(usize, usize, bool)],
    units: &mut Vec<Unit>,
) -> FileInfo<'a> {
    let count = syntax.comments.len();
    let mut gap_of: Vec<Option<(usize, usize)>> = vec![None; count];
    let mut owner_of = HashMap::new();
    let mut blank_after = HashMap::new();

    let mut mark = |start: usize, end: usize, blank: bool, gap_of: &mut Vec<Option<(usize, usize)>>| {
        let end = end.min(count);
        if start >= end {
            return;
        }
        for slot in gap_of.iter_mut().take(end).skip(start) {
            if slot.is_none() {
                *slot = Some((start, end));
            }
        }
        blank_after.entry((start, end)).or_insert(blank);
    };
    for (range, owner) in syntax.owners() {
        let blank = owner_leading(syntax, &owner).is_some_and(|leading| leading.blank_line_after);
        mark(range.start, range.end, blank, &mut gap_of);
        owner_of.entry((range.start, range.end)).or_insert(owner);
    }
    for &(start, end, blank) in sites {
        mark(start, end, blank, &mut gap_of);
    }

    let first_code_line = syntax
        .decls
        .iter()
        .map(|decl| decl.span.start_line)
        .chain(syntax.module_return.as_ref().map(|ret| ret.span.start_line))
        .min()
        .unwrap_or(u32::MAX);

    let comments = &syntax.comments;
    let mut i = 0;
    while i < count {
        let comment = &comments[i];
        if comment.trailing {
            i += 1;
            continue;
        }
        let gap = gap_of[i];
        let mut end = i + 1;
        let (kind, form) = match comment.kind {
            CommentKind::Block { level } if level > 0 => (UnitKind::Doc, DocForm::Block),
            CommentKind::Block { .. } => (UnitKind::Plain, DocForm::Block),
            CommentKind::TripleDash => {
                while end < count
                    && joins(&comments[end - 1], &comments[end])
                    && gap_of[end] == gap
                    && (comments[end].kind == CommentKind::TripleDash || is_separator(&comments[end]))
                {
                    end += 1;
                }
                while end > i + 1 && is_separator(&comments[end - 1]) {
                    end -= 1;
                }
                (UnitKind::Doc, DocForm::TripleDash)
            }
            CommentKind::DoubleDash => {
                // A directive line stands alone, so it never becomes part of the docs.
                if !is_directive(&comment.text) {
                    while end < count
                        && joins(&comments[end - 1], &comments[end])
                        && gap_of[end] == gap
                        && comments[end].kind == CommentKind::DoubleDash
                        && !is_directive(&comments[end].text)
                    {
                        end += 1;
                    }
                }
                (UnitKind::Plain, DocForm::DoubleDash)
            }
        };
        let group = &comments[i..end];
        let (text, raw_kind) = match comment.kind {
            CommentKind::Block { level } => (comment.text.clone(), DocKind::Block { level }),
            CommentKind::TripleDash => (join_lines(group), DocKind::TripleDash),
            CommentKind::DoubleDash => (join_lines(group), DocKind::DoubleDash),
        };
        let block = gloss_doc::parse(&RawComment {
            kind: raw_kind,
            text: &text,
            first_line: comment.start_line as usize,
        });
        let lines = match comment.kind {
            CommentKind::Block { .. } => text.lines().map(str::to_string).collect(),
            _ => group.iter().map(|c| c.text.clone()).collect(),
        };
        units.push(Unit {
            file: index,
            end,
            kind,
            form,
            start_line: comment.start_line,
            end_line: group.last().map_or(comment.end_line, |c| c.end_line),
            gap: gap.map(|(start, end)| (index, start, end)),
            block,
            lines,
            directive: comment.kind == CommentKind::DoubleDash && is_directive(&comment.text),
            entry: None,
        });
        i = end;
    }

    FileInfo { rel, syntax, owner_of, blank_after, first_code_line }
}

/// A `--!` directive or a tool's control comment.
pub(super) fn is_directive(text: &str) -> bool {
    const TOOLS: [&str; 9] =
        ["selene:", "stylua:", "luacheck:", "luau-lsp", "@diagnostic", "#region", "#endregion", "eslint", "prettier"];
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    text.starts_with('!') || TOOLS.iter().any(|tool| lower.starts_with(tool))
}

/// The next comment continues a group: no trailing code, no blank line.
fn joins(previous: &Comment, next: &Comment) -> bool {
    !next.trailing && next.start_line <= previous.end_line.saturating_add(1)
}

/// A `-----` line.
fn is_separator(comment: &Comment) -> bool {
    comment.kind == CommentKind::DoubleDash && {
        let text = comment.text.trim();
        !text.is_empty() && text.chars().all(|c| c == '-')
    }
}

fn join_lines(group: &[Comment]) -> String {
    let lines: Vec<&str> = group.iter().map(|c| c.text.as_str()).collect();
    lines.join("\n")
}

/// The leading comments an owner points at.
pub(super) fn owner_leading<'a>(syntax: &'a FileSyntax, owner: &Owner) -> Option<&'a Leading> {
    match owner {
        Owner::Decl(id) => syntax.decls.get(*id).map(|decl| &decl.leading),
        Owner::TableField { decl, path } => {
            let value = decl_value(syntax, *decl)?;
            table_field(value, path).map(|field| &field.leading)
        }
        Owner::TypeField { decl, index } => match &syntax.decls.get(*decl)?.kind {
            DeclKind::TypeAlias(alias) => alias.fields.as_ref()?.get(*index).map(|field| &field.leading),
            _ => None,
        },
        Owner::ReturnField { scope, ret, value, path } => {
            let value = syntax.scopes.get(*scope)?.returns.get(*ret)?.values.get(*value)?;
            table_field(value, path).map(|field| &field.leading)
        }
    }
}

/// The value a `local` or assignment holds.
pub(super) fn decl_value(syntax: &FileSyntax, decl: usize) -> Option<&Value> {
    match &syntax.decls.get(decl)?.kind {
        DeclKind::Local(local) => local.value.as_ref(),
        DeclKind::Assign(assign) => assign.value.as_ref(),
        _ => None,
    }
}

/// The table-constructor field at `path`: indices through nested constructors, outermost first.
pub(super) fn table_field<'a>(value: &'a Value, path: &[usize]) -> Option<&'a gloss_syntax::TableField> {
    let mut fields = value.table_fields()?;
    let mut found = None;
    for (depth, &index) in path.iter().enumerate() {
        let field = fields.get(index)?;
        found = Some(field);
        if depth + 1 < path.len() {
            fields = field.value.table_fields()?;
        }
    }
    found
}

/// Whether a plain unit reads as prose about the code below it: not a directive, banner,
/// section label, file header, license, to-do note or commented-out code.
pub(super) fn is_prose(unit: &Unit, file: &FileInfo) -> bool {
    if unit.kind != UnitKind::Plain || unit.directive || unit.block.description.trim().is_empty() {
        return false;
    }
    if unit.end_line < file.first_code_line {
        return false;
    }
    let lines: Vec<&str> = unit.lines.iter().map(|line| line.trim()).filter(|line| !line.is_empty()).collect();
    let Some(first) = lines.first() else { return false };
    if lines.iter().any(|line| line.starts_with('!') || is_banner(line)) {
        return false;
    }
    if lines.iter().any(|line| is_directive(line)) {
        return false;
    }
    const NOTES: [&str; 6] = ["TODO", "FIXME", "HACK", "XXX", "BUG", "NOTE("];
    if NOTES.iter().any(|note| first.starts_with(note)) {
        return false;
    }
    if lines.len() == 1 && is_section_label(first) {
        return false;
    }
    let lower = unit.block.description.to_ascii_lowercase();
    if ["copyright", "license", "spdx-", "(c) "].iter().any(|word| lower.contains(word)) {
        return false;
    }
    let code = lines.iter().filter(|line| looks_like_code(line)).count();
    !(looks_like_code(first) || code * 2 >= lines.len())
}

/// Whether a doc comment has a line starting with a placing or declaring tag, even a malformed one.
pub(super) fn meant_for_docs(unit: &Unit) -> bool {
    const TAGS: [&str; 7] = ["@class", "@within", "@function", "@method", "@prop", "@type", "@interface"];
    unit.lines.iter().any(|line| {
        let text = line.trim_start().trim_start_matches('-').trim_start();
        TAGS.iter().any(|tag| {
            text.strip_prefix(tag).is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
        })
    })
}

/// A group label such as `-- services`: up to three words, lowercase first, no punctuation or code.
fn is_section_label(line: &str) -> bool {
    line.split_whitespace().count() <= 3
        && line.starts_with(|c: char| c.is_lowercase())
        && !line.contains(['.', ',', ':', ';', '?', '!', '(', '`', '=', '"', '\''])
}

/// A line of only `-`, `=`, `*`, `#`, `~` or `_` (three or more).
fn is_banner(line: &str) -> bool {
    line.len() >= 3 && line.chars().all(|c| matches!(c, '-' | '=' | '*' | '#' | '~' | '_'))
}

/// A heuristic for commented-out Luau: keywords, block ends, assignments and bare calls.
pub(super) fn looks_like_code(line: &str) -> bool {
    let line = line.trim();
    if line.is_empty() {
        return false;
    }
    const STARTS: [&str; 22] = [
        "local ", "function ", "function(", "return ", "if ", "elseif ", "for ", "while ", "until ", "repeat",
        "print(", "warn(", "error(", "assert(", "require(", "self.", "self:", "export type ", "type ",
        "task.", "game:", "workspace.",
    ];
    if STARTS.iter().any(|start| line.starts_with(start)) {
        return true;
    }
    let word_end = line.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(line.len());
    let first_word = &line[..word_end];
    if matches!(first_word, "end" | "else" | "then" | "do" | "break" | "continue") {
        let rest = &line[word_end..];
        if rest.is_empty() || rest.starts_with([')', ',', ';', ' ', '}']) {
            return true;
        }
    }
    if line.ends_with(" then") || line.ends_with(" do") || line.ends_with('{') || line.ends_with(';') {
        return true;
    }
    if matches!(line, "}" | ")" | "})" | "end" | "end)" | "end,") {
        return true;
    }
    // `a.b = value` or `a.b(args)`: a path, then `=` or a call that ends the line.
    let path_end = line
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == ':' || c == '[' || c == ']'))
        .unwrap_or(line.len());
    if path_end > 0 && line.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') {
        let rest = line[path_end..].trim_start();
        if rest.starts_with('=') && !rest.starts_with("==") {
            return true;
        }
        if rest.starts_with('(') && rest.ends_with(')') && path_end == line.len() - rest.len() {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::looks_like_code;

    #[test]
    fn spots_commented_out_code() {
        for line in [
            "local x = 1",
            "x.y = 2",
            "foo(bar)",
            "end",
            "end)",
            "if ready then",
            "for i = 1, 10 do",
            "return value",
            "self.Thing = nil",
        ] {
            assert!(looks_like_code(line), "{line}");
        }
        for line in [
            "Returns the player's data.",
            "If the player leaves, the data is saved.",
            "Shows recent drops for a definition in Studio.",
            "Keeps this field and its subtree off the client.",
            "Calls fn(x) for every record.",
            "See Net.Server for the server half.",
        ] {
            assert!(!looks_like_code(line), "{line}");
        }
    }
}
