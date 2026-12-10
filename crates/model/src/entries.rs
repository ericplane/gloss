//! Docs-folder entry helpers: summary-line checks, symbol splitting and suggestions.

use gloss_doc::{DocBlock, TagKind};

use crate::build::SUMMARY_LINES;

/// Whether a source doc comment is only a summary line, which merges with an entry: at most
/// one paragraph, on at most [`SUMMARY_LINES`] lines, and no tags but placement tags.
pub(crate) fn is_summary_line(block: &DocBlock) -> bool {
    let prose = block.description.trim();
    let all_summary = prose.split_whitespace().collect::<Vec<_>>().join(" ") == block.summary();
    prose.lines().count() <= SUMMARY_LINES
        && all_summary
        && block.tags.iter().all(|tag| is_placement(&tag.kind))
}

/// `@within`, and the kind tags that name an item: what places a comment, not what it says.
pub(crate) fn is_placement(kind: &TagKind) -> bool {
    matches!(
        kind,
        TagKind::Within(_)
            | TagKind::Class(_)
            | TagKind::Function(_)
            | TagKind::Method(_)
            | TagKind::Prop { .. }
            | TagKind::Type { .. }
            | TagKind::Interface(_)
    )
}

/// An entry heading's symbol taken apart, for declaring an item by hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Symbol<'s> {
    /// What comes before the last `.` or `:`: the container's ID or path.
    pub container: Option<&'s str>,
    /// The last segment.
    pub name: &'s str,
}

/// Splits a symbol at its last `.` or `:`, without backticks, a `type ` prefix or a `()` suffix.
pub(crate) fn split_symbol(symbol: &str) -> Symbol<'_> {
    let text = symbol.trim().trim_matches('`').trim();
    let text = text.strip_prefix("type ").map_or(text, str::trim);
    let text = text.strip_suffix("()").unwrap_or(text);
    match text.rfind(['.', ':']) {
        Some(at) => Symbol { container: Some(&text[..at]), name: &text[at + 1..] },
        None => Symbol { container: None, name: text },
    }
}

/// The ID an entry's symbol most likely meant among `candidates`, or `None` if none is close.
/// Mirrors `gloss_check::suggest`, which this crate cannot depend on.
pub(crate) fn suggest<'c>(symbol: &str, candidates: impl IntoIterator<Item = &'c str>) -> Option<&'c str> {
    let name = plain(symbol);
    let wanted = normalize(name);
    if wanted.is_empty() {
        return None;
    }
    let mut best: Option<((u8, usize), &'c str)> = None;
    for candidate in candidates {
        if candidate == symbol {
            return None;
        }
        let Some(found) = score(name, &wanted, plain(candidate)) else { continue };
        if best.is_none_or(|(score, best)| (found, candidate) < (score, best)) {
            best = Some((found, candidate));
        }
    }
    best.map(|(_, candidate)| candidate)
}

fn plain(id: &str) -> &str {
    let id = id.trim();
    id.strip_prefix("type ").map_or(id, str::trim)
}

/// `(tier, distance)`: tier 0 for a spelling difference only, 1 for a typo.
fn score(name: &str, wanted: &str, candidate: &str) -> Option<(u8, usize)> {
    let have = normalize(candidate);
    if have.is_empty() {
        return None;
    }
    if have == wanted {
        return Some((0, distance(name, candidate)));
    }
    let (a, b) = match (split_member(wanted), split_member(&have)) {
        (Some((class_a, member_a)), Some((class_b, member_b))) if class_a == class_b => (member_a, member_b),
        _ => (wanted, have.as_str()),
    };
    let typed = a.chars().count();
    if typed < 3 {
        return None;
    }
    let edits = distance(a, b);
    let longer = typed.max(b.chars().count());
    (edits <= ((longer + 1) / 4).max(1)).then_some((1, edits))
}

fn normalize(name: &str) -> String {
    name.trim()
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            ':' => '.',
            '_' => '-',
            c => c,
        })
        .collect()
}

fn split_member(name: &str) -> Option<(&str, &str)> {
    name.rsplit_once('.').filter(|(class, member)| !class.is_empty() && !member.is_empty())
}

/// Optimal string alignment distance: inserts, deletes, substitutions and adjacent swaps.
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in rows[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (rows[i - 1][j] + 1).min(rows[i][j - 1] + 1).min(rows[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    use super::{Symbol, distance, is_summary_line, split_symbol, suggest};

    #[test]
    fn suggestions_follow_the_check_crate() {
        let ids = ["Server.GetMyRank", "Server.Start", "Signal:Connect", "type Server.Options", "Server"];
        assert_eq!(suggest("Server.GetRank", ids), Some("Server.GetMyRank"));
        assert_eq!(suggest("Signal.connect", ids), Some("Signal:Connect"));
        assert_eq!(suggest("Server.Stop", ids), None);
        assert_eq!(suggest("type Server.Option", ids), Some("type Server.Options"));
        assert_eq!(suggest("Server.Optoins", ids), Some("type Server.Options"));
        assert_eq!(suggest("Server", ids), None);
        assert_eq!(suggest("x", ids), None);
        assert_eq!(distance("ab", "ba"), 1);
        assert_eq!(distance("GetRank", "GetMyRank"), 2);
    }

    #[test]
    fn symbols_split_at_the_last_separator() {
        assert_eq!(split_symbol("Server.Ping"), Symbol { container: Some("Server"), name: "Ping" });
        assert_eq!(split_symbol("Signal:Fire()"), Symbol { container: Some("Signal"), name: "Fire" });
        assert_eq!(split_symbol("type Server.Options"), Symbol { container: Some("Server"), name: "Options" });
        assert_eq!(split_symbol("Net.Server.Exchange.Go"), Symbol { container: Some("Net.Server.Exchange"), name: "Go" });
        assert_eq!(split_symbol("Options"), Symbol { container: None, name: "Options" });
    }

    #[test]
    fn summary_lines() {
        let block = |text: &str| gloss_doc::parse_entry(text, 1);
        assert!(is_summary_line(&block("One line.")));
        assert!(is_summary_line(&block("One line.\n@within Server")));
        assert!(is_summary_line(&block("@within Server")));
        assert!(is_summary_line(&block("")));
        // One paragraph, wrapped.
        assert!(is_summary_line(&block("One sentence that is long\nenough to need two lines.")));
        assert!(is_summary_line(&block("One.\nTwo.\nThree.")));
        assert!(!is_summary_line(&block("One.\nTwo.\nThree.\nFour.")), "more lines than a summary");
        assert!(!is_summary_line(&block("One.\n\nTwo.")), "two paragraphs");
        assert!(!is_summary_line(&block("Steps:\n- one")), "a list is not summary");
        assert!(!is_summary_line(&block("One line.\n@yields")));
        assert!(!is_summary_line(&block("@tag Lifecycle")));
    }
}
