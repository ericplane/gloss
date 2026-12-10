//! `field-line`: a `.field` line describes a field the code declares in a table type. The fix
//! moves the description onto the field as a `---` comment, which luau-lsp shows on hover.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::rc::Rc;

use gloss_doc::{CommentKind, RawComment, TagKind};
use gloss_model::types::{fills_any, fills_in, table_fields};
use gloss_model::{CodeSource, DocForm, DocSource, Item, PackageModel};

use super::{display, line, line_is_deletable, symbol};
use crate::{Diagnostic, Fix, FixEdit, Rule};

/// Reports the described `.field` lines of types the code declares. `source` gives a file's
/// text by its path relative to the project root.
pub(super) fn check(
    model: &PackageModel,
    source: &dyn Fn(&str) -> Option<String>,
    out: &mut Vec<Diagnostic>,
) {
    let mut files = Files {
        source,
        texts: HashMap::new(),
    };
    let aliases = model.type_aliases();
    for item in model.items.values() {
        check_type(model, item, &aliases, &mut files, out);
    }
}

/// Source texts, each read once.
struct Files<'s> {
    source: &'s dyn Fn(&str) -> Option<String>,
    texts: HashMap<String, Option<Rc<str>>>,
}

impl Files<'_> {
    fn get(&mut self, file: &str) -> Option<Rc<str>> {
        self.texts
            .entry(file.to_owned())
            .or_insert_with(|| (self.source)(file).map(Rc::from))
            .clone()
    }
}

/// A `.field` line with a description.
struct FieldLine<'m> {
    /// Its file line.
    at: u32,
    name: &'m str,
    ty: Option<&'m str>,
    desc: &'m str,
}

/// Why a `.field` line is reported without a fix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    NotTable,
    NoField,
    Twice,
    Documented,
    Note,
    Linked,
    Packed,
    Unrepresentable,
    Unreadable,
}

/// What becomes of one `.field` line.
enum Plan {
    Report(Reason),
    /// The description moves onto table entry `entry`; `keep` is the line's text with and
    /// without it if the line stays, and `typed` the code's `any` or `string` it fills in.
    Move {
        entry: usize,
        keep: Option<(String, String)>,
        typed: Option<&'static str>,
    },
}

fn check_type(
    model: &PackageModel,
    item: &Item,
    aliases: &BTreeMap<&str, &str>,
    files: &mut Files,
    out: &mut Vec<Diagnostic>,
) {
    let (Some(doc), Some(code)) = (&item.doc, &item.code) else {
        return;
    };
    if !item.kind.is_type() || doc.form == DocForm::Entry {
        return;
    }
    let lines: Vec<FieldLine> = doc
        .block
        .tags
        .iter()
        .filter_map(|tag| match &tag.kind {
            TagKind::Field {
                name,
                ty,
                desc: Some(desc),
            } => Some(FieldLine {
                at: line(tag.line),
                name,
                ty: ty.as_deref(),
                desc,
            }),
            _ => None,
        })
        .collect();
    if lines.is_empty() {
        return;
    }
    let code_text = files.get(&code.file);
    let doc_text = files.get(&doc.file);
    let fields = code.ty.as_deref().and_then(table_fields);
    let table = code_text
        .as_deref()
        .and_then(|text| Table::read(text, code.line))
        .filter(|table| {
            fields.as_ref().is_some_and(|fields| {
                table
                    .entries
                    .iter()
                    .filter_map(|entry| entry.name.as_deref())
                    .eq(fields.iter().map(|(name, _)| name.as_str()))
            })
        });
    let context = Context {
        item,
        doc,
        fields: fields.as_deref(),
        table: table.as_ref(),
        code_text: code_text.as_deref(),
        doc_text: doc_text.as_deref(),
        aliases,
    };
    let plans: Vec<Plan> = lines.iter().map(|field| context.plan(field)).collect();

    // A type on one line is split once, by a fix that every moved line of the type shares.
    let one_line = table.as_ref().filter(|table| table.is_one_line());
    let shared = match (one_line, code_text.as_deref()) {
        (Some(table), Some(text)) => split_fix(code, doc, text, table, &lines, &plans),
        _ => None,
    };
    let ty = display(model, item);
    for (field, plan) in lines.iter().zip(&plans) {
        let diagnostic = Diagnostic::new(Rule::FieldLine, &doc.file, field.at, "")
            .with_symbol(format!("{}.{}", symbol(model, item), field.name));
        out.push(match plan {
            Plan::Report(reason) => {
                let (message, help) = reason.explain(field.name, &ty, &code.file);
                Diagnostic {
                    message,
                    ..diagnostic
                }
                .with_help(help)
            }
            Plan::Move { entry, keep, typed } => {
                let fix = match (&shared, table.as_ref(), code_text.as_deref()) {
                    (Some(fix), ..) => Some(fix.clone()),
                    (None, Some(table), Some(text)) if one_line.is_none() => Some(field_fix(
                        code,
                        doc,
                        text,
                        &table.entries[*entry],
                        field,
                        keep.as_ref(),
                    )),
                    _ => None,
                };
                let access = table.as_ref().is_some_and(|table| table.entries[*entry].access);
                let help = match (keep, typed) {
                    _ if access => "luau-lsp shows no docs on `read` or `write` fields, so the \
                                    fix that moves the description onto the field is only \
                                    suggested"
                        .to_owned(),
                    (_, Some(open)) => format!(
                        "move it onto the field as a `---` comment; keep the line for its type, \
                         which fills in the code's `{open}`"
                    ),
                    (Some(_), None) => {
                        "move it onto the field as a `---` comment; the line stays, without it"
                            .to_owned()
                    }
                    (None, None) => {
                        "move it onto the field as a `---` comment, which luau-lsp shows on hover"
                            .to_owned()
                    }
                };
                let diagnostic = Diagnostic {
                    message: format!(
                        "the description of `.{}` is not on field `{}` of `{ty}` in the code",
                        field.name, field.name
                    ),
                    ..diagnostic
                }
                .with_help(help);
                match fix {
                    Some(fix) => diagnostic.with_fix(fix),
                    None => diagnostic,
                }
            }
        });
    }
}

