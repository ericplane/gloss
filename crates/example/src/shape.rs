//! Making example blocks parse: `...` placeholders are blanked, and paragraphs of table
//! fields are wrapped in `local _ = {` ... `}`, keeping lines and columns in place.

use crate::lex::{self, Tok};

/// How a block was made to parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    /// As written.
    Raw,
    /// With `...` placeholders blanked.
    Placeholder,
    /// Every paragraph is table fields.
    Fields,
    /// Statements and table fields.
    Mixed,
    /// Nothing parses.
    Unparsed,
}

/// A shaped line and the 0-based block line it came from; `None` for a line shaping added.
pub(crate) type ShapedLine = (String, Option<usize>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shaped {
    pub shape: Shape,
    pub lines: Vec<ShapedLine>,
    /// For [`Shape::Unparsed`]: the block's first syntax error as 1-based (line, column, message).
    pub error: Option<(usize, usize, String)>,
}

pub(crate) fn shape(lines: &[String]) -> Shaped {
    let original = lines.join("\n");
    let as_is = |text: &str, shape| Shaped {
        shape,
        lines: text
            .split('\n')
            .enumerate()
            .map(|(i, line)| (line.to_owned(), Some(i)))
            .collect(),
        error: None,
    };
    // `{ ... }` parses (it packs the chunk's varargs), but in a guide it means "elided".
    let braced = blank_braced_ellipses(&original);
    let base = braced.as_deref().unwrap_or(&original);
    if lex::parses(base) {
        let shape = if braced.is_some() {
            Shape::Placeholder
        } else {
            Shape::Raw
        };
        return as_is(base, shape);
    }
    let blanked = blank_placeholders(base);
    let fixed = blanked.as_deref().unwrap_or(base);
    if blanked.is_some() && lex::parses(fixed) {
        return as_is(fixed, Shape::Placeholder);
    }
    if let Some(shaped) = paragraphs(fixed) {
        return shaped;
    }
    let mut unparsed = as_is(&original, Shape::Unparsed);
    unparsed.error = lex::first_error(&original);
    unparsed
}

/// Blanks the `...` in `{ ... }`. `None` when there is none.
fn blank_braced_ellipses(text: &str) -> Option<String> {
    let toks = lex::code_tokens(text);
    let ranges: Vec<(usize, usize)> = toks
        .windows(3)
        .filter(|w| w[0].is_symbol("{") && w[1].is_symbol("...") && w[2].is_symbol("}"))
        .map(|w| (w[1].start, w[1].end))
        .collect();
    (!ranges.is_empty()).then(|| lex::blank(text, &ranges))
}

/// Blanks `...` that stands for statements (alone on a line, or `then ... end`); `None` if none.
fn blank_placeholders(text: &str) -> Option<String> {
    let toks = lex::code_tokens(text);
    let mut ranges = Vec::new();
    for (i, tok) in toks.iter().enumerate() {
        if !tok.is_symbol("...") {
            continue;
        }
        let prev = i.checked_sub(1).and_then(|p| toks.get(p));
        let next = toks.get(i + 1);
        if alone_on_line(&toks, i) || inline_placeholder(prev, next) {
            ranges.push((tok.start, tok.end));
        }
    }
    (!ranges.is_empty()).then(|| lex::blank(text, &ranges))
}

fn alone_on_line(toks: &[Tok], index: usize) -> bool {
    let line = toks[index].line;
    toks.iter()
        .enumerate()
        .all(|(i, t)| i == index || !(t.line <= line && line <= t.end_line))
}

fn inline_placeholder(prev: Option<&Tok>, next: Option<&Tok>) -> bool {
    let opens = prev.is_some_and(|t| ["then", "do", "else", ")"].iter().any(|s| t.is_symbol(s)));
    opens && next.is_some_and(|t| t.is_symbol("end"))
}

/// Groups paragraphs until each parses as statements or table fields; `None` if one never does.
fn paragraphs(text: &str) -> Option<Shaped> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut runs = Vec::new();
    let mut start = None;
    for (i, line) in lines.iter().chain(std::iter::once(&"")).enumerate() {
        match (line.trim().is_empty(), start) {
            (true, Some(s)) => {
                runs.push((s, i));
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    let mut out: Vec<ShapedLine> = Vec::new();
    let mut any_statements = false;
    let mut cursor = 0;
    let mut i = 0;
    while i < runs.len() {
        let mut grouped = None;
        for j in i..runs.len() {
            let (a, b) = (runs[i].0, runs[j].1);
            let chunk = lines[a..b].join("\n");
            if lex::parses(&chunk) {
                grouped = Some((j, a, b, false));
                break;
            }
            if lex::parses(&format!("local _ = {{\n{chunk}\n}}")) {
                grouped = Some((j, a, b, true));
                break;
            }
        }
        let (j, a, b, fields) = grouped?;
        out.extend((cursor..a).map(|k| (lines[k].to_owned(), Some(k))));
        if fields {
            out.push(("local _ = {".to_owned(), None));
        }
        out.extend((a..b).map(|k| (lines[k].to_owned(), Some(k))));
        if fields {
            out.push(("}".to_owned(), None));
        }
        any_statements |= !fields;
        cursor = b;
        i = j + 1;
    }
    out.extend((cursor..lines.len()).map(|k| (lines[k].to_owned(), Some(k))));
    let joined: Vec<&str> = out.iter().map(|(line, _)| line.as_str()).collect();
    if !lex::parses(&joined.join("\n")) {
        return None;
    }
    let shape = if any_statements {
        Shape::Mixed
    } else {
        Shape::Fields
    };
    Some(Shaped {
        shape,
        lines: out,
        error: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.split('\n').map(str::to_owned).collect()
    }

    fn texts(shaped: &Shaped) -> Vec<&str> {
        shaped.lines.iter().map(|(t, _)| t.as_str()).collect()
    }

    #[test]
    fn code_that_parses_is_left_alone() {
        let shaped = shape(&lines("local x = select(\"#\", ...)\nprint(x)"));
        assert_eq!(shaped.shape, Shape::Raw);
        assert_eq!(texts(&shaped), ["local x = select(\"#\", ...)", "print(x)"]);
        assert_eq!(shaped.lines[1].1, Some(1));
    }

    #[test]
    fn braced_ellipses_are_always_blanked() {
        let shaped = shape(&lines("return Net.Define(\"Combat\", { ... })"));
        assert_eq!(shaped.shape, Shape::Placeholder);
        assert_eq!(texts(&shaped), ["return Net.Define(\"Combat\", {     })"]);
    }

    #[test]
    fn statement_placeholders_are_blanked_in_place() {
        let shaped = shape(&lines(
            "if ready then\n    ... -- your code\nend\nfoo(function() ... end)\nlocal s = \"...\"",
        ));
        assert_eq!(shaped.shape, Shape::Placeholder);
        assert_eq!(
            texts(&shaped),
            [
                "if ready then",
                "        -- your code",
                "end",
                "foo(function()     end)",
                "local s = \"...\""
            ]
        );
    }

    #[test]
    fn field_paragraphs_are_wrapped() {
        let shaped = shape(&lines(
            "Coins = Scribe.Int(0),\nGems = Scribe.Int(0),\n\nlocal x = 1\n\nXp = Scribe.Int(0),",
        ));
        assert_eq!(shaped.shape, Shape::Mixed);
        assert_eq!(
            texts(&shaped),
            [
                "local _ = {",
                "Coins = Scribe.Int(0),",
                "Gems = Scribe.Int(0),",
                "}",
                "",
                "local x = 1",
                "",
                "local _ = {",
                "Xp = Scribe.Int(0),",
                "}"
            ]
        );
        let origins: Vec<Option<usize>> = shaped.lines.iter().map(|(_, o)| *o).collect();
        assert_eq!(
            origins,
            [
                None,
                Some(0),
                Some(1),
                None,
                Some(2),
                Some(3),
                Some(4),
                None,
                Some(5),
                None
            ]
        );
        let fields = shape(&lines("Settings = Scribe.Flags({ \"Music\" }),"));
        assert_eq!(fields.shape, Shape::Fields);
    }

    #[test]
    fn paragraphs_grow_until_they_parse() {
        // The function spans a blank line, so the two paragraphs only parse together.
        let shaped = shape(&lines("local function f()\n    a()\n\n    b()\nend\n\nx +"));
        assert_eq!(shaped.shape, Shape::Unparsed);
        let grown = shape(&lines("Grant = function(data)\n    a()\n\n    b()\nend,"));
        assert_eq!(grown.shape, Shape::Fields);
        assert_eq!(grown.lines.len(), 7);
    }

    #[test]
    fn unparsed_blocks_keep_their_lines_and_report_the_first_error() {
        let shaped = shape(&lines("essence + 5\nessence * 2"));
        assert_eq!(shaped.shape, Shape::Unparsed);
        assert_eq!(texts(&shaped), ["essence + 5", "essence * 2"]);
        assert_eq!(shaped.error.as_ref().map(|e| e.0), Some(1));
    }
}
