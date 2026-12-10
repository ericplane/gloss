//! Rewrites a Luau file's doc comments for publishing: summary lines, none, or all of them.
//!
//! Doc comments are `--[=[ ]=]` blocks and `---` lines; plain `--` comments and directives stay.

use std::collections::BTreeMap;
use std::ops::Range;

use gloss_doc::{CommentKind as DocKind, DocBlock, RawComment};
use gloss_syntax::full_moon::ast::Ast;
use gloss_syntax::full_moon::node::Node;
use gloss_syntax::full_moon::tokenizer::{Token, TokenType};
use gloss_syntax::full_moon::visitors::Visitor;
use gloss_syntax::{CommentKind, DeclKind, ParsedFile};

#[cfg(test)]
mod tests;

/// What [`pack`] does with doc comments.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Docs {
    /// One `---` summary line above each documented declaration, and no other doc comment.
    #[default]
    Summary,
    /// No doc comments.
    Strip,
    /// Every doc comment, as written.
    Full,
}

impl Docs {
    /// The name `--docs` and `gloss.toml` use.
    pub fn name(self) -> &'static str {
        match self {
            Docs::Summary => "summary",
            Docs::Strip => "strip",
            Docs::Full => "full",
        }
    }

    /// The value of a name from [`Docs::name`].
    pub fn from_name(name: &str) -> Option<Docs> {
        [Docs::Summary, Docs::Strip, Docs::Full].into_iter().find(|docs| docs.name() == name)
    }
}

/// How [`pack`] rewrites a file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    pub docs: Docs,
    /// Removed lines become blank lines, so every line keeps its number.
    pub keep_lines: bool,
    /// A `--` hover line between a doc block and its declaration becomes the summary line.
    pub hover_lines: bool,
}

/// A summary line to write above a declaration ([`Docs::Summary`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    /// The declaration's first line, or a line of the comments right above it.
    pub line: u32,
    /// The summary. Line breaks become spaces.
    pub text: String,
}

/// A rewritten file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packed {
    pub text: String,
    pub stats: Stats,
}

/// What [`pack`] did to a file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    /// Doc comments in the source: `--[=[ ]=]` blocks, and runs of `---` lines.
    pub doc_comments: usize,
    /// Doc comments not kept as they were written: gone, or cut down to their summary line.
    pub removed: usize,
    /// `---` summary lines in the result.
    pub summaries: usize,
    /// Of [`summaries`](Self::summaries), the ones on fields of table types.
    pub fields: usize,
    /// `--` notes that became their declaration's `---` line.
    pub hover_lines: usize,
    /// Lines of declarations whose summary was left out, for want of a line to take.
    pub no_room: Vec<u32>,
}

/// Why a file could not be packed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The source does not parse.
    Parse { line: usize, column: usize, message: String },
    /// The result would differ from the source in more than its doc comments. A bug.
    Changed(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Parse { line, column, message } => write!(f, "does not parse ({line}:{column}: {message})"),
            Error::Changed(what) => write!(f, "{what}; this is a bug in `gloss pack`"),
        }
    }
}

impl std::error::Error for Error {}

/// Rewrites the doc comments of the Luau `source`; with [`Docs::Summary`], writes `summaries`.
pub fn pack(source: &str, summaries: &[Summary], options: &Options) -> Result<Packed, Error> {
    pack_with(source, summaries, options, &|_, summary| summary.to_owned())
}