impl Reason {
    /// The message and help for a line about field `name` of type `ty`, declared in `file`.
    fn explain(self, name: &str, ty: &str, file: &str) -> (String, String) {
        let (message, help) = match self {
            Reason::NotTable => (
                format!("`{ty}` is not a table type, so the description of `.{name}` cannot move onto its field"),
                "gloss moves descriptions only onto the fields of a `{ ... }` type; keep this line".to_owned(),
            ),
            Reason::NoField => (
                format!("`.{name}` names no field of `{ty}`"),
                format!("rename it to a field of `{ty}`, or delete it"),
            ),
            Reason::Twice => (
                format!("`.{name}` is listed more than once in the docs of `{ty}`"),
                format!("keep one `.{name}` line; only the first is read"),
            ),
            Reason::Documented => (
                format!("field `{name}` of `{ty}` already has a doc comment in the code"),
                "keep one description: delete this one, or merge it into the comment".to_owned(),
            ),
            Reason::Note => (
                format!("field `{name}` of `{ty}` has a `--` note in the code"),
                "merge the description into the note by hand, as a `---` comment".to_owned(),
            ),
            Reason::Packed => (
                format!("field `{name}` of `{ty}` shares its line with other code"),
                "put the field on a line of its own, and the fix can move its description"
                    .to_owned(),
            ),
            Reason::Linked => (
                format!("the description of `.{name}` has a link, which gloss reads only from doc blocks"),
                "keep this line: on the field, the link would be neither checked nor resolved"
                    .to_owned(),
            ),
            Reason::Unrepresentable => (
                format!("the description of `.{name}` would read differently as a `---` comment"),
                "move it onto the field by hand".to_owned(),
            ),
            Reason::Unreadable => (
                format!("gloss could not find field `{name}` of `{ty}` in `{file}`"),
                "move the description onto the field by hand".to_owned(),
            ),
        };
        (message, help)
    }
}

/// What one type's `.field` lines are checked against.
struct Context<'a> {
    item: &'a Item,
    doc: &'a DocSource,
    /// The code's fields, by name and type, when the code's type is a table literal.
    fields: Option<&'a [(String, &'a str)]>,
    /// The table as written, when it could be read and agrees with `fields`.
    table: Option<&'a Table>,
    code_text: Option<&'a str>,
    doc_text: Option<&'a str>,
    /// The package's type aliases, for [`fills_in`].
    aliases: &'a BTreeMap<&'a str, &'a str>,
}

impl Context<'_> {
    fn plan(&self, field: &FieldLine) -> Plan {
        match self.try_plan(field) {
            Ok(plan) => plan,
            Err(reason) => Plan::Report(reason),
        }
    }

    fn try_plan(&self, field: &FieldLine) -> Result<Plan, Reason> {
        let fields = self.fields.ok_or(Reason::NotTable)?;
        let (_, code_ty) = fields
            .iter()
            .find(|(name, _)| name == field.name)
            .ok_or(Reason::NoField)?;
        let listed = self.doc.block.tags.iter().filter(
            |tag| matches!(&tag.kind, TagKind::Field { name, .. } if name == field.name),
        );
        if listed.count() > 1 {
            return Err(Reason::Twice);
        }
        let (Some(table), Some(code_text), Some(doc_text)) =
            (self.table, self.code_text, self.doc_text)
        else {
            return Err(Reason::Unreadable);
        };
        let entry = table
            .entries
            .iter()
            .position(|entry| entry.name.as_deref() == Some(field.name))
            .ok_or(Reason::Unreadable)?;
        let starts = line_starts(code_text);
        let start = table.entries[entry].bytes.start;
        let model_field = self.item.fields.iter().find(|f| f.name == field.name);
        if model_field.and_then(|f| f.line) != Some(line(line_of(&starts, start))) {
            return Err(Reason::Unreadable);
        }
        if table.entries[entry].has_doc_comment(code_text, &starts) {
            return Err(Reason::Documented);
        }
        if model_field.is_some_and(|f| f.note.is_some()) {
            return Err(Reason::Note);
        }
        // The model collects the links of a `.field` line's description at the line.
        let linked = self.item.links.iter().any(|link| {
            link.line == Some(field.at)
                && link.file.as_deref().is_none_or(|file| file == self.doc.file)
        });
        if linked {
            return Err(Reason::Linked);
        }
        if table.is_one_line() {
            if table.commented {
                return Err(Reason::Packed);
            }
        } else if !begins_line(code_text, &starts, start) {
            return Err(Reason::Packed);
        }
        if !reads_the_same(field.desc) {
            return Err(Reason::Unrepresentable);
        }
        let content = line_content(doc_text, &line_starts(doc_text), field.at as usize)
            .ok_or(Reason::Unreadable)?;
        let head = without_desc(content, field.desc).ok_or(Reason::Unreadable)?;
        let deletable =
            line_is_deletable(self.doc, field.at) && !self.doc.block.description_indented;
        let typed = field.ty.and_then(|ty| filled(ty, code_ty, self.aliases));
        let keep = (typed.is_some() || !deletable).then(|| (content.to_owned(), head.to_owned()));
        Ok(Plan::Move { entry, keep, typed })
    }
}

