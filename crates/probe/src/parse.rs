//! Reading luau-lsp's output: the type in a `never` error, the types in the `--annotate`
//! reprint, and what other errors mean.

use std::collections::HashMap;

/// How the new solver words the error of `local _p: never = expr`.
const UNREACHABLE: &str = "Expected this to be unreachable, but got";

/// The type in the message of a `local _p: never = expr` error.
pub(crate) fn never_type(message: &str) -> Option<&str> {
    let rest = message.trim_start().strip_prefix(UNREACHABLE)?.trim_start();
    let body = rest.strip_prefix('\'')?;
    // A union's explanation follows the type after `'; `, so the type ends there.
    for end in ["'; this is because", "'; "] {
        if let Some(at) = body.find(end) {
            return Some(&body[..at]);
        }
    }
    let body = body.trim_end();
    if let Some(ty) = body.strip_suffix("';") {
        return Some(ty);
    }
    body.rfind('\'').map(|at| &body[..at])
}

/// The type of each `local _qN:<type>=<expression>` line in the `--annotate` reprint, by `N`.
pub(crate) fn annotated_types(stdout: &str) -> HashMap<usize, String> {
    let mut out = HashMap::new();
    for line in stdout.lines() {
        let Some(rest) = line.trim_end_matches('\r').strip_prefix("local _q") else {
            continue;
        };
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        let Ok(index) = rest[..digits].parse::<usize>() else {
            continue;
        };
        let Some(typed) = rest[digits..].strip_prefix(':') else {
            continue;
        };
        if let Some(end) = annotation_end(typed) {
            out.insert(index, typed[..end].to_owned());
        }
    }
    out
}

