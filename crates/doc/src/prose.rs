//! Summary and first sentence of a Markdown description.

use crate::lines::Fence;

/// The first paragraph of `description`, collapsed to one line.
pub(crate) fn summary(description: &str) -> String {
    let mut words: Vec<&str> = Vec::new();
    let mut fence: Option<Fence> = None;
    for line in description.split('\n') {
        if let Some(open) = fence {
            if open.closes(line) {
                fence = None;
            }
            continue;
        }
        let text = line.trim();
        let opens = Fence::open(text);
        let separator = text.is_empty() || opens.is_some() || text.starts_with(":::");
        if separator || is_heading(text) || (!words.is_empty() && interrupts(text)) {
            if !words.is_empty() {
                break;
            }
            fence = opens;
            continue;
        }
        words.extend(text.split_whitespace());
    }
    words.join(" ")
}

/// An ATX heading: one to six `#`, then a space or nothing.
fn is_heading(text: &str) -> bool {
    let hashes = text.len() - text.trim_start_matches('#').len();
    (1..=6).contains(&hashes) && text[hashes..].chars().next().is_none_or(|c| c == ' ')
}

/// Whether a line interrupts a paragraph: a list item, a quote or a table row.
fn interrupts(text: &str) -> bool {
    let bullet = text
        .strip_prefix(['-', '*', '+'])
        .is_some_and(|rest| rest.starts_with(' '));
    let first_item = ["1. ", "1) "].iter().any(|start| text.starts_with(start));
    bullet || first_item || text.starts_with('>') || text.starts_with('|')
}

/// The first sentence of a one-line summary.
pub(crate) fn first_sentence(summary: &str) -> String {
    let mut code = false;
    let mut depth = 0usize;
    let mut chars = summary.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '`' => code = !code,
            _ if code => {}
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            '.' | '!' | '?' if depth == 0 => {
                let at_end = chars.peek().is_none_or(|&(_, next)| next.is_whitespace());
                if at_end && !(c == '.' && is_abbreviation(&summary[..i])) {
                    return summary[..i + c.len_utf8()].to_owned();
                }
            }
            _ => {}
        }
    }
    summary.to_owned()
}

/// Whether the text before a `.` ends in an abbreviation such as `e.g`.
fn is_abbreviation(before: &str) -> bool {
    let word = before.rsplit(char::is_whitespace).next().unwrap_or(before);
    let word = word.trim_start_matches(['(', '[', '"', '\'']);
    ["e.g", "i.e", "vs", "cf"]
        .iter()
        .any(|abbreviation| word.eq_ignore_ascii_case(abbreviation))
}
