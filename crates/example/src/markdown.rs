//! Fenced `lua` and `luau` blocks in Markdown, with gloss's annotations: the info-string
//! words `no-check`, `fails`, `path=` and `class=`, trailing `--! error` comments, and hidden
//! `--# ` lines that are checked but not rendered.

use std::collections::BTreeSet;

use crate::lex::{self, Kind};
use crate::place::Class;

/// One fenced `lua` or `luau` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Block {
    /// The Markdown file, relative to the project root, with `/` separators.
    pub md: String,
    /// 1-based line of the opening fence.
    pub fence_line: u32,
    /// 1-based line of the first code line (the fence line plus one).
    pub first_line: u32,
    /// Characters of indentation stripped from each code line.
    pub indent: u32,
    pub info: Info,
    /// The code lines, without the fence's indentation; hidden lines have `--# ` blanked.
    pub lines: Vec<String>,
    /// Markdown lines marked `--! error`.
    pub expect_lines: BTreeSet<u32>,
    /// Hidden lines from the overlay, checked above the block's own lines.
    pub hidden: Vec<String>,
}

impl Block {
    pub fn code(&self) -> String {
        self.lines.join("\n")
    }

    /// The Markdown line of code line `index` (0-based).
    pub fn md_line(&self, index: usize) -> u32 {
        self.first_line.saturating_add(index as u32)
    }
}

/// The info string of a fence: the language and gloss's attributes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Info {
    pub lang: String,
    pub no_check: bool,
    pub fails: bool,
    pub path: Option<String>,
    pub class: Option<Class>,
    /// Words gloss does not know, for a warning.
    pub unknown: Vec<String>,
}

const LANGS: [&str; 2] = ["lua", "luau"];

/// Every `lua`/`luau` block in `text`, the contents of the Markdown file `md`.
pub(crate) fn extract(md: &str, text: &str) -> Vec<Block> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let Some(open) = opening_fence(lines[i]) else {
            i += 1;
            continue;
        };
        let mut j = i + 1;
        while j < lines.len() && !is_closing_fence(lines[j], open.ch, open.len) {
            j += 1;
        }
        let info = parse_info(open.info);
        if LANGS.contains(&info.lang.as_str()) {
            let code: Vec<String> = lines[i + 1..j]
                .iter()
                .map(|line| unhide(strip_indent(line, open.indent)))
                .collect();
            let fence_line = (i + 1) as u32;
            let mut block = Block {
                md: md.to_owned(),
                fence_line,
                first_line: fence_line + 1,
                indent: open.indent as u32,
                info,
                lines: code,
                expect_lines: BTreeSet::new(),
                hidden: Vec::new(),
            };
            block.expect_lines = error_markers(&block);
            blocks.push(block);
        }
        i = j + 1;
    }
    blocks
}

struct Fence<'a> {
    indent: usize,
    ch: char,
    len: usize,
    info: &'a str,
}

fn opening_fence(line: &str) -> Option<Fence<'_>> {
    let rest = line.trim_start_matches([' ', '\t']);
    let indent = line.len() - rest.len();
    let ch = rest.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let len = rest.chars().take_while(|&c| c == ch).count();
    if len < 3 {
        return None;
    }
    let info = rest[len..].trim();
    if ch == '`' && info.contains('`') {
        return None;
    }
    Some(Fence {
        indent,
        ch,
        len,
        info,
    })
}

fn is_closing_fence(line: &str, ch: char, len: usize) -> bool {
    let rest = line.trim_start_matches([' ', '\t']);
    let run = rest.chars().take_while(|&c| c == ch).count();
    run >= len && rest[run..].trim().is_empty()
}

/// Removes up to `indent` leading spaces or tabs.
fn strip_indent(line: &str, indent: usize) -> &str {
    let mut cut = 0;
    for (count, byte) in line.bytes().enumerate() {
        if count >= indent || (byte != b' ' && byte != b'\t') {
            break;
        }
        cut += 1;
    }
    &line[cut..]
}

/// A hidden line `--# code` becomes `    code`; `--#` alone becomes blank.
fn unhide(line: &str) -> String {
    let body = line.trim_start_matches([' ', '\t']);
    let lead = &line[..line.len() - body.len()];
    if let Some(code) = body.strip_prefix("--# ") {
        format!("{lead}    {code}")
    } else if body.trim_end() == "--#" {
        String::new()
    } else {
        line.to_owned()
    }
}