/// Which of `any` or `string` in the code's type `code` the line's type `ty` fills in.
fn filled(ty: &str, code: &str, aliases: &BTreeMap<&str, &str>) -> Option<&'static str> {
    if fills_any(ty, code) {
        Some("any")
    } else if fills_in(ty, code, aliases) {
        Some("string")
    } else {
        None
    }
}

/// The edit to the `.field` line: delete it, or keep it without its description.
fn doc_edit(field: &FieldLine, keep: Option<&(String, String)>) -> FixEdit {
    match keep {
        Some((content, head)) => FixEdit::replace_text(field.at, content.as_str(), head.as_str()),
        None => FixEdit::replace_lines(field.at..=field.at, ""),
    }
}

/// Makes the fix suggested for a `read` or `write` field, on which luau-lsp shows no docs.
fn suggested_if(fix: Fix, access: bool) -> Fix {
    if access { fix.suggested() } else { fix }
}

/// Moves a description into a `---` line above `entry`, a field that begins its line.
fn field_fix(
    code: &CodeSource,
    doc: &DocSource,
    text: &str,
    entry: &Entry,
    field: &FieldLine,
    keep: Option<&(String, String)>,
) -> Fix {
    let starts = line_starts(text);
    let at = line_of(&starts, entry.bytes.start);
    let content = line_content(text, &starts, at).unwrap_or_default();
    let indent = &content[..content.len() - content.trim_start().len()];
    let eol = line_break(text, &starts, at);
    let fix = Fix::replace_text(
        &code.file,
        line(at),
        content,
        format!("{indent}--- {}{eol}{content}", field.desc),
    )
    .and(doc_edit(field, keep).in_file(&doc.file));
    suggested_if(fix, entry.access)
}

/// Splits a type written on one line into one field per line, with each moved description
/// as a `---` comment above its field; `None` when no description moves.
fn split_fix(
    code: &CodeSource,
    doc: &DocSource,
    text: &str,
    table: &Table,
    lines: &[FieldLine],
    plans: &[Plan],
) -> Option<Fix> {
    let moved: Vec<_> = lines
        .iter()
        .zip(plans)
        .filter_map(|(field, plan)| match plan {
            Plan::Move { entry, keep, .. } => Some((*entry, field, keep.as_ref())),
            Plan::Report(_) => None,
        })
        .collect();
    if moved.is_empty() {
        return None;
    }
    let starts = line_starts(text);
    let at = line_of(&starts, table.open);
    // A byte-order mark is not part of the first line: the split must not write it again.
    let bom = if at == 1 && text.starts_with('\u{feff}') { '\u{feff}'.len_utf8() } else { 0 };
    let content = &line_content(text, &starts, at)?[bom..];
    let line_start = starts[at - 1] + bom;
    let base = &content[..content.len() - content.trim_start().len()];
    let inner = format!("{base}{}", indent_unit(text));
    let eol = line_break(text, &starts, at);
    let mut split = String::from(&text[line_start..table.open]);
    split.push('{');
    split.push_str(eol);
    for (index, entry) in table.entries.iter().enumerate() {
        if let Some((_, field, _)) = moved.iter().find(|(entry, ..)| *entry == index) {
            split.push_str(&format!("{inner}--- {}{eol}", field.desc));
        }
        split.push_str(&format!(
            "{inner}{}{}{eol}",
            &text[entry.bytes.clone()],
            table.separator
        ));
    }
    split.push_str(base);
    split.push('}');
    split.push_str(&text[table.close + 1..line_start + content.len()]);
    let access = moved.iter().any(|(entry, ..)| table.entries[*entry].access);
    let fix = Fix::replace_text(&code.file, line(at), content, split);
    let fix = moved.into_iter().fold(fix, |fix, (_, field, keep)| {
        fix.and(doc_edit(field, keep).in_file(&doc.file))
    });
    Some(suggested_if(fix, access))
}

/// Whether `--- desc` gives the field the same description as the `.field` line.
fn reads_the_same(desc: &str) -> bool {
    let text = format!(" {desc}");
    let block = gloss_doc::parse(&RawComment {
        kind: CommentKind::TripleDash,
        text: &text,
        first_line: 1,
    });
    block.tags.is_empty() && block.summary() == desc
}

/// `content`, a `.field` line, without its ` -- desc`, or `None` if it does not end with it.
fn without_desc<'c>(content: &'c str, desc: &str) -> Option<&'c str> {
    let before = content.trim_end().strip_suffix(desc)?;
    Some(before.trim_end().strip_suffix("--")?.trim_end())
}

/// The table literal a type declares, as written.
#[derive(Debug)]
struct Table {
    /// The byte of `{`.
    open: usize,
    /// The byte of the matching `}`.
    close: usize,
    entries: Vec<Entry>,
    /// The separator written after entries: `,`, or `;` when the table uses that.
    separator: char,
    /// A comment sits between the braces.
    commented: bool,
    /// The braces are on one line.
    one_line: bool,
}

