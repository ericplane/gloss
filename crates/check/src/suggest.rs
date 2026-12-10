//! "Did you mean" suggestions.

use std::fmt;

/// Suggests the candidate `name` most likely meant: a different spelling, else a near typo.
/// `None` when `name` is itself a candidate or nothing is close.
pub fn suggest<I, S>(name: &str, candidates: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let wanted = normalize(name);
    if wanted.is_empty() {
        return None;
    }
    let mut best: Option<(Match, String)> = None;
    for candidate in candidates {
        let candidate = candidate.as_ref();
        if candidate == name {
            return None;
        }
        let Some(found) = score(name, &wanted, candidate) else {
            continue;
        };
        let better = match &best {
            None => true,
            Some((score, best_name)) => (found, candidate) < (*score, best_name.as_str()),
        };
        if better {
            best = Some((found, candidate.to_owned()));
        }
    }
    best.map(|(_, candidate)| candidate)
}

/// How well a candidate matches; smaller is better.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Match {
    /// 0 for a spelling difference only, 1 for a typo.
    tier: u8,
    distance: usize,
}

fn score(name: &str, wanted: &str, candidate: &str) -> Option<Match> {
    let have = normalize(candidate);
    if have.is_empty() {
        return None;
    }
    if have == wanted {
        return Some(Match {
            tier: 0,
            distance: strsim::osa_distance(name, candidate),
        });
    }
    let (a, b) = match (split_member(wanted), split_member(&have)) {
        (Some((class_a, member_a)), Some((class_b, member_b))) if class_a == class_b => {
            (member_a, member_b)
        }
        _ => (wanted, have.as_str()),
    };
    let typed = a.chars().count();
    if typed < 3 {
        return None;
    }
    let distance = strsim::osa_distance(a, b);
    let longer = typed.max(b.chars().count());
    (distance <= allowed_edits(longer)).then_some(Match { tier: 1, distance })
}

/// Lowercases and folds the separators that are easy to mix up.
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

/// Splits `class.member` at the last `.`; `None` for unqualified names.
fn split_member(name: &str) -> Option<(&str, &str)> {
    name.rsplit_once('.')
        .filter(|(class, member)| !class.is_empty() && !member.is_empty())
}

/// How many edits two names may differ by, when the longer has `len` characters.
fn allowed_edits(len: usize) -> usize {
    ((len + 1) / 4).max(1)
}

/// A name that is not a known level, rule, example mode or output format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseNameError {
    /// What was being parsed: `"level"`, `"rule"`, `"example mode"` or `"output format"`.
    pub kind: &'static str,
    /// The text that did not parse.
    pub name: String,
    /// Every accepted name.
    pub expected: &'static [&'static str],
    /// The accepted name that `name` most likely meant, if any is close.
    pub suggestion: Option<String>,
}

impl ParseNameError {
    /// An error whose suggestion comes from [`suggest`] over `expected`.
    pub(crate) fn new(kind: &'static str, name: &str, expected: &'static [&'static str]) -> Self {
        ParseNameError {
            kind,
            name: name.to_owned(),
            expected,
            suggestion: suggest(name, expected),
        }
    }
}

impl fmt::Display for ParseNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown {} `{}`", self.kind, self.name)?;
        match &self.suggestion {
            Some(suggestion) => write!(f, "; did you mean `{suggestion}`?"),
            None => write!(f, "; expected {}", list(self.expected, "or")),
        }
    }
}

impl std::error::Error for ParseNameError {}