/// As [`pack`], with `field(line, summary)` giving the text of each table field's summary line.
pub fn pack_with(
    source: &str,
    summaries: &[Summary],
    options: &Options,
    field: &dyn Fn(u32, &str) -> String,
) -> Result<Packed, Error> {
    // The parser takes no byte-order mark; the result keeps it.
    if let Some(rest) = source.strip_prefix('\u{feff}') {
        let mut packed = pack_with(rest, summaries, options, field)?;
        packed.text.insert(0, '\u{feff}');
        return Ok(packed);
    }
    let parsed = gloss_syntax::parse_source("", source.to_owned());
    if let Some(error) = parsed.errors.first() {
        return Err(Error::Parse { line: error.line, column: error.column, message: error.message.clone() });
    }
    let lines = Lines::new(source);
    let comments = comments(source, &parsed.ast, &lines);
    let units = doc_units(&comments);
    let mut stats = Stats { doc_comments: units.len(), ..Stats::default() };
    if options.docs == Docs::Full {
        return Ok(Packed { text: source.to_owned(), stats });
    }

    let mut plan = Plan::new(source, &lines, &comments, &parsed.ast, options.keep_lines);
    plan.hover_lines = options.hover_lines;
    plan.remove_docs();
    if options.docs == Docs::Summary {
        // Items first, so a field's own summary only goes where no item's does.
        let mut targets: BTreeMap<u32, (String, bool)> = BTreeMap::new();
        for summary in summaries {
            let text = one_line(&summary.text);
            if text.is_empty() || summary.line == 0 || summary.line > lines.count() {
                continue;
            }
            match plan.declaration_at(summary.line) {
                Some(line) => match targets.get(&line) {
                    None => {
                        targets.insert(line, (text, false));
                    }
                    Some((taken, _)) if *taken != text => stats.no_room.push(line),
                    Some(_) => {}
                },
                None => stats.no_room.push(summary.line),
            }
        }
        for (line, text) in field_summaries(&parsed) {
            let text = one_line(&field(line, &text));
            if let Some(declaration) = plan.declaration_at(line)
                && !text.is_empty()
            {
                targets.entry(declaration).or_insert((text, true));
            }
        }
        for (&line, (text, field)) in &targets {
            if plan.place(line, text) {
                stats.summaries += 1;
                stats.fields += usize::from(*field);
            } else if line >= 1 && line <= lines.count() {
                stats.no_room.push(line);
            }
        }
        stats.hover_lines = plan.replaced_notes.len();
    }
    if !options.keep_lines {
        plan.tidy();
    }
    let text = plan.render();
    stats.removed = units.iter().filter(|unit| unit.iter().any(|&index| !plan.kept(&comments[index]))).count();
    check(&parsed.ast, &comments, &text, &plan)?;
    Ok(Packed { text, stats })
}

/// Whether a `--` note says what a summary or its first sentence says, ignoring case and marks.
pub fn says_same(note: &str, summary: &str) -> bool {
    let words = |text: &str| {
        let text = one_line(&text.replace('`', "")).to_lowercase();
        text.trim_end_matches(['.', '!', '?', ':', ';', ',']).trim_end().to_owned()
    };
    let note = words(note);
    if note.is_empty() {
        return false;
    }
    let first = DocBlock { description: summary.to_owned(), ..DocBlock::default() }.first_sentence();
    note == words(summary) || note == words(&first)
}

