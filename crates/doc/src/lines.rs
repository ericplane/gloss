//! Splitting a comment into lines, dedenting them, and finding code fences.

/// A tab advances to the next multiple of this many columns, as in CommonMark.
const TAB_WIDTH: usize = 4;

/// How a comment's text is laid out, which decides how it is dedented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    /// The body of `--[=[ ... ]=]`, whose first line is the rest of the opening line.
    Block,
    /// `---` or `--` lines with only the dashes removed.
    LineComment,
    /// Plain Markdown, such as a docs-folder entry.
    Plain,
}

/// One line of a comment after dedenting.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Line<'a> {
    /// 1-based file line.
    pub number: usize,
    /// The dedented text; leading whitespace means deeper than the base indentation.
    pub text: &'a str,
    /// Inside a closed fenced code block, the fence lines included.
    pub fenced: bool,
    /// A `------` separator or `--- @module` line, which Moonwave drops.
    pub skip: bool,
}

impl Line<'_> {
    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    /// At the base indentation.
    pub fn is_base(&self) -> bool {
        !self.text.starts_with([' ', '\t'])
    }
}

/// A comment split into lines, plus what was noticed about its layout.
#[derive(Debug)]
pub(crate) struct LaidOut<'a> {
    pub lines: Vec<Line<'a>>,
    /// In a `--[=[` block, the first line indented unlike the first indented line.
    pub mixed_indent: Option<usize>,
    /// The opening line of a `--[=[` block when it has text after `--[=[`.
    pub opener_text: Option<usize>,
    /// Lines that open a fence that is never closed.
    pub unclosed_fences: Vec<usize>,
}

pub(crate) fn lay_out(text: &str, first_line: usize, layout: Layout) -> LaidOut<'_> {
    let raw: Vec<&str> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .map(|line| match layout {
            Layout::LineComment => line.strip_prefix([' ', '\t']).unwrap_or(line),
            Layout::Block | Layout::Plain => line,
        })
        .collect();
    let number = |index: usize| first_line.saturating_add(index);
    let blank = |line: &str| line.trim().is_empty();
    let skip: Vec<bool> = raw
        .iter()
        .map(|line| layout == Layout::LineComment && is_dropped_line_comment(line))
        .collect();
    // The opening line of a block does not count towards the indentation.
    let counts =
        |index: usize| (layout != Layout::Block || index > 0) && !skip[index] && !blank(raw[index]);

    let base = (0..raw.len())
        .filter(|&i| counts(i))
        .map(|i| indent_width(raw[i]))
        .min()
        .unwrap_or(0);

    let mut mixed_indent = None;
    if layout == Layout::Block {
        let mut counted = (0..raw.len()).filter(|&i| counts(i));
        if let Some(first) = counted.next() {
            let indent = leading_whitespace(raw[first]);
            mixed_indent = counted.find(|&i| !raw[i].starts_with(indent)).map(number);
        }
    }

    let opener_text =
        (layout == Layout::Block && !raw.is_empty() && !blank(raw[0])).then(|| number(0));

    let last = raw.len() - 1;
    let mut lines: Vec<Line> = raw
        .iter()
        .enumerate()
        .map(|(i, &line)| {
            let mut text = if blank(line) {
                ""
            } else if layout == Layout::Block && i == 0 {
                line.trim_start()
            } else {
                strip_width(line, base)
            };
            // The text before `]=]` on the closing line ends at the bracket.
            if layout == Layout::Block && i == last {
                text = text.trim_end();
            }
            Line {
                number: number(i),
                text,
                fenced: false,
                skip: skip[i],
            }
        })
        .collect();

    let unclosed_fences = mark_fences(&mut lines);

    LaidOut {
        lines,
        mixed_indent,
        opener_text,
        unclosed_fences,
    }
}

/// A dash-only separator or a Roblox LSP `@module` line, which Moonwave drops.
fn is_dropped_line_comment(line: &str) -> bool {
    let trimmed = line.trim();
    (!trimmed.is_empty() && trimmed.chars().all(|c| c == '-')) || trimmed.starts_with("@module")
}

/// Marks the lines of closed code fences; returns the lines of fences that never close.
fn mark_fences(lines: &mut [Line]) -> Vec<usize> {
    let mut unclosed = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let Some(fence) = (!lines[i].skip)
            .then(|| Fence::open(lines[i].text))
            .flatten()
        else {
            i += 1;
            continue;
        };
        let close = (i + 1..lines.len()).find(|&j| !lines[j].skip && fence.closes(lines[j].text));
        if let Some(j) = close {
            for line in &mut lines[i..=j] {
                line.fenced = true;
            }
            i = j + 1;
        } else {
            unclosed.push(lines[i].number);
            i += 1;
        }
    }
    unclosed
}

/// An opening code fence: three or more backticks or tildes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Fence {
    marker: char,
    len: usize,
}

impl Fence {
    /// The fence `line` opens, if any.
    pub fn open(line: &str) -> Option<Fence> {
        let text = line.trim_start();
        let marker = text.chars().next().filter(|&c| c == '`' || c == '~')?;
        let len = text.chars().take_while(|&c| c == marker).count();
        // `marker` is one byte, so `len` is also a byte offset.
        if len < 3 || (marker == '`' && text[len..].contains('`')) {
            return None;
        }
        Some(Fence { marker, len })
    }

    /// Whether `line` closes this fence.
    pub fn closes(&self, line: &str) -> bool {
        let text = line.trim_start();
        let len = text.chars().take_while(|&c| c == self.marker).count();
        len >= self.len && text[len..].trim().is_empty()
    }
}

/// Width in columns of the leading spaces and tabs.
fn indent_width(line: &str) -> usize {
    let mut column = 0;
    for c in line.chars() {
        match c {
            ' ' => column += 1,
            '\t' => column = next_tab_stop(column),
            _ => break,
        }
    }
    column
}

/// Removes up to `width` columns of indentation; a tab that would cross `width` is kept.
fn strip_width(line: &str, width: usize) -> &str {
    let mut column = 0;
    for (i, c) in line.char_indices() {
        let next = match c {
            ' ' => column + 1,
            '\t' => next_tab_stop(column),
            _ => return &line[i..],
        };
        if next > width {
            return &line[i..];
        }
        column = next;
    }
    ""
}

fn next_tab_stop(column: usize) -> usize {
    (column / TAB_WIDTH + 1) * TAB_WIDTH
}

fn leading_whitespace(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}
