//! Doc comments: reading `/** */` into a description and tags, and writing one back.

/// The parts of a `/** */` comment, line by line, without the comment marks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JsDoc {
    /// The text before the first tag.
    pub description: Vec<String>,
    /// Each tag with its lines, starting at its `@name` line.
    pub tags: Vec<Vec<String>>,
    /// Whether a blank line separates the description from the tags.
    pub gap: bool,
    /// Whether the comment is on one line.
    pub one_line: bool,
}

impl JsDoc {
    /// Reads a comment as written, `/**` to `*/`.
    pub fn parse(comment: &str) -> JsDoc {
        let inner = comment.strip_prefix("/**").unwrap_or(comment);
        let inner = inner.strip_suffix("*/").unwrap_or(inner);
        let one_line = !inner.contains('\n');
        let mut lines: Vec<String> = Vec::new();
        for (index, line) in inner.split('\n').enumerate() {
            let line = line.strip_suffix('\r').unwrap_or(line);
            let line = if index == 0 {
                line.trim()
            } else {
                let rest = line.trim_start();
                match rest.strip_prefix('*') {
                    Some(rest) => rest.strip_prefix([' ', '\t']).unwrap_or(rest).trim_end(),
                    None => rest.trim_end(),
                }
            };
            lines.push(line.to_owned());
        }
        while lines.first().is_some_and(|line| line.is_empty()) {
            lines.remove(0);
        }
        while lines.last().is_some_and(|line| line.is_empty()) {
            lines.pop();
        }
        let first_tag = lines.iter().position(|line| line.starts_with('@')).unwrap_or(lines.len());
        let mut description = lines[..first_tag].to_vec();
        let mut gap = false;
        while description.last().is_some_and(|line| line.is_empty()) {
            description.pop();
            gap = true;
        }
        let mut tags: Vec<Vec<String>> = Vec::new();
        for line in &lines[first_tag..] {
            match tags.last_mut() {
                Some(tag) if !line.starts_with('@') => tag.push(line.clone()),
                _ => tags.push(vec![line.clone()]),
            }
        }
        let gap = gap && !tags.is_empty();
        JsDoc { description, tags, gap, one_line }
    }

    /// The description on one line.
    pub fn text(&self) -> String {
        one_line(&self.description.join(" "))
    }

    /// The tags named `name` (`@deprecated`), each on one line.
    pub fn tag_texts(&self, name: &str) -> Vec<String> {
        self.tags.iter().filter(|tag| tag_name(tag) == name).map(|tag| one_line(&tag.join(" "))).collect()
    }
}

/// A tag's name, `@deprecated`.
pub fn tag_name(tag: &[String]) -> &str {
    let first = tag.first().map(String::as_str).unwrap_or_default();
    first.split_whitespace().next().unwrap_or_default()
}

/// `text` with its whitespace collapsed.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Lines longer than this are wrapped, counting a tab as four columns.
pub const WIDTH: usize = 100;

/// A comment holding `description` and then `tags`, starting at the comment's column.
/// Later lines are indented with `indent`. Text that fits on one line stays `/** text */` when
/// `one_line` allows it; a longer description is wrapped.
pub fn render(description: &str, tags: &[Vec<String>], gap: bool, indent: &str, newline: &str, one_line: bool) -> String {
    let columns = indent.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>();
    let fits = |line: &str| columns + line.chars().count() + 7 <= WIDTH;
    let described = description.trim();
    if one_line && !described.contains('\n') && (tags.is_empty() || described.is_empty()) {
        let only = if described.is_empty() { tags.first().filter(|tag| tag.len() == 1 && tags.len() == 1) } else { None };
        let line = match only {
            Some(tag) => Some(tag[0].as_str()),
            None if tags.is_empty() && !described.is_empty() => Some(described),
            None => None,
        };
        if let Some(line) = line.filter(|line| fits(line)) {
            return format!("/** {line} */");
        }
    }
    let mut lines: Vec<String> = Vec::new();
    for paragraph in described.lines() {
        lines.extend(wrap(paragraph, WIDTH.saturating_sub(columns + 3).max(40)));
    }
    if !lines.is_empty() && !tags.is_empty() && gap {
        lines.push(String::new());
    }
    lines.extend(tags.iter().flatten().cloned());
    if lines.is_empty() {
        return "/** */".to_owned();
    }
    let mut out = String::from("/**");
    for line in lines {
        out.push_str(newline);
        out.push_str(indent);
        if line.is_empty() {
            out.push_str(" *");
        } else {
            out.push_str(" * ");
            out.push_str(&line);
        }
    }
    out.push_str(newline);
    out.push_str(indent);
    out.push_str(" */");
    out
}

/// `text` in lines of at most `width` characters, broken at spaces outside code spans.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match words.last_mut() {
            Some(last) if last.matches('`').count() % 2 == 1 => {
                last.push(' ');
                last.push_str(word);
            }
            _ => words.push(word.to_owned()),
        }
    }
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in &words {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_one_line_comments() {
        let doc = JsDoc::parse("/** Saves the profile. */");
        assert_eq!(doc.description, ["Saves the profile."]);
        assert!(doc.tags.is_empty() && doc.one_line);
        let doc = JsDoc::parse("/** @deprecated Use `Save`. */");
        assert!(doc.description.is_empty());
        assert_eq!(doc.tag_texts("@deprecated"), ["@deprecated Use `Save`."]);
    }

    #[test]
    fn reads_multi_line_comments_with_tags() {
        let doc = JsDoc::parse("/**\r\n     * Saves the\r\n     * profile.\r\n     *\r\n     * @example\r\n     *     Save()\r\n     * @see Load\r\n     */");
        assert_eq!(doc.description, ["Saves the", "profile."]);
        assert_eq!(doc.text(), "Saves the profile.");
        assert!(doc.gap && !doc.one_line);
        assert_eq!(doc.tags, [vec!["@example".to_owned(), "    Save()".to_owned()], vec!["@see Load".to_owned()]]);
        assert_eq!(tag_name(&doc.tags[1]), "@see");
    }

    #[test]
    fn writes_one_line_and_multi_line_comments() {
        assert_eq!(render("Saves.", &[], false, "    ", "\n", true), "/** Saves. */");
        let tags = [vec!["@example".to_owned(), "    Save()".to_owned()]];
        assert_eq!(
            render("Saves.", &tags, true, "\t", "\r\n", true),
            "/**\r\n\t * Saves.\r\n\t *\r\n\t * @example\r\n\t *     Save()\r\n\t */"
        );
        assert_eq!(render("Saves.", &[], false, "  ", "\n", false), "/**\n   * Saves.\n   */");
        let deprecated = [vec!["@deprecated Use `Load`.".to_owned()]];
        assert_eq!(render("", &deprecated, false, "", "\n", true), "/** @deprecated Use `Load`. */");
        assert_eq!(render("Saves.", &deprecated, false, "", "\n", true), "/**\n * Saves.\n * @deprecated Use `Load`.\n */");
    }

    #[test]
    fn wraps_long_text() {
        let text = "word ".repeat(30);
        let comment = render(&text, &[], false, "\t", "\n", true);
        assert!(comment.starts_with("/**\n\t * word word"), "{comment}");
        assert!(comment.lines().all(|line| line.replace('\t', "    ").len() <= WIDTH), "{comment}");
        assert_eq!(JsDoc::parse(&comment).text(), text.trim());
    }
}
