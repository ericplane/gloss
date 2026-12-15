//! Where comments go: above their declarations, with a body laid out one member per line when a
//! member shares its line with code before it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

use gloss_edit::{LineIndex, TextEdit, indent_of};

use crate::doc;
use crate::parse::{Decl, DtsFile};

/// A comment to write above a declaration.
pub(crate) struct Comment<'f> {
    pub decl: &'f Decl,
    pub text: String,
    pub tags: Vec<Vec<String>>,
    /// Whether a blank line separates the text from the tags.
    pub gap: bool,
}

/// The edits that write `comments` in `file`, and the indices of those left out: comments on
/// declarations with code before them on their line that no body holds.
pub(crate) fn place(file: &DtsFile, comments: &[Comment]) -> (Vec<TextEdit>, Vec<usize>) {
    let text = file.text.as_str();
    let index = LineIndex::new(text);
    let in_place: Vec<Option<TextEdit>> = comments.iter().map(|comment| in_place(text, &index, comment)).collect();
    let laid: BTreeSet<usize> = comments
        .iter()
        .zip(&in_place)
        .filter(|(_, edit)| edit.is_none())
        .filter_map(|(comment, _)| comment.decl.holder)
        .collect();
    let mut edits = Vec::new();
    let mut skipped = Vec::new();
    // Comments that a laid-out body writes, by body and member start.
    let mut members: HashMap<(usize, usize), usize> = HashMap::new();
    for (at, (comment, edit)) in comments.iter().zip(in_place).enumerate() {
        match (comment.decl.holder.filter(|body| laid.contains(body)), edit) {
            (Some(body), _) => {
                members.insert((body, comment.decl.start), at);
            }
            (None, Some(edit)) => edits.push(edit),
            (None, None) => skipped.push(at),
        }
    }
    if laid.is_empty() {
        return (edits, skipped);
    }

    let unit = indent_unit(text);
    let newline = index.newline();
    let mut order: Vec<usize> = laid.into_iter().collect();
    order.sort_by_key(|&body| file.bodies[body].open);
    // The lines the layout starts and their indents: a body whose `{` moves indents from there.
    let mut breaks: Vec<(usize, String)> = Vec::new();
    let mut parts: Vec<(Range<usize>, Vec<TextEdit>)> = Vec::new();
    for id in order {
        let body = &file.bodies[id];
        let line = line_start(&index, body.open);
        let moved_to = breaks.iter().filter(|(at, _)| (line..=body.open).contains(at)).max_by_key(|(at, _)| *at);
        let base = moved_to.map_or_else(|| indent_of(&text[line..]).to_owned(), |(_, indent)| indent.clone());
        let inner = format!("{base}{unit}");
        let mut own = Vec::new();
        for slot in &body.members {
            let lead = slot.doc.as_ref().map_or(slot.start, |doc| doc.start);
            let moved = !starts_line(text, &index, lead);
            let indent = if moved { inner.clone() } else { indent_of(&text[line_start(&index, lead)..]).to_owned() };
            if moved {
                own.push(TextEdit::replace(spaces_before(text, lead)..lead, format!("{newline}{indent}")));
                breaks.push((lead, indent.clone()));
            }
            if let Some(comment) = members.remove(&(id, slot.start)).map(|at| &comments[at]) {
                let new = doc::render(&comment.text, &comment.tags, comment.gap, &indent, newline, true);
                own.push(match &slot.doc {
                    Some(doc) => TextEdit::replace(doc.clone(), new),
                    None => TextEdit::insert(slot.start, format!("{new}{newline}{indent}")),
                });
            }
            // A moved member goes below its comment.
            if let Some(doc) = slot.doc.as_ref().filter(|_| moved)
                && text[doc.end..slot.start].bytes().all(|byte| byte == b' ' || byte == b'\t')
            {
                own.push(TextEdit::replace(doc.end..slot.start, format!("{newline}{indent}")));
                breaks.push((slot.start, indent));
            }
        }
        if !starts_line(text, &index, body.close) {
            own.push(TextEdit::replace(spaces_before(text, body.close)..body.close, format!("{newline}{base}")));
            breaks.push((body.close, base));
        }
        parts.push((body.open + 1..body.close, own));
    }
    skipped.extend(members.into_values());
    skipped.sort_unstable();

    // Innermost first, so a body's one edit takes in the edits inside it.
    parts.sort_by_key(|(range, _)| range.len());
    for (range, own) in parts {
        let (inside, outside): (Vec<TextEdit>, Vec<TextEdit>) =
            edits.into_iter().partition(|edit| range.start <= edit.range.start && edit.range.end <= range.end);
        edits = outside;
        let shift = |edit: &TextEdit| {
            TextEdit::replace(edit.range.start - range.start..edit.range.end - range.start, edit.text.clone())
        };
        let local: Vec<TextEdit> = own.iter().chain(&inside).map(shift).collect();
        match gloss_edit::apply(&text[range.clone()], &local) {
            Ok(new) => edits.push(TextEdit::replace(range, new)),
            // Overlapping edits are refused when the file is written.
            Err(_) => edits.extend(own.into_iter().chain(inside)),
        }
    }
    (edits, skipped)
}