/// Splits an info string into words, keeping quoted values (`path="a b"`) together.
fn info_words(info: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    for c in info.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c.is_whitespace() => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            None => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

pub(crate) fn parse_info(info: &str) -> Info {
    let words = info_words(info);
    let mut out = Info {
        lang: words.first().map(|w| w.to_lowercase()).unwrap_or_default(),
        ..Info::default()
    };
    for word in words.iter().skip(1) {
        match word.as_str() {
            "no-check" => out.no_check = true,
            "fails" => out.fails = true,
            _ => {
                if let Some(path) = word.strip_prefix("path=") {
                    if !path.is_empty() {
                        out.path = Some(path.to_owned());
                    }
                } else if let Some(class) = word.strip_prefix("class=") {
                    match Class::parse(class) {
                        Some(class) => out.class = Some(class),
                        None => out.unknown.push(word.clone()),
                    }
                } else if is_gloss_word(word) {
                    out.unknown.push(word.clone());
                }
            }
        }
    }
    out
}

/// Whether an unknown info-string word looks meant for gloss (`nocheck`), not another tool.
fn is_gloss_word(word: &str) -> bool {
    !word.contains(['=', '{', '}'])
        && (word.starts_with("no-")
            || matches!(word, "path" | "class")
            || gloss_check::suggest(word, ["no-check", "fails"]).is_some())
}

/// Markdown lines whose code ends with a `--! error` comment.
fn error_markers(block: &Block) -> BTreeSet<u32> {
    let tokens = lex::tokens(&block.code());
    let mut marked = BTreeSet::new();
    let mut code_lines = BTreeSet::new();
    for token in &tokens {
        match &token.kind {
            Kind::Whitespace => {}
            Kind::Comment { text, block: false } => {
                if is_error_marker(text) && code_lines.contains(&token.line) {
                    marked.insert(block.md_line(token.line - 1));
                }
            }
            Kind::Comment { .. } => {}
            _ => {
                code_lines.extend(token.line..=token.end_line);
            }
        }
    }
    marked
}

/// `! error`, `!error` or `! error: why`: the text of an expected-error comment.
fn is_error_marker(comment: &str) -> bool {
    let Some(rest) = comment.strip_prefix('!') else {
        return false;
    };
    let Some(after) = rest.trim_start().strip_prefix("error") else {
        return false;
    };
    after.is_empty() || after.starts_with([' ', '\t', ':'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_lua_and_luau_fences_only() {
        let md = "# T\n\n```lua\nlocal a = 1\n```\n\n```ts\nlet b = 2\n```\n\n~~~luau\nlocal c = 3\n~~~\n";
        let blocks = extract("docs/a.md", md);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].md, "docs/a.md");
        assert_eq!((blocks[0].fence_line, blocks[0].first_line), (3, 4));
        assert_eq!(blocks[0].lines, ["local a = 1"]);
        assert_eq!(blocks[1].info.lang, "luau");
        assert_eq!(blocks[1].fence_line, 11);
    }

    #[test]
    fn indented_fences_in_admonitions_strip_their_indent() {
        let md = "!!! warning \"Careful\"\n    Text.\n\n    ```lua\n    if x then\n        y()\n    end\n    ```\n";
        let blocks = extract("a.md", md);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].indent, 4);
        assert_eq!(blocks[0].lines, ["if x then", "    y()", "end"]);
        assert_eq!(blocks[0].first_line, 5);
    }

    #[test]
    fn closing_fences_follow_commonmark() {
        // Shorter fences don't close longer ones; longer ones and the end of the file do.
        let md = "````lua\nlocal s = [[\n```\n]]\n`````\nafter\n```lua\nunclosed()\n";
        let blocks = extract("a.md", md);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].lines, ["local s = [[", "```", "]]"]);
        assert_eq!(blocks[1].lines, ["unclosed()", ""]);
        let nested = "````md\n```lua\nx()\n```\n````\n";
        assert!(extract("a.md", nested).is_empty());
        assert!(extract("a.md", "```lua `x`\ny\n```\n").is_empty());
    }

    #[test]
    fn info_string_flags() {
        let info = parse_info(
            "lua no-check fails path=\"ReplicatedStorage/Shared/X\" title=\"a b\" class=Script",
        );
        assert_eq!(info.lang, "lua");
        assert!(info.no_check && info.fails);
        assert_eq!(info.path.as_deref(), Some("ReplicatedStorage/Shared/X"));
        assert_eq!(info.class, Some(Class::Script));
        assert!(info.unknown.is_empty());
        assert_eq!(
            parse_info("luau nocheck no-run fail").unknown,
            ["nocheck", "no-run", "fail"]
        );
        assert!(
            parse_info("lua linenums=\"1\" showLineNumbers {.x}")
                .unknown
                .is_empty()
        );
        let plain = parse_info("Lua");
        assert_eq!(plain.lang, "lua");
        assert!(!plain.no_check && !plain.fails && plain.path.is_none());
    }

    #[test]
    fn error_markers_and_hidden_lines() {
        let md = "```lua\n--# local Data = require(script.Data)\nlocal a = Data.X --! error\nlocal b = 1 --!error: why\n--! error\nlocal s = \"--! error\"\n--#\n--#region\n```\n";
        let blocks = extract("a.md", md);
        let block = &blocks[0];
        assert_eq!(block.lines[0], "    local Data = require(script.Data)");
        assert_eq!(block.lines[5], "");
        assert_eq!(block.lines[6], "--#region");
        // A marker alone on its line or inside a string does not count.
        assert_eq!(
            block.expect_lines.iter().copied().collect::<Vec<_>>(),
            [3, 4]
        );
    }

    #[test]
    fn crlf_and_bom() {
        let md = "\u{feff}```lua\r\nlocal a = 1\r\n```\r\n";
        let blocks = extract("a.md", md);
        assert_eq!(blocks[0].lines, ["local a = 1"]);
    }
}