/// One entry of a table type: a field (`read Name: T` too), an indexer or an array part.
#[derive(Debug)]
struct Entry {
    /// The field's name; `None` for an indexer or array part.
    name: Option<String>,
    /// The field is declared `read` or `write`.
    access: bool,
    /// From the entry's first byte to its last, `read` or `write` included.
    bytes: Range<usize>,
    /// The comments between the separator or `{` before the entry and the entry.
    comments: Vec<Token>,
}

impl Table {
    /// The table literal declared by the type on line `at` (1-based), if it can be read.
    fn read(text: &str, at: u32) -> Option<Table> {
        let starts = line_starts(text);
        let mut lexer = Lexer {
            bytes: text.as_bytes(),
            at: *starts.get((at as usize).checked_sub(1)?)?,
        };
        // `type Name<...> =`, then `{`.
        let mut code = std::iter::from_fn(|| lexer.next()).filter(|t| !t.is_comment());
        let mut previous: Option<Token> = None;
        loop {
            let token = code.next()?;
            if previous.is_some_and(|p| p.text(text) == "type") && token.kind == TokenKind::Word {
                break;
            }
            previous = Some(token);
        }
        let mut token = code.next()?;
        if token.is(b'<') {
            let mut depth = 1usize;
            while depth > 0 {
                let next = code.next()?;
                depth = (depth + usize::from(next.opens())).checked_sub(usize::from(next.closes()))?;
            }
            token = code.next()?;
        }
        if !token.is(b'=') || !code.next()?.is(b'{') {
            return None;
        }
        drop(code);
        let open = lexer.at - 1;

        let mut table = Table {
            open,
            close: open,
            entries: Vec::new(),
            separator: ',',
            commented: false,
            one_line: false,
        };
        let mut depth = 0usize;
        let mut part: Vec<Token> = Vec::new();
        let mut comments: Vec<Token> = Vec::new();
        let mut separators = Vec::new();
        loop {
            let token = lexer.next()?;
            if token.is_comment() {
                table.commented = true;
                if part.is_empty() {
                    comments.push(token);
                }
                continue;
            }
            if depth == 0 && (token.is(b',') || token.is(b';') || token.is(b'}')) {
                if !part.is_empty() {
                    table.entries.push(Entry::new(text, &part, std::mem::take(&mut comments)));
                    part.clear();
                } else if !token.is(b'}') {
                    return None;
                }
                if token.is(b'}') {
                    table.close = token.start;
                    break;
                }
                separators.push(token.start);
                comments.clear();
                continue;
            }
            depth = (depth + usize::from(token.opens())).checked_sub(usize::from(token.closes()))?;
            part.push(token);
        }
        if separators.first().is_some_and(|&at| text.as_bytes()[at] == b';') {
            table.separator = ';';
        }
        table.one_line = line_of(&starts, table.open) == line_of(&starts, table.close);
        Some(table)
    }

    fn is_one_line(&self) -> bool {
        self.one_line
    }
}

impl Entry {
    fn new(text: &str, tokens: &[Token], comments: Vec<Token>) -> Entry {
        let words: Vec<&str> = tokens.iter().take(3).map(|t| t.text(text)).collect();
        let is_name = |at: usize| tokens.get(at).is_some_and(|t| t.kind == TokenKind::Word);
        let (name, access) = match words.as_slice() {
            ["read" | "write", name, ":"] if is_name(1) => (Some(*name), true),
            [name, ":", ..] if is_name(0) => (Some(*name), false),
            _ => (None, false),
        };
        Entry {
            name: name.map(str::to_owned),
            access,
            bytes: tokens[0].start..tokens[tokens.len() - 1].end,
            comments,
        }
    }

    /// Whether a `---` or `--[=[` comment sits right above the entry, past any directives.
    fn has_doc_comment(&self, text: &str, starts: &[usize]) -> bool {
        let mut below = line_of(starts, self.bytes.start);
        for comment in self.comments.iter().rev() {
            if !begins_line(text, starts, comment.start) {
                return false;
            }
            let last = line_of(starts, comment.end.max(comment.start + 1) - 1);
            if last + 1 < below {
                return false;
            }
            match comment.kind {
                TokenKind::Comment { doc: true } => return true,
                _ if is_directive(comment.text(text)) => below = line_of(starts, comment.start),
                _ => return false,
            }
        }
        false
    }
}

/// A `--!` directive or a tool's control comment, which the model builder skips.
fn is_directive(comment: &str) -> bool {
    const TOOLS: [&str; 9] = [
        "selene:",
        "stylua:",
        "luacheck:",
        "luau-lsp",
        "@diagnostic",
        "#region",
        "#endregion",
        "eslint",
        "prettier",
    ];
    let Some(text) = comment.strip_prefix("--") else {
        return false;
    };
    if long_bracket(text.as_bytes(), 0).is_some() {
        return false;
    }
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    text.starts_with('!') || TOOLS.iter().any(|tool| lower.starts_with(tool))
}

/// A token of Luau source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Token {
    kind: TokenKind,
    start: usize,
    end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenKind {
    /// A name, keyword or number.
    Word,
    /// A string literal.
    Str,
    /// `->`, so that its `>` closes nothing.
    Arrow,
    /// Any other symbol, one byte.
    Symbol(u8),
    /// A comment: `doc` for `---` and `--[=[`.
    Comment { doc: bool },
}