/// The edit that writes `comment` where its declaration is, or `None` when code comes before it
/// on its line.
fn in_place(text: &str, index: &LineIndex, comment: &Comment) -> Option<TextEdit> {
    let newline = index.newline();
    let decl = comment.decl;
    match &decl.doc {
        Some(existing) => {
            let line_start = index.line_start(index.line_of(existing.start))?;
            let before = &text[line_start..existing.start];
            let indent = indent_of(before);
            let new = doc::render(&comment.text, &comment.tags, comment.gap, indent, newline, true);
            if before.len() != indent.len() && new.contains('\n') {
                return None;
            }
            Some(TextEdit::replace(existing.start..existing.end, new))
        }
        None => {
            let line_start = index.line_start(decl.line)?;
            let before = &text[line_start..decl.start];
            if !before.trim().is_empty() {
                return None;
            }
            let new = doc::render(&comment.text, &comment.tags, comment.gap, before, newline, true);
            Some(TextEdit::insert(line_start, format!("{before}{new}{newline}")))
        }
    }
}

/// The file's indent unit: a tab when most indented lines start with one, else the most common
/// step between space-indented lines; four spaces when no line is indented.
pub(crate) fn indent_unit(text: &str) -> String {
    let (mut tabs, mut spaced) = (0, 0);
    let mut steps: BTreeMap<usize, usize> = BTreeMap::new();
    let mut previous = 0;
    for line in text.lines() {
        let code = line.trim_start_matches([' ', '\t']);
        // Blank lines and the inside of comments say nothing.
        if code.is_empty() || code.starts_with('*') {
            continue;
        }
        let indent = line.len() - code.len();
        if line.starts_with('\t') {
            tabs += 1;
            continue;
        }
        spaced += usize::from(indent > 0);
        if indent > previous {
            *steps.entry(indent - previous).or_default() += 1;
        }
        previous = indent;
    }
    let step = steps.into_iter().max_by_key(|&(step, count)| (count, std::cmp::Reverse(step)));
    match step {
        _ if tabs > spaced => "\t".to_owned(),
        Some((step, _)) => " ".repeat(step),
        None => "    ".to_owned(),
    }
}

fn line_start(index: &LineIndex, at: usize) -> usize {
    index.line_start(index.line_of(at)).unwrap_or(0)
}

/// Whether only whitespace comes before `at` on its line.
fn starts_line(text: &str, index: &LineIndex, at: usize) -> bool {
    text[line_start(index, at)..at].trim().is_empty()
}

/// Where the spaces and tabs right before `at` start.
fn spaces_before(text: &str, at: usize) -> usize {
    text[..at].trim_end_matches([' ', '\t']).len()
}
