//! Diffs, by line: insertions as strings, deletions as keywords, hunk headers as functions, and
//! file headers as comments.

use crate::{Class, Spans};

pub(crate) fn spans(code: &str) -> Spans {
    let mut spans = Spans::default();
    let mut offset = 0;
    // Before the first hunk of a file, `---` and `+++` lines name the files.
    let mut header = true;
    for line in code.split_inclusive('\n') {
        let text = line.trim_end_matches(['\n', '\r']);
        let class = if text.starts_with("diff ") || text.starts_with("index ") {
            header = true;
            Some(Class::Comment)
        } else if text.starts_with("@@") {
            header = false;
            Some(Class::Function)
        } else if header && (text.starts_with("--- ") || text.starts_with("+++ ")) {
            Some(Class::Comment)
        } else if text.starts_with('+') || text.starts_with('>') {
            Some(Class::String)
        } else if text.starts_with('-') || text.starts_with('<') {
            Some(Class::Keyword)
        } else if text.starts_with('\\') {
            Some(Class::Comment)
        } else {
            None
        };
        if let Some(class) = class {
            spans.push(offset, offset + text.len(), class);
        }
        offset += line.len();
    }
    spans
}