/// Whether a `--[=[ ]=]` block, as written, has a line that is neither blank nor a tag.
fn has_prose(written: &str) -> bool {
    let start = written.find('[').and_then(|at| written[at + 1..].find('[').map(|next| at + next + 2));
    let Some(start) = start else { return false };
    let end = written.rfind(']').and_then(|at| written[..at].rfind(']')).filter(|&end| end >= start);
    let inner = &written[start..end.unwrap_or(written.len())];
    inner.lines().map(str::trim).any(|line| !line.is_empty() && !line.starts_with(['@', '.']))
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where each line of a text starts and ends.
struct Lines {
    starts: Vec<usize>,
    /// Byte where each line's text ends, before `\r\n` or `\n`.
    ends: Vec<usize>,
    /// Byte where each line's line break ends: the next line's start.
    nexts: Vec<usize>,
    /// The text's first line break, for lines added at the end.
    newline: &'static str,
}

impl Lines {
    fn new(text: &str) -> Lines {
        let (mut starts, mut ends, mut nexts) = (Vec::new(), Vec::new(), Vec::new());
        let mut at = 0;
        while at < text.len() {
            starts.push(at);
            match text[at..].find('\n') {
                Some(offset) => {
                    let newline = at + offset;
                    let end = if newline > at && text.as_bytes()[newline - 1] == b'\r' { newline - 1 } else { newline };
                    ends.push(end);
                    nexts.push(newline + 1);
                    at = newline + 1;
                }
                None => {
                    ends.push(text.len());
                    nexts.push(text.len());
                    at = text.len();
                }
            }
        }
        let crlf = text.find('\n').is_some_and(|at| text[..at].ends_with('\r'));
        Lines { starts, ends, nexts, newline: if crlf { "\r\n" } else { "\n" } }
    }

    fn count(&self) -> u32 {
        self.starts.len() as u32
    }

    /// The 1-based line holding byte `offset`.
    fn line_of(&self, offset: usize) -> u32 {
        (self.starts.partition_point(|&start| start <= offset) as u32).max(1)
    }

    fn start(&self, line: u32) -> usize {
        self.starts[line as usize - 1]
    }

    fn end(&self, line: u32) -> usize {
        self.ends[line as usize - 1]
    }

    fn text<'t>(&self, source: &'t str, line: u32) -> &'t str {
        &source[self.start(line)..self.end(line)]
    }

    fn ending<'t>(&self, source: &'t str, line: u32) -> &'t str {
        &source[self.end(line)..self.nexts[line as usize - 1]]
    }
}

/// One comment of the file.
#[derive(Debug)]
struct Comment {
    /// Its bytes; for a line comment, without a `\r` before the line break.
    range: Range<usize>,
    kind: Kind,
    first: u32,
    last: u32,
    /// Only whitespace before it on its first line and after it on its last.
    standalone: bool,
    /// The comment as written, for the check.
    written: String,
    /// The text after the dashes of a line comment.
    body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `--[=[ ]=]`, any level above 0.
    DocBlock,
    /// `---`: exactly three dashes.
    TripleDash,
    /// `--`, `----`, `--[[ ]]`, `--!strict`.
    Plain,
}

impl Comment {
    fn is_doc(&self) -> bool {
        self.kind != Kind::Plain
    }

    /// A one-line `--` note: not a directive, a separator or a block.
    fn is_note(&self) -> bool {
        self.kind == Kind::Plain
            && self.first == self.last
            && self.written.starts_with("--")
            && !self.written.starts_with("--[")
            && !self.body.starts_with('-')
            && !is_directive(&self.body)
    }
}

/// A `--!` directive or a tool's control comment, which must stay where it is.
fn is_directive(body: &str) -> bool {
    const TOOLS: [&str; 6] = ["selene:", "stylua:", "luacheck:", "luau-lsp", "@diagnostic", "#region"];
    let text = body.trim();
    let lower = text.to_ascii_lowercase();
    text.starts_with('!') || TOOLS.iter().any(|tool| lower.starts_with(tool))
}

#[derive(Default)]
struct Collector {
    tokens: Vec<(usize, usize, TokenType)>,
}

impl Visitor for Collector {
    fn visit_single_line_comment(&mut self, token: &Token) {
        self.push(token);
    }

    fn visit_multi_line_comment(&mut self, token: &Token) {
        self.push(token);
    }
}

impl Collector {
    fn push(&mut self, token: &Token) {
        let (start, end) = (token.start_position().bytes(), token.end_position().bytes());
        self.tokens.push((start, end, token.token_type().clone()));
    }
}