/// The byte offset of the `=` that ends an annotation, outside brackets and strings.
fn annotation_end(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' | b'"' => {
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'-' if bytes.get(i + 1) == Some(&b'>') => i += 1,
            b'(' | b'{' | b'[' | b'<' => depth += 1,
            b')' | b'}' | b']' | b'>' => depth -= 1,
            b'=' if depth <= 0 => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Whether an error means the member is not on the type.
pub(crate) fn is_missing(message: &str) -> bool {
    const MISSING: [&str; 6] = [
        "not found in",
        "does not have key",
        "Cannot index",
        "cannot be indexed",
        "Expected type table, got",
        "attempt to index",
    ];
    MISSING.iter().any(|pattern| message.contains(pattern))
        || (message.starts_with("Key '") && message.contains("not found"))
}

/// The help for an error that is the config's fault, not the API's.
pub(crate) fn setup_hint(message: &str) -> Option<String> {
    let name = message
        .strip_prefix("Unknown global '")?
        .split('\'')
        .next()?;
    Some(format!(
        "the [probe] prelude does not define `{name}`; add a line such as `local {name} = ...`"
    ))
}

/// Whether type text is a function type, optional or overloaded ones included.
pub(crate) fn is_function_type(ty: &str) -> bool {
    let ty = ty.trim();
    // In `t1 where t1 = ...`, the definition of the head name says what the type is.
    let ty = match top_level_find(ty, " where ") {
        Some(at) => {
            let head = ty[..at].trim();
            let definition = split_top_level(&ty[at + " where ".len()..], ';')
                .into_iter()
                .find_map(|definition| {
                    let (name, body) = definition.split_once('=')?;
                    (name.trim() == head).then(|| body.trim())
                });
            match definition {
                Some(body) => return is_function_type(body),
                None => head,
            }
        }
        None => ty,
    };
    let parts = split_top_level(ty, '&');
    if parts.len() > 1 {
        return parts.iter().all(|part| is_function_type(part));
    }
    let ty = ty.strip_suffix('?').map(str::trim).unwrap_or(ty);
    // A parenthesized type: `((A) -> R)`.
    if let Some(close) = matching(ty, 0)
        && close == ty.len() - 1
        && ty.starts_with('(')
        && !is_function_shape(ty)
    {
        return is_function_type(&ty[1..close]);
    }
    is_function_shape(ty)
}

/// `(params) -> returns`, optionally after generics.
fn is_function_shape(ty: &str) -> bool {
    let mut rest = ty.trim_start();
    if rest.starts_with('<') {
        let Some(close) = matching(rest, 0) else {
            return false;
        };
        rest = rest[close + 1..].trim_start();
    }
    if !rest.starts_with('(') {
        return false;
    }
    let Some(close) = matching(rest, 0) else {
        return false;
    };
    rest[close + 1..].trim_start().starts_with("->")
}

/// The index of the bracket closing the one at `open`, skipping strings and `->`.
fn matching(text: &str, open: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'-' if bytes.get(i + 1) == Some(&b'>') => i += 1,
            b'(' | b'{' | b'[' | b'<' => depth += 1,
            b')' | b'}' | b']' | b'>' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The parts of `text` between top-level `separator`s.
fn split_top_level(text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth = 0i32;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'-' if bytes.get(i + 1) == Some(&b'>') => i += 1,
            b'(' | b'{' | b'[' | b'<' => depth += 1,
            b')' | b'}' | b']' | b'>' => depth -= 1,
            c if depth == 0 && c == separator as u8 => {
                parts.push(text[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    parts.push(text[start..].trim());
    parts
}

/// The first top-level occurrence of `needle`.
fn top_level_find(text: &str, needle: &str) -> Option<usize> {
    let mut depth = 0i32;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'-' if bytes.get(i + 1) == Some(&b'>') => i += 1,
            b'(' | b'{' | b'[' | b'<' => depth += 1,
            b')' | b'}' | b']' | b'>' => depth -= 1,
            _ if depth == 0 && text[i..].starts_with(needle) => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Whether type text declares a first parameter named `self`: `(self: T, x: number) -> ()`.
pub(crate) fn takes_self(ty: &str) -> bool {
    let mut rest = ty.trim_start();
    if rest.starts_with('<')
        && let Some(close) = matching(rest, 0)
    {
        rest = rest[close + 1..].trim_start();
    }
    let Some(params) = rest.strip_prefix('(') else {
        return false;
    };
    let params = params.trim_start();
    params
        .strip_prefix("self")
        .is_some_and(|after| after.trim_start().starts_with([':', ',', ')']))
}

/// Whether a check line's error says the types do not fit, not that it could not be checked.
pub(crate) fn is_mismatch(message: &str) -> bool {
    (message.starts_with("Expected this to be") || message.contains("could not be converted into"))
        && !message.contains("reduced form")
}

/// Why a check line could not be checked, from its error.
pub(crate) fn not_checked(message: &str) -> String {
    if message.contains("reduced form") {
        "the type checker could not reduce the generic types to compare them".to_owned()
    } else {
        cut(message)
    }
}

/// The reasons after a mismatch's two types, joined with `; `; the whole message if none.
pub(crate) fn explanation(message: &str) -> String {
    let message = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let rest = but_got(&message).and_then(|(at, got)| {
        let after = &message[at + got.len()..];
        after.find("'; ").map(|end| after[end + 3..].trim())
    });
    let Some(rest) = rest.filter(|rest| !rest.is_empty()) else {
        return message.trim().to_owned();
    };
    let rest = rest.strip_prefix("this is because").unwrap_or(rest);
    rest.split(" * ")
        .map(|reason| reason.trim().trim_start_matches('*').trim())
        .filter(|reason| !reason.is_empty())
        .collect::<Vec<_>>()
        .join("; ")
}

/// The part of a function type an explanation is first about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// The nth parameter, from 1.
    Param(usize),
    /// The return type.
    Return,
}

/// What the first reason of an [`explanation`] is about: a parameter or the return type.
pub(crate) fn part(explanation: &str) -> Option<Part> {
    let first = explanation.split("; ").next()?;
    let subject = first.strip_prefix("Expected the ")?;
    let subject = subject.split(" to be").next()?;
    let digits = subject.chars().take_while(char::is_ascii_digit).count();
    if digits > 0
        && subject[digits..]
            .trim_start_matches(char::is_alphabetic)
            .starts_with(" parameter")
    {
        return subject[..digits].parse().ok().map(Part::Param);
    }
    subject.contains("return type").then_some(Part::Return)
}

/// Types longer than this many characters are cut in notes.
const LONG_TYPE: usize = 120;

/// Where a mismatch's two quoted types meet (`' but got '` or `', but got '`), and the text.
fn but_got(message: &str) -> Option<(usize, &'static str)> {
    ["' but got '", "', but got '"]
        .into_iter()
        .filter_map(|got| Some((message.find(got)?, got)))
        .min()
}

/// An error message with whitespace collapsed and long quoted or backticked types cut.
pub(crate) fn cut(message: &str) -> String {
    let message = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut text = message.clone();
    const EXPECTED: &str = "Expected this to be '";
    if let Some(rest) = message.strip_prefix(EXPECTED)
        && let Some((middle, got)) = but_got(rest)
    {
        let after = &rest[middle + got.len()..];
        let end = after.find("'; ").unwrap_or_else(|| after.trim_end_matches('\'').len());
        text = format!(
            "{EXPECTED}{}{got}{}'{}",
            shorten(&rest[..middle]),
            shorten(&after[..end]),
            after.get(end + 1..).unwrap_or("")
        );
    }
    let mut out = String::with_capacity(text.len());
    let mut parts = text.split('`');
    if let Some(first) = parts.next() {
        out.push_str(first);
    }
    for (i, part) in parts.enumerate() {
        out.push('`');
        // Odd parts are inside backticks.
        out.push_str(&if i % 2 == 0 { shorten(part) } else { part.to_owned() });
    }
    out
}

fn shorten(ty: &str) -> String {
    if ty.chars().count() <= LONG_TYPE {
        return ty.to_owned();
    }
    let kept: String = ty.chars().take(LONG_TYPE - 20).collect();
    format!("{} …", kept.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gloss_example::{GnuDiagnostic, parse_gnu};

    /// Real luau-lsp 1.70.1 stderr from a Scribe probe module, paths shortened.
    const STDERR: &str = "[INFO] Loading definitions file: @roblox - C:/x/globalTypes.d.luau\n\
c:\\w\\probes\\Probe.luau [game/ServerScriptService/Probes/Probe]:9.20-9.49: TypeError: Expected this to be unreachable, but got\n\
\t'\"Degraded\" | \"Healthy\" | \"Outage\"'; \n\
this is because \n\
\t * `\"Degraded\"` is not a subtype of `never`\n\
\t * `\"Healthy\"` is not a subtype of `never`\n\
\t * `\"Outage\"` is not a subtype of `never`\n\
c:\\w\\probes\\Probe.luau [game/ServerScriptService/Probes/Probe]:11.20-11.46: TypeError: Key 'HasListeners' not found in table 'Signal<LogEntry>'\n\
c:\\w\\probes\\Probe.luau [game/ServerScriptService/Probes/Probe]:15.20-15.67: TypeError: Expected this to be unreachable, but got 'boolean'\n\
c:\\w\\probes\\Probe.luau [game/ServerScriptService/Probes/Probe]:36.21-36.37: TypeError: Expected this to be unreachable, but got\n\
\t'(Player, { Force: boolean?, Timeout: number? }?) -> boolean'\n\
c:\\w\\probes\\Probe.luau [game/ServerScriptService/Probes/Probe]:15.20-15.23: TypeError: Unknown global 'Nope'; consider assigning to it first\n\
c:\\w\\probes\\Probe.luau [game/ServerScriptService/Probes/Probe]:30.36-30.58: TypeError: Type functions do not currently support types of the form 'BuildBundleType<T, Player, S, NodeFunctionNames>'\n\
probes/Probe.luau:3.7-3.12: ImportUnused: Import 'Scribe' is never used; prefix with '_' to silence\n";

    /// The `--annotate` stdout of the same kind of run.
    const STDOUT: &str = "\n\
local ReplicatedStorage:ReplicatedStorage=game:GetService('ReplicatedStorage')\n\
local _p1: never = Data.Client.GetServiceStatus()\n\
local _q1:'Healthy'|'Degraded'|'Outage'=Data.Client.GetServiceStatus()\n\
local _q2:any=Scribe.OnIssue.HasListeners\n\
local _p4: never = Scribe.OnIssue:Connect(function(): ()end).Connected\n\
local _q4:boolean=Scribe.OnIssue:Connect(function(): ()end).Connected\n\
local _q8:<T,S>(options:ScribeOptions<T,S>)->(user)=Scribe.new\n\
local _q12:string='a=b'\n\
%error-id%local _q14:never=node.Music.Toggle\n\
local _q13:(player:Player,options:{Force:boolean?,Timeout:number?}?)->(boolean)=Data.Server.Flush\n\
local _q16:Unifiable<Error>=Nope.X\n";

    fn diagnostics() -> Vec<GnuDiagnostic> {
        parse_gnu(STDERR)
    }

    #[test]
    fn never_types_from_real_messages() {
        let diagnostics = diagnostics();
        let found: Vec<(u32, Option<&str>)> = diagnostics
            .iter()
            .filter(|d| d.is_error())
            .map(|d| (d.start_line, never_type(&d.message)))
            .collect();
        assert_eq!(
            found,
            [
                (9, Some("\"Degraded\" | \"Healthy\" | \"Outage\"")),
                (11, None),
                (15, Some("boolean")),
                (
                    36,
                    Some("(Player, { Force: boolean?, Timeout: number? }?) -> boolean")
                ),
                (15, None),
                (30, None),
            ]
        );
    }

    #[test]
    fn never_type_edge_cases() {
        assert_eq!(
            never_type("Expected this to be unreachable, but got ''"),
            Some("")
        );
        assert_eq!(
            never_type("Expected this to be unreachable, but got '\"it's\"'"),
            Some("\"it's\"")
        );
        assert_eq!(
            never_type("Type 'a' could not be converted into 'never'"),
            None
        );
        assert_eq!(
            never_type("Expected this to be unreachable, but got 'A | B';"),
            Some("A | B")
        );
    }

    #[test]
    fn annotated_types_from_real_reprint() {
        let types = annotated_types(STDOUT);
        assert_eq!(types[&1], "'Healthy'|'Degraded'|'Outage'");
        assert_eq!(types[&2], "any");
        assert_eq!(types[&4], "boolean");
        assert_eq!(types[&8], "<T,S>(options:ScribeOptions<T,S>)->(user)");
        assert_eq!(types[&12], "string");
        assert_eq!(
            types[&13],
            "(player:Player,options:{Force:boolean?,Timeout:number?}?)->(boolean)"
        );
        assert_eq!(types[&16], "Unifiable<Error>");
        // A line the parser damaged is not read.
        assert!(!types.contains_key(&14));
        assert_eq!(types.len(), 7);
    }

    #[test]
    fn missing_and_setup_errors() {
        let messages: Vec<String> = diagnostics()
            .into_iter()
            .filter(|d| d.is_error())
            .map(|d| d.message)
            .collect();
        assert!(is_missing(&messages[1]));
        assert!(
            !is_missing(&messages[4]),
            "an unknown global is the prelude's fault"
        );
        assert_eq!(
            setup_hint(&messages[4]).unwrap(),
            "the [probe] prelude does not define `Nope`; add a line such as `local Nope = ...`"
        );
        assert!(!is_missing(&messages[5]));
        assert!(is_missing("Expected type table, got 'number' instead"));
        assert!(setup_hint("Key 'x' not found in table 'T'").is_none());
    }

    #[test]
    fn function_types() {
        for ty in [
            "(Player, { Force: boolean?, Timeout: number? }?) -> boolean",
            "<T, S>(ScribeOptions<T, S>) -> BuildBundleType<T, Player, S, NodeFunctionNames>",
            "() -> (number | string)?",
            "((number) -> number) & ((string) -> string)",
            "((boolean) -> ())?",
            "(t1, number) -> t1 where t1 = { read Value: (t1) -> number }",
            "(\"a->b\") -> ()",
            // Real: Scribe's `node.Essence.Get().Add`, a method of a recursive type.
            "t1 where t1 = (t2, number | string | t2) -> t2 ; t2 = setmetatable<{ Add: t1, E: number }, { __add: (t2, t2) -> t2 }>",
        ] {
            assert!(is_function_type(ty), "{ty}");
        }
        assert!(!is_function_type(
            "t1 where t1 = setmetatable<{ Add: (t1, number) -> t1 }, { __unm: (t1) -> t1 }>"
        ));
        for ty in [
            "{ read Changed: (({ Qty: number }, { Qty: number }) -> ()) -> () -> () }",
            "number",
            "(number | string)?",
            "Signal<LogEntry>",
            "any",
            "setmetatable<{ x: number }, { __call: (any) -> () }>",
        ] {
            assert!(!is_function_type(ty), "{ty}");
        }
    }

    #[test]
    fn self_parameters() {
        assert!(takes_self("(self: ConnectionSelf) -> ()"));
        assert!(takes_self("<T>(self, x: T) -> ()"));
        assert!(!takes_self("(selfish: boolean) -> ()"));
        assert!(!takes_self(
            "(callback: NetPrefixed<F, Player>) -> Connection"
        ));
        assert!(!takes_self("NetWait<F, Player>"));
    }

    #[test]
    fn check_line_errors() {
        // Real luau-lsp 1.70.1 messages on check lines, as `parse_gnu` joins them.
        let returns = "Expected this to be '(Player, PurchaseFilter?) -> {{  }}' but got '(Player, any?) -> {{ [string]: any }}'; \
                       Expected the indexer result of the return type to be exactly `{  }`, but got `{ [string]: any }`";
        assert!(is_mismatch(returns));
        assert_eq!(
            explanation(returns),
            "Expected the indexer result of the return type to be exactly `{ }`, but got `{ [string]: any }`"
        );
        assert_eq!(part(&explanation(returns)), Some(Part::Return));
        let params = "Expected this to be '(number, boolean | EconomyMeta?) -> number' but got '(number, EconomyMeta?) -> number'; \
                      this is because * Expected the 2nd parameter to be a supertype of `boolean`, but got `EconomyMeta?` \
                      * Expected the 1st parameter to be a supertype of `string`, but got `number`";
        assert_eq!(
            explanation(params),
            "Expected the 2nd parameter to be a supertype of `boolean`, but got `EconomyMeta?`; \
             Expected the 1st parameter to be a supertype of `string`, but got `number`"
        );
        assert_eq!(part(&explanation(params)), Some(Part::Param(2)));
        let read_only = "Expected this to be '({ read Score: number }) -> number?' but got '({ Score: number }) -> number?'; \
                         this is because * `Score` is a read-only property in the latter type, but the former type requires a read-write property";
        assert_eq!(part(&explanation(read_only)), None);
        let bare = "Expected this to be '{ [any]: any }' but got '{ Version: number }'";
        assert_eq!(explanation(bare), bare);

        for unchecked in [
            "Unknown type 'Scribe.Signal'",
            "Unknown global 'Nope'; consider assigning to it first",
            "Generic type 'Bundle<T, S>' expects 2 type arguments, but only 1 is specified",
            "Expected this to be 'a' but got 'b'; Expected the reduced form of the return type to be `never`, but got `x`",
        ] {
            assert!(!is_mismatch(unchecked), "{unchecked}");
        }
        assert!(not_checked("Expected this to be 'a' but got 'b'; Expected the reduced form of x").contains("could not reduce"));
        assert_eq!(not_checked("Unknown type 'Nope'"), "Unknown type 'Nope'");
    }

    #[test]
    fn long_types_are_cut() {
        let long = format!("{{ {} }}", vec!["read A: number"; 20].join(", "));
        let message = format!("Expected this to be '{long}' but got 'number'; Expected the return type to be `{long}`, but got `string`");
        let short = cut(&message);
        assert!(short.len() < 400, "{short}");
        assert!(short.starts_with("Expected this to be '{ read A: number, read A: number,"), "{short}");
        assert!(short.contains(" …' but got 'number'; Expected the return type to be `{ read A"), "{short}");
        assert!(short.ends_with(" …`, but got `string`"), "{short}");
        assert_eq!(cut("Unknown  type\n 'X'"), "Unknown type 'X'");
        // Non-function types have a comma before "but got".
        let message = format!("Expected this to be '{long}', but got 'number'");
        let short = cut(&message);
        assert!(short.ends_with(" …', but got 'number'"), "{short}");
        assert_eq!(explanation("Expected this to be 'string', but got 'number'"), "Expected this to be 'string', but got 'number'");
        assert_eq!(
            explanation("Expected this to be '{ a: number }', but got '{ a: string }'; this is because * Expected `a` to be `number`"),
            "Expected `a` to be `number`"
        );
    }
}