impl Token {
    fn text<'t>(&self, text: &'t str) -> &'t str {
        &text[self.start..self.end]
    }

    fn is(&self, symbol: u8) -> bool {
        self.kind == TokenKind::Symbol(symbol)
    }

    fn is_comment(&self) -> bool {
        matches!(self.kind, TokenKind::Comment { .. })
    }

    /// `{`, `(`, `[` or a generic's `<`.
    fn opens(&self) -> bool {
        matches!(self.kind, TokenKind::Symbol(b'{' | b'(' | b'[' | b'<'))
    }

    fn closes(&self) -> bool {
        matches!(self.kind, TokenKind::Symbol(b'}' | b')' | b']' | b'>'))
    }
}

/// Reads Luau source one token at a time, from byte `at`.
struct Lexer<'t> {
    bytes: &'t [u8],
    at: usize,
}

impl Lexer<'_> {
    /// The next token; `None` at the end of the text or in an unclosed string or comment.
    fn next(&mut self) -> Option<Token> {
        let bytes = self.bytes;
        while bytes.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
        let start = self.at;
        let first = *bytes.get(start)?;
        let next = bytes.get(start + 1).copied();
        let kind = match first {
            b'-' if next == Some(b'-') => {
                if let Some(level) = long_bracket(bytes, start + 2) {
                    self.at = long_bracket_end(bytes, start + 2, level)?;
                    TokenKind::Comment { doc: level > 0 }
                } else {
                    let rest = &bytes[start + 2..];
                    let doc = rest.first() == Some(&b'-') && rest.get(1) != Some(&b'-');
                    let length = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
                    self.at = start + 2 + length;
                    TokenKind::Comment { doc }
                }
            }
            b'-' if next == Some(b'>') => {
                self.at += 2;
                TokenKind::Arrow
            }
            b'"' | b'\'' | b'`' => {
                let mut at = start + 1;
                loop {
                    match *bytes.get(at)? {
                        b'\\' => at += 2,
                        b'\n' => return None,
                        byte if byte == first => break,
                        _ => at += 1,
                    }
                }
                self.at = at + 1;
                TokenKind::Str
            }
            b'[' if long_bracket(bytes, start).is_some() => {
                let level = long_bracket(bytes, start)?;
                self.at = long_bracket_end(bytes, start, level)?;
                TokenKind::Str
            }
            byte if is_word_byte(byte) => {
                self.at = start
                    + bytes[start..]
                        .iter()
                        .position(|&b| !is_word_byte(b))
                        .unwrap_or(bytes.len() - start);
                TokenKind::Word
            }
            byte => {
                self.at += 1;
                TokenKind::Symbol(byte)
            }
        };
        Some(Token {
            kind,
            start,
            end: self.at,
        })
    }
}

/// Part of a name, keyword or number; non-ASCII bytes count, so no character is split.
fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

/// The level of the long bracket `[==[` opening at `at`: the number of `=`.
fn long_bracket(bytes: &[u8], at: usize) -> Option<usize> {
    if bytes.get(at) != Some(&b'[') {
        return None;
    }
    let level = bytes[at + 1..].iter().take_while(|&&b| b == b'=').count();
    (bytes.get(at + 1 + level) == Some(&b'[')).then_some(level)
}

/// The byte just past the `]==]` that closes the long bracket of `level` opening at `at`.
fn long_bracket_end(bytes: &[u8], at: usize, level: usize) -> Option<usize> {
    let mut close = vec![b']'];
    close.extend(std::iter::repeat_n(b'=', level));
    close.push(b']');
    let body = at + level + 2;
    let found = bytes.get(body..)?.windows(close.len()).position(|w| w == close)?;
    Some(body + found + close.len())
}

/// The byte each line starts at, line 1 first.
fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(text.match_indices('\n').map(|(at, _)| at + 1))
        .collect()
}

/// The 1-based line holding byte `byte`.
fn line_of(starts: &[usize], byte: usize) -> usize {
    starts.partition_point(|&start| start <= byte)
}

/// Line `at` (1-based) without its line break.
fn line_content<'t>(text: &'t str, starts: &[usize], at: usize) -> Option<&'t str> {
    let start = *starts.get(at.checked_sub(1)?)?;
    let end = starts.get(at).map_or(text.len(), |next| next - 1);
    let content = text.get(start..end)?;
    Some(content.strip_suffix('\r').unwrap_or(content))
}

/// Only spaces and tabs come before byte `byte` on its line.
fn begins_line(text: &str, starts: &[usize], byte: usize) -> bool {
    let start = starts[line_of(starts, byte) - 1];
    text[start..byte].bytes().all(|b| b == b' ' || b == b'\t')
}

/// The line break that ends line `at`, or, for a last line without one, the file's first.
fn line_break(text: &str, starts: &[usize], at: usize) -> &'static str {
    let crlf = match starts.get(at) {
        Some(&next) => text[..next - 1].ends_with('\r'),
        None => text
            .find('\n')
            .is_some_and(|at| text[..at].ends_with('\r')),
    };
    if crlf { "\r\n" } else { "\n" }
}