/// Every comment of the file, in order.
fn comments(source: &str, ast: &Ast, lines: &Lines) -> Vec<Comment> {
    let mut collector = Collector::default();
    collector.visit_ast(ast);
    collector.tokens.sort_by_key(|(start, ..)| *start);
    collector.tokens.dedup_by_key(|(start, ..)| *start);
    let mut out = Vec::new();
    for (start, mut end, token_type) in collector.tokens {
        let (kind, body) = match &token_type {
            TokenType::MultiLineComment { blocks, .. } => {
                (if *blocks > 0 { Kind::DocBlock } else { Kind::Plain }, String::new())
            }
            TokenType::SingleLineComment { comment } => {
                let text = comment.as_str();
                let text = text.strip_suffix('\r').unwrap_or(text);
                match text.strip_prefix('-') {
                    Some(rest) if !rest.starts_with('-') => (Kind::TripleDash, rest.to_owned()),
                    _ => (Kind::Plain, text.to_owned()),
                }
            }
            _ => continue,
        };
        if matches!(token_type, TokenType::SingleLineComment { .. }) && source[..end].ends_with('\r') {
            end -= 1;
        }
        let Some(written) = source.get(start..end) else { continue };
        let first = lines.line_of(start);
        let last = lines.line_of(end.saturating_sub(1).max(start));
        let standalone = source[lines.start(first)..start].trim().is_empty()
            && source[end..lines.end(last).max(end)].trim().is_empty();
        out.push(Comment { range: start..end, kind, first, last, standalone, written: written.to_owned(), body });
    }
    out
}

/// Doc comments by index: each block alone, and runs of `---` lines on consecutive lines.
fn doc_units(comments: &[Comment]) -> Vec<Vec<usize>> {
    let mut units: Vec<Vec<usize>> = Vec::new();
    let mut previous: Option<usize> = None;
    for (index, comment) in comments.iter().enumerate() {
        let continues = previous.is_some_and(|p| {
            let before = &comments[p];
            p + 1 == index
                && before.kind == Kind::TripleDash
                && before.standalone
                && comment.kind == Kind::TripleDash
                && comment.standalone
                && comment.first == before.last + 1
        });
        if comment.is_doc() {
            match units.last_mut() {
                Some(unit) if continues => unit.push(index),
                _ => units.push(vec![index]),
            }
        }
        previous = Some(index);
    }
    units
}

