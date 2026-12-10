//! Path patterns for the `ignore` list.

use std::fmt;
use std::iter::Peekable;
use std::str::Chars;

use crate::diagnostic::normalize_path;

/// A `.gitignore`-style pattern from the `ignore` list in `[check]`, matched against paths
/// relative to the project root. Negation and braces are rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glob {
    pattern: String,
    segments: Vec<Segment>,
    /// The pattern is a single name with no `/`, so it matches at any depth.
    any_depth: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    /// `**`: zero or more directories.
    AnyDirs,
    /// One path segment.
    Name(Vec<Token>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Char(char),
    /// `?`
    AnyChar,
    /// `*`
    Star,
    /// `[...]`
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

/// A pattern in `ignore` that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobError {
    /// The pattern as written.
    pub pattern: String,
    /// What is wrong with it.
    pub reason: String,
}

impl fmt::Display for GlobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid pattern {:?}: {}", self.pattern, self.reason)
    }
}

impl std::error::Error for GlobError {}

impl Glob {
    /// Compiles a pattern; the error explains an empty, malformed or unsupported one.
    pub fn new(pattern: &str) -> Result<Glob, GlobError> {
        let fail = |reason: String| GlobError {
            pattern: pattern.to_owned(),
            reason,
        };
        let text = pattern.trim().replace('\\', "/");
        if text.starts_with('!') {
            return Err(fail(
                "negated patterns (`!`) are not supported; list only the paths to ignore".into(),
            ));
        }
        if text.contains(['{', '}']) {
            return Err(fail(
                "braces (`{a,b}`) are not supported; write one pattern per alternative".into(),
            ));
        }
        let anchored = text.starts_with('/') || text.starts_with("./");
        let mut body = text.as_str();
        loop {
            if let Some(rest) = body.strip_prefix("./") {
                body = rest;
            } else if let Some(rest) = body.strip_prefix('/') {
                body = rest;
            } else {
                break;
            }
        }
        let body = body.trim_end_matches('/');
        if body.is_empty() {
            return Err(fail("the pattern is empty".into()));
        }
        let segments = body
            .split('/')
            .filter(|segment| !segment.is_empty() && *segment != ".")
            .map(parse_segment)
            .collect::<Result<Vec<_>, _>>()
            .map_err(fail)?;
        Ok(Glob {
            pattern: pattern.to_owned(),
            any_depth: !anchored && !body.contains('/'),
            segments,
        })
    }

    /// The pattern as written.
    pub fn as_str(&self) -> &str {
        &self.pattern
    }

    /// Whether `path`, relative to the project root, matches or lies in a directory that does.
    pub fn matches(&self, path: &str) -> bool {
        let path = normalize_path(path);
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        if parts.is_empty() {
            return false;
        }
        if self.any_depth {
            return match self.segments.as_slice() {
                [Segment::Name(tokens)] => parts.iter().any(|part| match_name(tokens, part)),
                _ => true, // a lone `**`
            };
        }
        (1..=parts.len()).any(|len| match_segments(&self.segments, &parts[..len]))
    }
}

impl fmt::Display for Glob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&self.pattern)
    }
}

fn parse_segment(segment: &str) -> Result<Segment, String> {
    if segment == "**" {
        return Ok(Segment::AnyDirs);
    }
    let mut tokens = Vec::new();
    let mut chars = segment.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            // `**` inside a segment, as in `a**b`, means the same as `*`.
            '*' if tokens.last() == Some(&Token::Star) => {}
            '*' => tokens.push(Token::Star),
            '?' => tokens.push(Token::AnyChar),
            '[' => tokens.push(parse_class(&mut chars)?),
            c => tokens.push(Token::Char(c)),
        }
    }
    Ok(Segment::Name(tokens))
}

/// Parses a character class after its opening `[`.
fn parse_class(chars: &mut Peekable<Chars<'_>>) -> Result<Token, String> {
    let negated = matches!(chars.peek(), Some('!' | '^'));
    if negated {
        chars.next();
    }
    let mut ranges = Vec::new();
    let mut first = true;
    loop {
        let Some(c) = chars.next() else {
            return Err("`[` is not closed by a matching `]`".into());
        };
        // `]` right after the opening `[` is a literal, as in `[]]`.
        if c == ']' && !first {
            break;
        }
        first = false;
        let mut ahead = chars.clone();
        if ahead.next() == Some('-')
            && let Some(&end) = ahead.peek()
            && end != ']'
        {
            chars.next();
            chars.next();
            if end < c {
                return Err(format!("the range `{c}-{end}` is backwards"));
            }
            ranges.push((c, end));
        } else {
            ranges.push((c, c));
        }
    }
    Ok(Token::Class { negated, ranges })
}

fn match_segments(pattern: &[Segment], parts: &[&str]) -> bool {
    match pattern.split_first() {
        None => parts.is_empty(),
        Some((Segment::AnyDirs, rest)) => {
            (0..=parts.len()).any(|skip| match_segments(rest, &parts[skip..]))
        }
        Some((Segment::Name(tokens), rest)) => parts
            .split_first()
            .is_some_and(|(part, others)| match_name(tokens, part) && match_segments(rest, others)),
    }
}

/// Matches one path segment, backtracking only to the most recent `*`.
fn match_name(tokens: &[Token], name: &str) -> bool {
    let chars: Vec<char> = name.chars().collect();
    let (mut t, mut c) = (0, 0);
    let mut last_star: Option<(usize, usize)> = None;
    while c < chars.len() {
        match tokens.get(t) {
            Some(Token::Star) => {
                last_star = Some((t + 1, c));
                t += 1;
                continue;
            }
            Some(token) if token.matches(chars[c]) => {
                t += 1;
                c += 1;
                continue;
            }
            _ => {}
        }
        match last_star {
            // Let the last `*` swallow one more character and retry.
            Some((after_star, from)) => {
                t = after_star;
                c = from + 1;
                last_star = Some((after_star, from + 1));
            }
            None => return false,
        }
    }
    tokens[t..].iter().all(|token| *token == Token::Star)
}