/// Formats names as `` `a`, `b` or `c` ``.
pub(crate) fn list(names: &[&str], conjunction: &str) -> String {
    let quoted: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    match quoted.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} {conjunction} {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: [&str; 6] = [
        "missing-docs",
        "param-mismatch",
        "orphan-doc",
        "broken-link",
        "example",
        "deny_warnings",
    ];

    #[test]
    fn case_differences_are_found() {
        assert_eq!(
            suggest("Missing-Docs", RULES).as_deref(),
            Some("missing-docs")
        );
        assert_eq!(
            suggest("server.getmyrank", ["Server.GetMyRank"]).as_deref(),
            Some("Server.GetMyRank")
        );
    }

    #[test]
    fn dot_and_colon_are_interchangeable() {
        let members = ["Signal:Connect", "Signal:Fire", "Signal.new"];
        assert_eq!(
            suggest("Signal.Connect", members).as_deref(),
            Some("Signal:Connect")
        );
        assert_eq!(
            suggest("Signal:new", members).as_deref(),
            Some("Signal.new")
        );
    }

    #[test]
    fn spelling_matches_prefer_the_closest_raw_form() {
        // Both normalise to `signal.connect`.
        let members = ["Signal:Connect", "signal.connect"];
        assert_eq!(
            suggest("Signal.Connect", members).as_deref(),
            Some("Signal:Connect")
        );
        assert_eq!(
            suggest("signal:connect", members).as_deref(),
            Some("signal.connect")
        );
    }

    #[test]
    fn underscore_and_hyphen_are_interchangeable() {
        assert_eq!(
            suggest("missing_docs", RULES).as_deref(),
            Some("missing-docs")
        );
        assert_eq!(
            suggest("deny-warnings", RULES).as_deref(),
            Some("deny_warnings")
        );
    }

    #[test]
    fn near_miss_typos_are_found() {
        assert_eq!(
            suggest("misisng-docs", RULES).as_deref(),
            Some("missing-docs")
        );
        assert_eq!(
            suggest("missing-doc", RULES).as_deref(),
            Some("missing-docs")
        );
        assert_eq!(suggest("orphan-docs", RULES).as_deref(), Some("orphan-doc"));
        assert_eq!(suggest("examples", RULES).as_deref(), Some("example"));
        assert_eq!(suggest("brokn-link", RULES).as_deref(), Some("broken-link"));
    }

    #[test]
    fn opposite_prefixes_are_not_typos() {
        assert_eq!(suggest("Signal.Disconnect", ["Signal:Connect"]), None);
        assert_eq!(suggest("Signal.Connect", ["Signal:Disconnect"]), None);
        assert_eq!(suggest("Lock", ["Unlock"]), None);
        assert_eq!(suggest("Enable", ["Disable"]), None);
    }

    #[test]
    fn allowance_grows_with_the_longer_name() {
        assert_eq!((3..=6).map(allowed_edits).collect::<Vec<_>>(), [1, 1, 1, 1]);
        assert_eq!(
            (7..=10).map(allowed_edits).collect::<Vec<_>>(),
            [2, 2, 2, 2]
        );
        assert_eq!(allowed_edits(14), 3);
        assert_eq!(
            suggest("Server.GetKey", ["Server.GetMyKey"]).as_deref(),
            Some("Server.GetMyKey")
        );
    }

    #[test]
    fn typo_in_the_class_name_is_found() {
        let members = ["Server.GetMyRank", "Client.GetMyRank"];
        assert_eq!(
            suggest("Sever.GetMyRank", members).as_deref(),
            Some("Server.GetMyRank")
        );
    }

    #[test]
    fn unrelated_names_are_not_suggested() {
        assert_eq!(suggest("foo", ["bar", "baz"]), None);
        assert_eq!(suggest("coverage", RULES), None);
        assert_eq!(suggest("Server.Start", ["Server.Stop"]), None);
        assert_eq!(suggest("Client.Start", ["Server.Start"]), None);
        assert_eq!(suggest("Signal:On", ["Signal:Once"]), None);
    }

    #[test]
    fn short_names_need_more_than_a_typo() {
        assert_eq!(suggest("x", ["y"]), None);
        assert_eq!(suggest("ab", ["ba"]), None);
        assert_eq!(suggest("X", ["x"]).as_deref(), Some("x"));
        assert_eq!(suggest("fop", ["foo"]).as_deref(), Some("foo"));
    }

    #[test]
    fn exact_match_needs_no_suggestion() {
        assert_eq!(suggest("missing-docs", RULES), None);
    }

    #[test]
    fn empty_inputs_give_nothing() {
        assert_eq!(suggest("", RULES), None);
        assert_eq!(suggest("   ", RULES), None);
        assert_eq!(suggest("missing-docs", [] as [&str; 0]), None);
        assert_eq!(suggest("missing-docs", [""]), None);
    }

    #[test]
    fn the_closest_candidate_wins_regardless_of_order() {
        let forward = ["warm", "warn"];
        let backward = ["warn", "warm"];
        assert_eq!(suggest("wrn", forward).as_deref(), Some("warn"));
        assert_eq!(suggest("wrn", backward).as_deref(), Some("warn"));
        // Equal distance: alphabetical order decides.
        assert_eq!(suggest("abcx", ["abcz", "abcy"]).as_deref(), Some("abcy"));
        assert_eq!(suggest("abcx", ["abcy", "abcz"]).as_deref(), Some("abcy"));
    }

    #[test]
    fn non_ascii_names_do_not_panic() {
        assert_eq!(suggest("Größe", ["größe"]).as_deref(), Some("größe"));
        assert_eq!(suggest("日本語", ["日本"]).as_deref(), Some("日本"));
        assert_eq!(suggest("日本語", ["中文"]), None);
    }

    #[test]
    fn lists_read_naturally() {
        assert_eq!(list(&[], "or"), "");
        assert_eq!(list(&["a"], "or"), "`a`");
        assert_eq!(list(&["a", "b"], "and"), "`a` and `b`");
        assert_eq!(list(&["a", "b", "c"], "or"), "`a`, `b` or `c`");
    }
}