/// One indentation level in the file: a tab, or the fewest spaces if most lines use spaces.
fn indent_unit(text: &str) -> String {
    let (mut tabs, mut spaced, mut fewest) = (0, 0, usize::MAX);
    for line in text.lines() {
        let rest = line.trim_start_matches([' ', '\t']);
        if rest.is_empty() || rest.len() == line.len() {
            continue;
        }
        if line.starts_with('\t') {
            tabs += 1;
        } else {
            spaced += 1;
            fewest = fewest.min(line.len() - line.trim_start_matches(' ').len());
        }
    }
    if spaced > tabs && fewest > 0 {
        " ".repeat(fewest.min(8))
    } else {
        "\t".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use gloss_model::{Kind, PackageModel};

    use super::super::fixture::*;
    use super::super::run_with_sources;
    use super::{Table, indent_unit};
    use crate::{Applicability, Diagnostic, Fix, Rule};

    const TYPES: &str = "src/Types.luau";

    /// The `field-line` findings for `model`, whose files hold `files`.
    fn check(model: &PackageModel, files: &[(&str, &str)]) -> Vec<Diagnostic> {
        let read = |file: &str| {
            files
                .iter()
                .find(|(name, _)| *name == file)
                .map(|(_, text)| (*text).to_owned())
        };
        only(run_with_sources(model, &read), Rule::FieldLine)
    }

    /// Each file `fix` edits, with its text after the fix.
    fn fixed(fix: &Fix, files: &[(&str, &str)]) -> Vec<(String, String)> {
        fix.apply_all(|file| {
            files
                .iter()
                .find(|(name, _)| *name == file)
                .map(|(_, text)| (*text).to_owned())
        })
        .expect("the fix fits")
    }

    /// The type `Stats`, declared on line `code` as `ty`, with a `--[=[` doc on line `doc`.
    fn stats(code: u32, ty: &str, doc: u32, body: &[&str]) -> ItemBuilder {
        item("type Net.Stats", Kind::Type).code(code).ty(ty).doc(doc, body)
    }

    /// Moves the code of `id` to `file`, ending on line `end`.
    fn place(model: &mut PackageModel, id: &str, file: &str, end: u32) {
        let code = model.items.get_mut(id).and_then(|item| item.code.as_mut()).unwrap();
        code.file = file.into();
        code.end_line = end;
    }

    #[test]
    fn a_described_field_moves_onto_the_field() {
        let source = concat!(
            "--[=[\n",
            "\t@interface Stats\n",
            "\t.BytesIn number -- Bytes received.\n",
            "\t.BytesOut number\n",
            "]=]\n",
            "export type Stats = {\n",
            "\tBytesIn: number,\n",
            "\tBytesOut: number,\n",
            "}\n",
        );
        let model = package([stats(
            6,
            "{ BytesIn: number, BytesOut: number }",
            1,
            &["@interface Stats", ".BytesIn number -- Bytes received.", ".BytesOut number"],
        )
        .field("BytesIn", 7, Some("Bytes received."))
        .field("BytesOut", 8, None)]);
        let files = [(FILE, source)];
        let found = check(&model, &files);
        assert_eq!(
            lines_of(&found, Rule::FieldLine),
            ["src/init.luau:3 the description of `.BytesIn` is not on field `BytesIn` of `Stats` in the code [Stats.BytesIn]"]
        );
        let fix = found[0].fix.as_ref().expect("a fix");
        assert_eq!(fix.applicability, Applicability::Safe);
        assert_eq!(
            fixed(fix, &files),
            [(
                FILE.to_owned(),
                concat!(
                    "--[=[\n",
                    "\t@interface Stats\n",
                    "\t.BytesOut number\n",
                    "]=]\n",
                    "export type Stats = {\n",
                    "\t--- Bytes received.\n",
                    "\tBytesIn: number,\n",
                    "\tBytesOut: number,\n",
                    "}\n",
                )
                .to_owned()
            )]
        );
    }

    #[test]
    fn a_description_moves_to_another_file_keeping_its_line_breaks() {
        let init = "--[=[\n\t@interface Stats\n\t.Limit number? -- At most.\n]=]\n";
        let types = "export type Stats = {\r\n    Name: string,\r\n    Limit: number?,\r\n}\r\n";
        let mut model = package([stats(
            1,
            "{ Name: string, Limit: number? }",
            1,
            &["@interface Stats", ".Limit number? -- At most."],
        )
        .field("Name", 2, None)
        .field("Limit", 3, Some("At most."))]);
        place(&mut model, "type Net.Stats", TYPES, 4);
        let files = [(FILE, init), (TYPES, types)];
        let found = check(&model, &files);
        let fix = found[0].fix.as_ref().expect("a fix");
        assert_eq!(fix.files(), [TYPES, FILE]);
        assert_eq!(
            fixed(fix, &files),
            [
                (
                    TYPES.to_owned(),
                    "export type Stats = {\r\n    Name: string,\r\n    --- At most.\r\n    Limit: number?,\r\n}\r\n"
                        .to_owned()
                ),
                (FILE.to_owned(), "--[=[\n\t@interface Stats\n]=]\n".to_owned()),
            ]
        );
    }

    #[test]
    fn a_type_on_one_line_is_split_one_field_per_line() {
        let source = concat!(
            "--[=[\n",
            "\t@interface Lanes\n",
            "\t.H number -- Heartbeats.\n",
            "\t.R number -- Resends.\n",
            "]=]\n",
            "export type Lanes = { read H: number, read R: number, [string]: number } -- kept\n",
            "local x = 1\n",
        );
        let model = package([item("type Net.Lanes", Kind::Type)
            .code(6)
            .ty("{ read H: number, read R: number, [string]: number }")
            .doc(1, &["@interface Lanes", ".H number -- Heartbeats.", ".R number -- Resends."])
            .field("H", 6, Some("Heartbeats."))
            .field("R", 6, Some("Resends."))]);
        let files = [(FILE, source)];
        let found = check(&model, &files);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].fix, found[1].fix, "one fix splits the type");
        // luau-lsp shows no docs on `read` fields.
        assert_eq!(found[0].fix.as_ref().unwrap().applicability, Applicability::Suggested);
        assert_eq!(
            fixed(found[0].fix.as_ref().unwrap(), &files),
            [(
                FILE.to_owned(),
                concat!(
                    "--[=[\n",
                    "\t@interface Lanes\n",
                    "]=]\n",
                    "export type Lanes = {\n",
                    "\t--- Heartbeats.\n",
                    "\tread H: number,\n",
                    "\t--- Resends.\n",
                    "\tread R: number,\n",
                    "\t[string]: number,\n",
                    "} -- kept\n",
                    "local x = 1\n",
                )
                .to_owned()
            )]
        );
    }

    #[test]
    fn a_line_whose_type_fills_in_any_keeps_its_type() {
        let source = concat!(
            "--- @interface Stats\n",
            "--- .Conn Connection -- The connection.\n",
            "export type Stats = {\n",
            "\tConn: any,\n",
            "}\n",
        );
        let model = package([item("type Net.Stats", Kind::Type)
            .code(3)
            .ty("{ Conn: any }")
            .triple_dash(1, &["@interface Stats", ".Conn Connection -- The connection."])
            .field("Conn", 4, Some("The connection."))]);
        let files = [(FILE, source)];
        let found = check(&model, &files);
        assert_eq!(
            found[0].help.as_deref(),
            Some(
                "move it onto the field as a `---` comment; keep the line for its type, which \
                 fills in the code's `any`"
            )
        );
        assert_eq!(
            fixed(found[0].fix.as_ref().unwrap(), &files),
            [(
                FILE.to_owned(),
                concat!(
                    "--- @interface Stats\n",
                    "--- .Conn Connection\n",
                    "export type Stats = {\n",
                    "\t--- The connection.\n",
                    "\tConn: any,\n",
                    "}\n",
                )
                .to_owned()
            )]
        );
    }

    #[test]
    fn a_line_whose_literals_fill_in_string_keeps_its_type() {
        let line = ".Kind \"Gift\" | \"Trade\" -- What kind of offer.";
        let source = concat!(
            "--- @interface Offer\n",
            "--- .Kind \"Gift\" | \"Trade\" -- What kind of offer.\n",
            "export type Offer = {\n",
            "\tKind: string,\n",
            "}\n",
        );
        let model = package([item("type Net.Offer", Kind::Type)
            .code(3)
            .ty("{ Kind: string }")
            .triple_dash(1, &["@interface Offer", line])
            .field("Kind", 4, Some("What kind of offer."))]);
        let files = [(FILE, source)];
        let found = check(&model, &files);
        assert_eq!(
            found[0].help.as_deref(),
            Some(
                "move it onto the field as a `---` comment; keep the line for its type, which \
                 fills in the code's `string`"
            )
        );
        assert_eq!(
            fixed(found[0].fix.as_ref().unwrap(), &files),
            [(
                FILE.to_owned(),
                concat!(
                    "--- @interface Offer\n",
                    "--- .Kind \"Gift\" | \"Trade\"\n",
                    "export type Offer = {\n",
                    "\t--- What kind of offer.\n",
                    "\tKind: string,\n",
                    "}\n",
                )
                .to_owned()
            )]
        );
    }

    #[test]
    fn lines_the_fix_cannot_move_are_reported_without_one() {
        let source = concat!(
            "--[=[\n",                                    // 1
            "\t@interface Stats\n",                       // 2
            "\t.Missing number -- Not a field.\n",        // 3
            "\t.Twice number -- Once.\n",                 // 4
            "\t.Twice number -- Twice.\n",                // 5
            "\t.Documented number -- Also here.\n",       // 6
            "\t.Noted number -- Noted.\n",                // 7
            "\t.Packed number -- Shares a line.\n",       // 8
            "\t.Spaced number -- Two  spaces.\n",         // 9
            "]=]\n",                                      // 10
            "export type Stats = {\n",                    // 11
            "\tTwice: number,\n",                         // 12
            "\t--- Already documented.\n",                // 13
            "\tDocumented: number,\n",                    // 14
            "\t-- A note for readers of the code.\n",     // 15
            "\tNoted: number,\n",                         // 16
            "\tFirst: number, Packed: number,\n",         // 17
            "\tSpaced: number,\n",                        // 18
            "}\n",                                        // 19
        );
        let model = package([stats(
            11,
            "{ Twice: number, Documented: number, Noted: number, First: number, Packed: number, Spaced: number }",
            1,
            &[
                "@interface Stats",
                ".Missing number -- Not a field.",
                ".Twice number -- Once.",
                ".Twice number -- Twice.",
                ".Documented number -- Also here.",
                ".Noted number -- Noted.",
                ".Packed number -- Shares a line.",
                ".Spaced number -- Two  spaces.",
            ],
        )
        .field("Twice", 12, Some("Once."))
        .field("Documented", 14, Some("Also here."))
        .field("Noted", 16, Some("Noted."))
        .field_note("A note for readers of the code.")
        .field("First", 17, None)
        .field("Packed", 17, Some("Shares a line."))
        .field("Spaced", 18, Some("Two  spaces."))]);
        let found = check(&model, &[(FILE, source)]);
        assert!(found.iter().all(|d| d.fix.is_none()), "{found:#?}");
        assert_eq!(
            lines_of(&found, Rule::FieldLine),
            [
                "src/init.luau:3 `.Missing` names no field of `Stats` [Stats.Missing]",
                "src/init.luau:4 `.Twice` is listed more than once in the docs of `Stats` [Stats.Twice]",
                "src/init.luau:5 `.Twice` is listed more than once in the docs of `Stats` [Stats.Twice]",
                "src/init.luau:6 field `Documented` of `Stats` already has a doc comment in the code [Stats.Documented]",
                "src/init.luau:7 field `Noted` of `Stats` has a `--` note in the code [Stats.Noted]",
                "src/init.luau:8 field `Packed` of `Stats` shares its line with other code [Stats.Packed]",
                "src/init.luau:9 the description of `.Spaced` would read differently as a `---` comment [Stats.Spaced]",
            ]
        );
    }

    #[test]
    fn a_description_with_a_link_stays() {
        let source = concat!(
            "--[=[\n",
            "\t@interface Stats\n",
            "\t.X number -- As [Net.Get] counts it.\n",
            "]=]\n",
            "export type Stats = {\n",
            "\tX: number,\n",
            "}\n",
        );
        let model = package([stats(
            5,
            "{ X: number }",
            1,
            &["@interface Stats", ".X number -- As [Net.Get] counts it."],
        )
        .field("X", 6, Some("As [Net.Get] counts it."))
        .link("Net.Get", Some("Net.Get"), Some(3))]);
        let found = check(&model, &[(FILE, source)]);
        assert_eq!(
            lines_of(&found, Rule::FieldLine),
            ["src/init.luau:3 the description of `.X` has a link, which gloss reads only from doc blocks [Stats.X]"]
        );
        assert_eq!(found[0].fix, None);
    }

    #[test]
    fn a_type_that_is_not_a_table_is_reported() {
        let source = "--[=[\n\t@interface Stats\n\t.X number -- An x.\n]=]\nexport type Stats = A & { X: number }\n";
        let model = package([stats(5, "A & { X: number }", 1, &["@interface Stats", ".X number -- An x."])]);
        let found = check(&model, &[(FILE, source)]);
        assert_eq!(
            lines_of(&found, Rule::FieldLine),
            ["src/init.luau:3 `Stats` is not a table type, so the description of `.X` cannot move onto its field [Stats.X]"]
        );
        assert_eq!(found[0].fix, None);
    }

    #[test]
    fn a_field_line_that_cannot_be_deleted_keeps_its_type() {
        // The description is indented deeper than the tags, so the tag line must stay.
        let source = concat!(
            "--[=[\n",
            "\t\tSome stats.\n",
            "\t@interface Stats\n",
            "\t.X number -- An x.\n",
            "]=]\n",
            "export type Stats = {\n",
            "\tX: number,\n",
            "}\n",
        );
        let model = package([stats(
            6,
            "{ X: number }",
            1,
            &["\tSome stats.", "@interface Stats", ".X number -- An x."],
        )
        .field("X", 7, Some("An x."))]);
        assert!(model.items["type Net.Stats"].doc.as_ref().unwrap().block.description_indented);
        let found = check(&model, &[(FILE, source)]);
        let fixed = fixed(found[0].fix.as_ref().unwrap(), &[(FILE, source)]);
        assert!(fixed[0].1.contains("\t.X number\n]=]"), "{}", fixed[0].1);
        assert!(fixed[0].1.contains("\t--- An x.\n\tX: number,"), "{}", fixed[0].1);
    }

    #[test]
    fn tables_are_read_as_written() {
        let text = concat!(
            "local x = 1\n",
            "export type Map<K = { any }, V = string> = { -- head\n",
            "\tread Get: (self: any, key: K) -> V?,\n",
            "\t[\"weird, key\"]: Map<K, V>;\n",
            "\tName: \"a, b\" | 'c }',\n",
            "\t--[=[ Doc ]=] Long: { x: number, y: { number } },\n",
            "}\n",
        );
        let table = Table::read(text, 2).expect("a table");
        let names: Vec<Option<&str>> = table.entries.iter().map(|e| e.name.as_deref()).collect();
        assert_eq!(names, [Some("Get"), None, Some("Name"), Some("Long")]);
        assert_eq!(&text[table.entries[0].bytes.clone()], "read Get: (self: any, key: K) -> V?");
        assert_eq!(&text[table.entries[3].bytes.clone()], "Long: { x: number, y: { number } }");
        assert_eq!(table.separator, ',');
        assert!(table.commented && !table.one_line);
        assert_eq!(&text[table.close..table.close + 1], "}");
        assert!(Table::read("export type A = B & { x: number }\n", 1).is_none());
        assert!(Table::read("export type A = { x: number\n", 1).is_none(), "never closed");
        let semi = Table::read("type T = { a: number; b: string }", 1).expect("a table");
        assert_eq!((semi.separator, semi.one_line, semi.entries.len()), (';', true, 2));
    }

    #[test]
    fn indentation_follows_the_file() {
        assert_eq!(indent_unit("a\n\tb\n"), "\t");
        assert_eq!(indent_unit("a\n    b\n        c\n"), "    ");
        assert_eq!(indent_unit("a\n"), "\t");
    }
}