impl Token {
    fn matches(&self, c: char) -> bool {
        match self {
            Token::Char(expected) => *expected == c,
            Token::AnyChar => true,
            Token::Star => false,
            Token::Class { negated, ranges } => {
                ranges.iter().any(|&(low, high)| low <= c && c <= high) != *negated
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glob(pattern: &str) -> Glob {
        Glob::new(pattern).unwrap()
    }

    #[test]
    fn a_name_without_a_slash_matches_at_any_depth() {
        let specs = glob("*.spec.luau");
        assert!(specs.matches("Rank.spec.luau"));
        assert!(specs.matches("src/server/Rank.spec.luau"));
        assert!(!specs.matches("src/server/Rank.luau"));
        let packages = glob("Packages");
        assert!(packages.matches("Packages/signal.luau"));
        assert!(packages.matches("lib/Packages/signal/init.luau"));
        assert!(!packages.matches("lib/MyPackages/init.luau"));
    }

    #[test]
    fn a_leading_slash_anchors_to_the_root() {
        let root = glob("/Packages");
        assert!(root.matches("Packages/signal.luau"));
        assert!(!root.matches("lib/Packages/signal.luau"));
        assert!(glob("./Packages").matches("Packages/x.luau"));
        assert!(!glob("./Packages").matches("lib/Packages/x.luau"));
    }

    #[test]
    fn a_directory_pattern_covers_its_contents() {
        for pattern in ["src/vendor", "src/vendor/", "src/vendor/**", "./src/vendor"] {
            let g = glob(pattern);
            assert!(g.matches("src/vendor/a.luau"), "{pattern}");
            assert!(g.matches("src/vendor/deep/b.luau"), "{pattern}");
            assert!(!g.matches("src/vendored/a.luau"), "{pattern}");
            assert!(!g.matches("lib/src/vendor/a.luau"), "{pattern}");
        }
    }

    #[test]
    fn star_stays_within_a_segment() {
        let g = glob("src/*.luau");
        assert!(g.matches("src/init.luau"));
        assert!(!g.matches("src/server/init.luau"));
        assert!(glob("src/*/init.luau").matches("src/server/init.luau"));
        assert!(
            glob("src/a**b.luau").matches("src/a-x-b.luau"),
            "`**` inside a segment is `*`"
        );
    }

    #[test]
    fn double_star_spans_directories() {
        let g = glob("**/*.spec.luau");
        assert!(g.matches("a.spec.luau"));
        assert!(g.matches("src/a/b/c.spec.luau"));
        let middle = glob("src/**/test");
        assert!(middle.matches("src/test/x.luau"));
        assert!(middle.matches("src/a/b/test/x.luau"));
        assert!(!middle.matches("src/a/b/tests/x.luau"));
        assert!(glob("**").matches("anything/at/all.luau"));
    }

    #[test]
    fn question_mark_and_classes() {
        assert!(glob("src/v?.luau").matches("src/v2.luau"));
        assert!(!glob("src/v?.luau").matches("src/v10.luau"));
        assert!(glob("src/[abc].luau").matches("src/b.luau"));
        assert!(!glob("src/[abc].luau").matches("src/d.luau"));
        assert!(glob("src/v[0-9].luau").matches("src/v7.luau"));
        assert!(glob("src/[!a-z]*.luau").matches("src/Server.luau"));
        assert!(!glob("src/[^a-z]*.luau").matches("src/server.luau"));
        assert!(
            glob("src/[]]x").matches("src/]x"),
            "`]` first in a class is literal"
        );
        assert!(
            glob("src/[a-]x").matches("src/-x"),
            "trailing `-` is literal"
        );
    }

    #[test]
    fn backslashes_and_dot_prefixes_are_normalised() {
        let g = glob("src\\vendor\\**");
        assert!(g.matches("src/vendor/a.luau"));
        assert!(g.matches("src\\vendor\\a.luau"));
        assert!(g.matches("./src/vendor/a.luau"));
    }

    #[test]
    fn matching_is_case_sensitive_and_needs_a_path() {
        assert!(!glob("vendor").matches("Vendor/a.luau"));
        assert!(!glob("vendor").matches(""));
    }

    #[test]
    fn stars_backtrack_correctly() {
        assert!(glob("*a*b*c").matches("xxaxxbxxc"));
        assert!(!glob("*a*b*c").matches("xxaxxcxxb"));
        assert!(glob("a*").matches("a"));
        assert!(glob("*.luau").matches(".luau"));
        assert!(!glob("a*b").matches("acbx"));
    }

    #[test]
    fn unusable_patterns_are_explained() {
        let reason = |p: &str| Glob::new(p).unwrap_err().reason;
        assert_eq!(reason(""), "the pattern is empty");
        assert_eq!(reason("/"), "the pattern is empty");
        assert_eq!(reason("src/[abc"), "`[` is not closed by a matching `]`");
        assert_eq!(reason("src/[z-a]"), "the range `z-a` is backwards");
        assert!(reason("!src/keep.luau").contains("not supported"));
        assert!(reason("**/*.{spec,test}.luau").contains("one pattern per alternative"));
        assert_eq!(
            Glob::new("src/[abc").unwrap_err().to_string(),
            "invalid pattern \"src/[abc\": `[` is not closed by a matching `]`"
        );
    }
}