/// The summary of each table-type field with a doc comment right above it, by the field's line.
fn field_summaries(parsed: &ParsedFile) -> Vec<(u32, String)> {
    let syntax = gloss_syntax::lower(parsed);
    let mut out = Vec::new();
    for decl in &syntax.decls {
        let DeclKind::TypeAlias(alias) = &decl.kind else { continue };
        for field in alias.fields.iter().flatten() {
            if field.leading.is_empty() || field.leading.blank_line_after {
                continue;
            }
            let run = syntax.comments_of(&field.leading);
            let Some(last) = run.last().filter(|c| !c.trailing) else { continue };
            let (kind, text, first_line) = match last.kind {
                CommentKind::Block { level } if level > 0 => (DocKind::Block { level }, last.text.clone(), last.start_line),
                CommentKind::TripleDash => {
                    let mut start = run.len() - 1;
                    while start > 0 {
                        let (above, below) = (&run[start - 1], &run[start]);
                        if above.kind != CommentKind::TripleDash || above.trailing || above.end_line + 1 != below.start_line {
                            break;
                        }
                        start -= 1;
                    }
                    let group = &run[start..];
                    let text = group.iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join("\n");
                    (DocKind::TripleDash, text, group[0].start_line)
                }
                _ => continue,
            };
            let block = gloss_doc::parse(&RawComment { kind, text: &text, first_line: first_line as usize });
            let summary = block.summary();
            if !summary.trim().is_empty() {
                out.push((field.line, summary));
            }
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Fate {
    Keep,
    Delete,
    /// The line's text becomes this, with its own line break.
    Text(String),
}

struct Plan<'a> {
    source: &'a str,
    lines: &'a Lines,
    comments: &'a [Comment],
    keep_lines: bool,
    /// [`Options::hover_lines`].
    hover_lines: bool,
    /// By line; index 0 is unused.
    fate: Vec<Fate>,
    /// The comment that fills each line alone (a line comment on a line of its own).
    whole: Vec<Option<usize>>,
    /// Lines inside a string or comment that started on an earlier line.
    covered: Vec<bool>,
    /// Lines that hold nothing but comments.
    comment_only: Vec<bool>,
    /// Bytes of doc comments that share their line with code, by line.
    cuts: BTreeMap<u32, Vec<Range<usize>>>,
    /// Lines added above a line.
    inserts: BTreeMap<u32, Vec<String>>,
    /// The notes that became summary lines, as written.
    replaced_notes: Vec<String>,
    /// The text of every summary line in the result.
    summaries: Vec<String>,
}

impl<'a> Plan<'a> {
    fn new(source: &'a str, lines: &'a Lines, comments: &'a [Comment], ast: &Ast, keep_lines: bool) -> Plan<'a> {
        let count = lines.count() as usize;
        let mut whole = vec![None; count + 1];
        let mut covered = vec![false; count + 1];
        let mut comment_only = vec![false; count + 1];
        for (index, comment) in comments.iter().enumerate() {
            if comment.standalone
                && comment.first == comment.last
                && comment.kind != Kind::DocBlock
                && !comment.written.starts_with("--[")
            {
                whole[comment.first as usize] = Some(index);
            }
            if comment.standalone {
                for line in comment.first..=comment.last {
                    comment_only[line as usize] = true;
                }
            }
            for line in comment.first + 1..=comment.last {
                covered[line as usize] = true;
            }
        }
        for token in ast.nodes().tokens() {
            let token = token.token();
            let (start, end) = (token.start_position().bytes(), token.end_position().bytes());
            if end > start {
                for line in lines.line_of(start) + 1..=lines.line_of(end - 1) {
                    covered[line as usize] = true;
                }
            }
        }
        Plan {
            source,
            lines,
            comments,
            keep_lines,
            hover_lines: false,
            fate: vec![Fate::Keep; count + 1],
            whole,
            covered,
            comment_only,
            cuts: BTreeMap::new(),
            inserts: BTreeMap::new(),
            replaced_notes: Vec::new(),
            summaries: Vec::new(),
        }
    }

    /// Every doc comment goes: whole lines for one on lines of its own, else its bytes.
    fn remove_docs(&mut self) {
        for comment in self.comments.iter().filter(|c| c.is_doc()) {
            if comment.standalone {
                for line in comment.first..=comment.last {
                    self.fate[line as usize] = Fate::Delete;
                }
                continue;
            }
            for line in comment.first..=comment.last {
                let start = comment.range.start.max(self.lines.start(line));
                let end = comment.range.end.min(self.lines.end(line));
                self.cuts.entry(line).or_default().push(start..end.max(start));
            }
        }
    }

    /// A line that holds nothing, outside any string or comment.
    fn is_blank(&self, line: u32) -> bool {
        let index = line as usize;
        self.fate[index] == Fate::Keep
            && !self.covered[index]
            && !self.cuts.contains_key(&line)
            && self.lines.text(self.source, line).trim().is_empty()
    }

    fn deleted(&self, line: u32) -> bool {
        self.fate[line as usize] == Fate::Delete
    }

    /// Whether a standalone `--[=[ ]=]` block with prose ends on line `line`.
    fn ends_block_with_prose(&self, line: u32) -> bool {
        line >= 1
            && self.comments.iter().any(|comment| {
                comment.kind == Kind::DocBlock && comment.standalone && comment.last == line && has_prose(&comment.written)
            })
    }

    /// The first line from `line` down that is not a comment; `None` past a blank line or the end.
    fn declaration_at(&self, line: u32) -> Option<u32> {
        let count = self.lines.count();
        let mut line = line.max(1);
        while line <= count && (self.deleted(line) || self.comment_only[line as usize]) {
            line += 1;
        }
        (line <= count && !self.is_blank(line) && !self.covered[line as usize]).then_some(line)
    }

    /// Writes `summary` on a `---` line directly above line `line`. False when it cannot.
    fn place(&mut self, line: u32, summary: &str) -> bool {
        if line == 0 || line > self.lines.count() || self.deleted(line) || self.covered[line as usize] {
            return false;
        }
        // A `---` line that says it already, among the removed lines right above.
        let mut above = line - 1;
        while above >= 1 && self.deleted(above) {
            let same = self.whole[above as usize].is_some_and(|index| {
                let comment = &self.comments[index];
                comment.kind == Kind::TripleDash && one_line(&comment.body) == summary
            });
            if same {
                self.fate[above as usize] = Fate::Keep;
                self.summaries.push(summary.to_owned());
                return true;
            }
            if self.keep_lines {
                break;
            }
            above -= 1;
        }
        // A `--` note right above that says the same, or a hover line, becomes the summary line.
        let mut above = line - 1;
        while above >= 1 && self.deleted(above) {
            above -= 1;
        }
        let mut summary = summary.to_owned();
        if above >= 1
            && self.fate[above as usize] == Fate::Keep
            && let Some(index) = self.whole[above as usize]
            && self.comments[index].is_note()
        {
            let note = &self.comments[index];
            let same = says_same(&note.body, &summary);
            if same || (self.hover_lines && self.ends_block_with_prose(above - 1)) {
                if !same {
                    summary = one_line(&note.body);
                }
                self.fate[above as usize] = Fate::Delete;
                self.replaced_notes.push(note.written.clone());
            }
        }

        let indent = indent_of(self.lines.text(self.source, line));
        let text = format!("{indent}--- {summary}");
        if !self.keep_lines {
            self.inserts.entry(line).or_default().push(text);
            self.summaries.push(summary);
            return true;
        }
        // A free line right above, or above `--` notes that then move up one line.
        let mut slot = line - 1;
        loop {
            if slot == 0 {
                return false;
            }
            if self.deleted(slot) || self.is_blank(slot) {
                break;
            }
            let note = self.whole[slot as usize].is_some_and(|index| self.comments[index].is_note());
            if note && self.fate[slot as usize] == Fate::Keep {
                slot -= 1;
                continue;
            }
            return false;
        }
        for moved in slot..line - 1 {
            let below = self.lines.text(self.source, moved + 1).to_owned();
            self.fate[moved as usize] = Fate::Text(below);
        }
        self.fate[line as usize - 1] = Fate::Text(text);
        self.summaries.push(summary.to_owned());
        true
    }

    /// Deletes the blank lines that removed lines would leave doubled or at the end of the file.
    fn tidy(&mut self) {
        let count = self.lines.count();
        let mut line = 1;
        while line <= count {
            if !self.deleted(line) {
                line += 1;
                continue;
            }
            let first = line;
            let mut last = line;
            while last < count && self.deleted(last + 1) {
                last += 1;
            }
            let mut above = first - 1;
            while above >= 1 && self.deleted(above) {
                above -= 1;
            }
            if above == 0 || self.is_blank(above) {
                let mut next = last + 1;
                while next <= count && self.is_blank(next) && !self.inserts.contains_key(&next) {
                    self.fate[next as usize] = Fate::Delete;
                    next += 1;
                }
                last = next - 1;
            }
            if (last + 1..=count).all(|l| self.deleted(l)) {
                while above >= 1 && self.is_blank(above) {
                    self.fate[above as usize] = Fate::Delete;
                    above -= 1;
                }
            }
            line = last + 1;
        }
    }

    /// Whether `comment` is in the result as it was written.
    fn kept(&self, comment: &Comment) -> bool {
        comment.standalone && (comment.first..=comment.last).all(|line| self.fate[line as usize] == Fate::Keep)
    }

    /// A line's text with the doc comments it shares with code cut out.
    fn line_text(&self, line: u32) -> String {
        let (start, end) = (self.lines.start(line), self.lines.end(line));
        let Some(cuts) = self.cuts.get(&line) else {
            return self.source[start..end].to_owned();
        };
        let mut cuts = cuts.clone();
        cuts.sort_by_key(|cut| cut.start);
        // Indentation and code before the first cut stay as they are.
        let mut out = self.source[start..cuts[0].start.max(start)].to_owned();
        let mut at = cuts[0].end.max(start);
        for cut in &cuts[1..] {
            join(&mut out, &self.source[at..cut.start.max(at)]);
            at = at.max(cut.end);
        }
        join(&mut out, &self.source[at..end]);
        let kept = out.trim_end();
        if kept.trim_start().is_empty() { String::new() } else { kept.to_owned() }
    }

    fn render(&self) -> String {
        let mut out = String::with_capacity(self.source.len());
        for line in 1..=self.lines.count() {
            let ending = self.lines.ending(self.source, line);
            if let Some(added) = self.inserts.get(&line) {
                let newline = if ending.is_empty() { self.lines.newline } else { ending };
                for text in added {
                    out.push_str(text);
                    out.push_str(newline);
                }
            }
            match &self.fate[line as usize] {
                Fate::Keep => out.push_str(&self.line_text(line)),
                Fate::Delete if !self.keep_lines => continue,
                Fate::Delete => {}
                Fate::Text(text) => out.push_str(text),
            }
            out.push_str(ending);
        }
        out
    }
}

/// Appends a piece of a line after a cut, with one space between pieces of code.
fn join(out: &mut String, piece: &str) {
    let piece = piece.trim_start();
    if out.trim().is_empty() {
        out.push_str(piece);
        return;
    }
    if piece.is_empty() {
        return;
    }
    let kept = out.trim_end().len();
    out.truncate(kept);
    out.push(' ');
    out.push_str(piece);
}

/// The leading whitespace of `line`.
fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// The code tokens of a file with their lines: everything but whitespace and comments.
fn code_tokens(ast: &Ast) -> Vec<(String, usize)> {
    ast.nodes()
        .tokens()
        .map(|token| (token.token().to_string(), token.token().start_position().line()))
        .collect()
}

/// Proves that `result` differs from `source` only in its doc comments.
fn check(ast: &Ast, comments: &[Comment], result: &str, plan: &Plan) -> Result<(), Error> {
    let parsed = gloss_syntax::parse_source("", result.to_owned());
    if let Some(error) = parsed.errors.first() {
        return Err(Error::Changed(format!("the result does not parse at line {}: {}", error.line, error.message)));
    }
    let (before, after) = (code_tokens(ast), code_tokens(&parsed.ast));
    if !before.iter().map(|token| &token.0).eq(after.iter().map(|token| &token.0)) {
        let at = before.iter().zip(&after).position(|(a, b)| a.0 != b.0).unwrap_or(before.len().min(after.len()));
        let line = before.get(at).or(before.last()).map_or(0, |token| token.1);
        return Err(Error::Changed(format!("the code changed near line {line}")));
    }
    let lines = Lines::new(result);
    let packed = self::comments(result, &parsed.ast, &lines);
    let mut notes: Vec<&str> = comments.iter().filter(|c| !c.is_doc()).map(|c| c.written.as_str()).collect();
    for replaced in &plan.replaced_notes {
        if let Some(at) = notes.iter().position(|note| note == replaced) {
            notes.remove(at);
        }
    }
    let kept: Vec<&str> = packed.iter().filter(|c| !c.is_doc()).map(|c| c.written.as_str()).collect();
    if notes != kept {
        let at = notes.iter().zip(&kept).position(|(a, b)| a != b).unwrap_or(notes.len().min(kept.len()));
        let line = packed.iter().filter(|c| !c.is_doc()).nth(at).map_or(0, |c| c.first);
        return Err(Error::Changed(format!("a comment that is not a doc comment changed near line {line} of the result")));
    }
    let mut docs: Vec<String> = packed
        .iter()
        .filter(|c| c.is_doc())
        .map(|c| if c.kind == Kind::TripleDash { one_line(&c.body) } else { c.written.clone() })
        .collect();
    let mut expected = plan.summaries.clone();
    docs.sort();
    expected.sort();
    if docs != expected {
        return Err(Error::Changed("the doc comments left are not the summary lines".into()));
    }
    Ok(())
}
