//! Luau types as text: comparing a doc's type with the code's, splitting return tuples and
//! reading table fields. [`same_type`] ignores whitespace, quotes, module qualifiers, field
//! separators, parameter names, redundant parentheses and union order (`T?` is `T | nil`).

use std::collections::{BTreeMap, BTreeSet};

/// One token of a type, with its byte range in the text it came from.
#[derive(Debug, Clone)]
struct Token {
    /// What the token compares as: its text, or `"content"` for a string literal.
    key: String,
    start: usize,
    end: usize,
}

fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if c.is_whitespace() {
            continue;
        }
        let mut end = start + c.len_utf8();
        let key = if c == '"' || c == '\'' {
            let mut content_end = text.len();
            let mut escaped = false;
            for (at, d) in chars.by_ref() {
                end = at + d.len_utf8();
                if escaped {
                    escaped = false;
                } else if d == '\\' {
                    escaped = true;
                } else if d == c {
                    content_end = at;
                    break;
                }
            }
            let content_start = (start + 1).min(content_end);
            format!("\"{}\"", &text[content_start..content_end])
        } else if is_word_char(c) {
            while let Some(&(at, d)) = chars.peek() {
                if !is_word_char(d) {
                    break;
                }
                end = at + d.len_utf8();
                chars.next();
            }
            text[start..end].to_owned()
        } else {
            let rest = &text[start..];
            let width = if rest.starts_with("...") {
                3
            } else if rest.starts_with("->") {
                2
            } else {
                1
            };
            for _ in 1..width {
                chars.next();
            }
            end = start + if width == 1 { c.len_utf8() } else { width };
            text[start..end].to_owned()
        };
        tokens.push(Token { key, start, end });
    }
    tokens
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A name or number.
fn is_word(key: &str) -> bool {
    key.chars().next().is_some_and(is_word_char)
}

/// A token that never needs parentheses around it: a name, number or string literal.
fn is_atom(key: &str) -> bool {
    is_word(key) || key.starts_with('"')
}

fn keys(text: &str) -> Vec<String> {
    tokenize(text).into_iter().map(|token| token.key).collect()
}

/// The index of the bracket that closes the one at `open`, counting every kind of bracket.
fn close_of<S: AsRef<str>>(keys: &[S], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (index, key) in keys.iter().enumerate().skip(open) {
        match key.as_ref() {
            "(" | "{" | "[" | "<" => depth += 1,
            ")" | "}" | "]" | ">" => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// Splits at every `separator` outside brackets.
fn split_top<'k, S: AsRef<str>>(keys: &'k [S], separator: &str) -> Vec<&'k [S]> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut from = 0;
    for (index, key) in keys.iter().enumerate() {
        match key.as_ref() {
            "(" | "{" | "[" | "<" => depth += 1,
            ")" | "}" | "]" | ">" => depth = depth.saturating_sub(1),
            key if depth == 0 && key == separator => {
                parts.push(&keys[from..index]);
                from = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&keys[from..]);
    parts
}

/// Whether the tokens are one bracketed group, `( ... )` from first to last.
fn is_group<S: AsRef<str>>(keys: &[S], open: &str) -> bool {
    keys.first().is_some_and(|key| key.as_ref() == open)
        && close_of(keys, 0) == Some(keys.len() - 1)
}

/// Removes the differences listed in the module docs, except union order.
fn normalize(keys: Vec<String>) -> Vec<String> {
    let mut keys = strip_qualifiers(keys);
    for key in &mut keys {
        if key == ";" {
            *key = ",".to_owned();
        }
    }
    let mut keys: Vec<String> = keys
        .iter()
        .enumerate()
        .filter(|&(index, key)| !(key == "," && keys.get(index + 1).is_some_and(|k| k == "}")))
        .map(|(_, key)| key.clone())
        .collect();
    loop {
        let before = keys.len();
        drop_function_parameter_names(&mut keys);
        drop_redundant_parens(&mut keys);
        if keys.len() == before {
            return keys;
        }
    }
}

/// `Types.Connection` to `Connection`.
fn strip_qualifiers(keys: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(keys.len());
    let mut index = 0;
    while index < keys.len() {
        let qualifier = is_word(&keys[index])
            && keys.get(index + 1).is_some_and(|key| key == ".")
            && keys.get(index + 2).is_some_and(|key| is_word(key));
        if qualifier {
            index += 2;
        } else {
            out.push(keys[index].clone());
            index += 1;
        }
    }
    out
}

/// Removes the first `name:` in the parameter list of a function type, if any.
fn drop_function_parameter_names(keys: &mut Vec<String>) {
    for open in 0..keys.len() {
        if keys[open] != "(" {
            continue;
        }
        let Some(close) = close_of(keys, open) else {
            continue;
        };
        if keys.get(close + 1).is_none_or(|key| key != "->") {
            continue;
        }
        let mut depth = 0usize;
        let mut element_start = true;
        for index in open + 1..close {
            let key = keys[index].as_str();
            if depth == 0 && element_start && is_word(key) && keys[index + 1] == ":" {
                keys.drain(index..index + 2);
                return;
            }
            element_start = depth == 0 && key == ",";
            match key {
                "(" | "{" | "[" | "<" => depth += 1,
                ")" | "}" | "]" | ">" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
}

/// Removes the first pair of parentheses that changes nothing, if any.
fn drop_redundant_parens(keys: &mut Vec<String>) {
    for open in 0..keys.len() {
        if keys[open] != "(" {
            continue;
        }
        let Some(close) = close_of(keys, open) else {
            continue;
        };
        // `typeof(x)` is a call, and `(A) -> B` a parameter list.
        let call = open > 0 && is_word(&keys[open - 1]);
        let parameters = keys.get(close + 1).is_some_and(|key| key == "->");
        if call || parameters {
            continue;
        }
        let inner = &keys[open + 1..close];
        let atom = inner.len() == 1 && is_atom(&inner[0]);
        let doubled = is_group(inner, "(");
        let whole = open == 0
            && close == keys.len() - 1
            && !inner.is_empty()
            && split_top(inner, ",").len() == 1;
        if atom || doubled || whole {
            keys.remove(close);
            keys.remove(open);
            return;
        }
    }
}

/// Adds the members of a top-level union to `out`, reading `T?` as `T | nil`.
fn collect_members(keys: &[String], out: &mut BTreeSet<Vec<String>>) {
    for member in split_top(keys, "|") {
        let mut member = member.to_vec();
        let mut optional = false;
        while member.last().is_some_and(|key| key == "?") {
            member.pop();
            optional = true;
        }
        while is_group(&member, "(") && split_top(&member[1..member.len() - 1], ",").len() == 1 {
            member.pop();
            member.remove(0);
        }
        if split_top(&member, "|").len() > 1 {
            collect_members(&member, out);
        } else if !member.is_empty() {
            out.insert(member);
        }
        if optional {
            out.insert(vec!["nil".to_owned()]);
        }
    }
}

/// The members of a normalized type's top-level union; a function type (`() -> A | B`) is one.
fn members(keys: &[String]) -> Vec<Vec<String>> {
    if split_top(keys, "->").len() > 1 {
        return vec![keys.to_vec()];
    }
    let mut members = BTreeSet::new();
    collect_members(keys, &mut members);
    members.into_iter().collect()
}

/// The form two types are compared in.
fn canonical(text: &str) -> String {
    let members: Vec<String> = members(&normalize(keys(text)))
        .iter()
        .map(|member| member.join(" "))
        .collect();
    members.join(" | ")
}

/// Whether two types are the same, as the module docs describe; an empty type never is.
pub fn same_type(a: &str, b: &str) -> bool {
    let a = canonical(a);
    !a.is_empty() && a == canonical(b)
}

/// Whether a doc's type agrees with the code's: the [same](same_type), except that `table` is any
/// table, generic arguments may be left out, `names` unifies spellings, and the doc may fill in
/// the code's `any` with any type, `{ [string]: any }` with a table and `string` with literals.
pub fn agrees(doc: &str, code: &str, names: &BTreeMap<&str, &str>) -> bool {
    let mut doc = members(&renamed(normalize(keys(doc)), names));
    let mut code = members(&renamed(normalize(keys(code)), names));
    if doc.is_empty() {
        return false;
    }
    // `any | T` is `any`: the doc may say anything.
    if code.iter().any(|member| member.len() == 1 && member[0] == "any") {
        return true;
    }
    // The code's `string` covers every string literal the doc lists.
    let literal = |member: &Vec<String>| member.len() == 1 && is_literal(&member[0]);
    let string = |member: &Vec<String>| member.len() == 1 && member[0] == "string";
    if doc.iter().any(literal) && code.iter().any(string) {
        doc.retain(|member| !literal(member));
        if !doc.iter().any(string) {
            code.retain(|member| !string(member));
        }
    }
    doc.len() == code.len() && matching(&doc, &code)
}

/// [`agrees`], also after expanding the names in `aliases` a few levels deep on either side.
pub fn agrees_with_aliases(
    doc: &str,
    code: &str,
    names: &BTreeMap<&str, &str>,
    aliases: &BTreeMap<&str, &str>,
) -> bool {
    if agrees(doc, code, names) {
        return true;
    }
    if aliases.is_empty() {
        return false;
    }
    // Every level against every level, so a recursive alias agrees with its type one level down.
    let docs = expansions(doc, aliases);
    let codes = expansions(code, aliases);
    docs.iter()
        .any(|doc| codes.iter().any(|code| agrees(doc, code, names)))
}

/// `text` as spaced tokens, then again after each level of expanding the names in `aliases`.
fn expansions(text: &str, aliases: &BTreeMap<&str, &str>) -> Vec<String> {
    let mut tokens = strip_qualifiers(keys(text));
    let mut levels = vec![tokens.join(" ")];
    // Deep enough for an alias of an alias; a recursive alias stops here.
    for _ in 0..3 {
        let mut changed = false;
        let mut out = Vec::with_capacity(tokens.len());
        for (index, token) in tokens.iter().enumerate() {
            let next = tokens.get(index + 1).map(String::as_str);
            let Some(body) = aliases.get(token.as_str()).filter(|_| !matches!(next, Some(":" | "<"))) else {
                out.push(token.clone());
                continue;
            };
            let body = strip_qualifiers(keys(body));
            let grouped = ["|", "&", "->"].iter().any(|op| split_top(&body, op).len() > 1);
            if grouped {
                out.push("(".to_owned());
            }
            out.extend(body);
            if grouped {
                out.push(")".to_owned());
            }
            changed = true;
        }
        if !changed || out.len() > 5_000 {
            break;
        }
        tokens = out;
        levels.push(tokens.join(" "));
    }
    levels
}

/// Whether a doc's type fills in what the code's type leaves `any`: the doc says more than
/// `any` and otherwise [`agrees`] with it, as `{ LeaderboardEntry }` with `{ any }`.
pub fn fills_any(doc: &str, code: &str) -> bool {
    crate::mentions_any(code)
        && !matches!(doc.trim(), "" | "any" | "any?" | "...any")
        && agrees(doc, code, &BTreeMap::new())
}

/// Whether a doc's type fills in what the code leaves open: it [fills in `any`](fills_any), or
/// gives string literals (maybe through `aliases`) where the code says `string`.
pub fn fills_in(doc: &str, code: &str, aliases: &BTreeMap<&str, &str>) -> bool {
    fills_any(doc, code)
        || (keys(code).iter().any(|key| key == "string")
            && expansions(doc, aliases)
                .iter()
                .any(|level| keys(level).iter().any(|key| is_literal(key)))
            && agrees_with_aliases(doc, code, &BTreeMap::new(), aliases))
}

/// `keys` with each type name that `names` maps replaced by its spelling there.
fn renamed(mut keys: Vec<String>, names: &BTreeMap<&str, &str>) -> Vec<String> {
    for index in 0..keys.len() {
        // A table field's name, `Big: number`, is not a type.
        let field = keys.get(index + 1).is_some_and(|key| key == ":");
        if !field && let Some(&to) = names.get(keys[index].as_str()) {
            keys[index] = to.to_owned();
        }
    }
    keys
}

/// Whether each doc member pairs with a different code member it agrees with (Kuhn's algorithm).
fn matching(doc: &[Vec<String>], code: &[Vec<String>]) -> bool {
    fn place(
        member: usize,
        doc: &[Vec<String>],
        code: &[Vec<String>],
        owner: &mut [Option<usize>],
        seen: &mut [bool],
    ) -> bool {
        for other in 0..code.len() {
            if seen[other] || !agree_in_order(&doc[member], &code[other]) {
                continue;
            }
            seen[other] = true;
            if owner[other].is_none_or(|previous| place(previous, doc, code, owner, seen)) {
                owner[other] = Some(member);
                return true;
            }
        }
        false
    }
    let mut owner = vec![None; code.len()];
    (0..doc.len()).all(|member| place(member, doc, code, &mut owner, &mut vec![false; code.len()]))
}

/// Whether the doc's tokens agree with the code's one for one, with the relaxations of [`agrees`].
fn agree_in_order(doc: &[String], code: &[String]) -> bool {
    let (mut d, mut c) = (0, 0);
    while d < doc.len() && c < code.len() {
        if doc[d] == "table" && code[c] == "{" {
            let Some(close) = close_of(code, c) else {
                return false;
            };
            d += 1;
            c = close + 1;
            continue;
        }
        // `string`: a string literal of the doc's, or a union of them.
        if code[c] == "string"
            && let Some(end) = literals_end(doc, d)
        {
            d = end;
            c += 1;
            continue;
        }
        // `any`: one type of the doc's, whatever it is. `any?` is `any`.
        if code[c] == "any" {
            let Some(end) = end_of_type(doc, d) else {
                return false;
            };
            d = end;
            c += 1;
            while code.get(c).is_some_and(|key| key == "?") {
                c += 1;
            }
            continue;
        }
        // `...any`: the rest of the doc's list, which may be empty.
        if code[c] == "..." && code.get(c + 1).is_some_and(|key| key == "any") {
            d = end_of_list(doc, d);
            c += 2;
            continue;
        }
        // `{ [string]: any }`: a table type or a type name in the doc.
        if let Some(close) = loose_table(code, c) {
            let Some(end) = table_like(doc, d) else {
                return false;
            };
            d = end;
            c = close + 1;
            continue;
        }
        if doc[d] != code[c] {
            return false;
        }
        d += 1;
        c += 1;
        let omits_generics = is_word(&doc[d - 1])
            && code.get(c).is_some_and(|key| key == "<")
            && doc.get(d).is_none_or(|key| key != "<");
        if omits_generics {
            let Some(close) = close_of(code, c) else {
                return false;
            };
            c = close + 1;
        }
    }
    d == doc.len() && c == code.len()
}

/// A string literal type's token: `"owned"`.
fn is_literal(key: &str) -> bool {
    key.starts_with('"')
}

/// The end of the string literal, or union of them, at `start`, maybe in parentheses.
fn literals_end(keys: &[String], start: usize) -> Option<usize> {
    if keys.get(start).is_some_and(|key| key == "(") {
        let close = close_of(keys, start)?;
        return (literals_end(keys, start + 1)? == close).then_some(close + 1);
    }
    let mut index = start;
    loop {
        if !keys.get(index).is_some_and(|key| is_literal(key)) {
            return None;
        }
        index += 1;
        if keys.get(index).is_none_or(|key| key != "|") {
            return Some(index);
        }
        index += 1;
    }
}

/// The end of the one type at `start`: the first `,` or closing bracket outside brackets.
fn end_of_type<S: AsRef<str>>(keys: &[S], start: usize) -> Option<usize> {
    let mut index = start;
    while let Some(key) = keys.get(index) {
        match key.as_ref() {
            "(" | "{" | "[" | "<" => index = close_of(keys, index)? + 1,
            "," | ")" | "}" | "]" | ">" => break,
            _ => index += 1,
        }
    }
    (index > start).then_some(index)
}

/// The end of the list that `start` is in: its closing bracket, or the end of the tokens.
fn end_of_list<S: AsRef<str>>(keys: &[S], start: usize) -> usize {
    let mut index = start;
    while let Some(key) = keys.get(index) {
        match key.as_ref() {
            "(" | "{" | "[" | "<" => match close_of(keys, index) {
                Some(close) => index = close + 1,
                None => return keys.len(),
            },
            ")" | "}" | "]" | ">" => break,
            _ => index += 1,
        }
    }
    index
}

/// The index of the `}` closing a `{ [string]: any }` (or `{ [any]: any }`) at `start`.
fn loose_table<S: AsRef<str>>(keys: &[S], start: usize) -> Option<usize> {
    let key = |offset: usize| keys.get(start + offset).map(AsRef::as_ref);
    let loose = key(0) == Some("{")
        && key(1) == Some("[")
        && matches!(key(2), Some("string" | "any"))
        && key(3) == Some("]")
        && key(4) == Some(":")
        && key(5) == Some("any")
        && key(6) == Some("}");
    loose.then_some(start + 6)
}

/// The end of a table type, `table` or non-built-in type name (with its `<...>`) at `start`.
fn table_like<S: AsRef<str>>(keys: &[S], start: usize) -> Option<usize> {
    let first = keys.get(start)?.as_ref();
    if first == "{" {
        return close_of(keys, start).map(|close| close + 1);
    }
    if !is_word(first) || (first != "table" && type_name(first).is_none()) {
        return None;
    }
    match keys.get(start + 1).map(AsRef::as_ref) {
        Some("<") => close_of(keys, start + 1).map(|close| close + 1),
        _ => Some(start + 1),
    }
}

/// A documented return value without its name: `boolean` for `onCooldown: boolean`.
pub fn without_value_name(text: &str) -> &str {
    let tokens = tokenize(text);
    match tokens.as_slice() {
        [name, colon, rest, ..] if is_word(&name.key) && colon.key == ":" => {
            text[rest.start..].trim_end()
        }
        _ => text.trim(),
    }
}

/// The name a type annotation consists of (`Big` for `BigMath.Big<T>`), if not a built-in type.
pub fn type_name(text: &str) -> Option<&str> {
    const BUILT_IN: &[&str] = &[
        "any", "unknown", "never", "nil", "boolean", "number", "string", "thread", "buffer",
        "vector", "userdata", "table", "true", "false",
    ];
    let tokens = tokenize(text);
    let keys: Vec<&str> = tokens.iter().map(|token| token.key.as_str()).collect();
    let mut at = 0;
    while keys.len() > at + 2 && is_word(keys[at]) && keys[at + 1] == "." {
        at += 2;
    }
    let name = tokens.get(at)?;
    let rest = &keys[at + 1..];
    let generics = rest.is_empty() || is_group(rest, "<");
    (is_word(&name.key) && generics && !BUILT_IN.contains(&name.key.as_str()))
        .then(|| &text[name.start..name.end])
}

/// `ty` made optional, as a `@param name? T` tag means.
pub fn optional(ty: &str) -> String {
    format!("({ty})?")
}

/// Whether two texts have the same tokens, ignoring whitespace only.
pub fn same_tokens(a: &str, b: &str) -> bool {
    keys(a) == keys(b)
}

/// The values of a return type: the elements of `(A, B)`, none for `()`, or the type itself.
pub fn return_values(text: &str) -> Vec<&str> {
    split_tuple(text).unwrap_or_else(|| vec![text.trim()])
}

/// The elements of a parenthesized list `(A, B)`; `None` for anything else, such as `(A) -> B`.
pub fn split_tuple(text: &str) -> Option<Vec<&str>> {
    let tokens = tokenize(text);
    let keys: Vec<&str> = tokens.iter().map(|token| token.key.as_str()).collect();
    if !is_group(&keys, "(") {
        return None;
    }
    let inner = &tokens[1..tokens.len() - 1];
    if inner.is_empty() {
        return Some(Vec::new());
    }
    let inner_keys = &keys[1..keys.len() - 1];
    let mut values = Vec::new();
    let mut offset = 0;
    for part in split_top(inner_keys, ",") {
        let tokens = &inner[offset..offset + part.len()];
        offset += part.len() + 1;
        let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else {
            return None;
        };
        values.push(&text[first.start..last.end]);
    }
    Some(values)
}

/// Whether a return value stands for any number of values: `...T` or a pack `T...`.
pub fn is_variadic(text: &str) -> bool {
    let keys = keys(text);
    keys.first().is_some_and(|key| key == "...") || keys.last().is_some_and(|key| key == "...")
}

/// The named fields of a table type `{ a: A, read b: B }` as `(name, type)`; `None` if not one.
pub fn table_fields(text: &str) -> Option<Vec<(String, &str)>> {
    let tokens = tokenize(text);
    let keys: Vec<&str> = tokens.iter().map(|token| token.key.as_str()).collect();
    if !is_group(&keys, "{") {
        return None;
    }
    let inner = &tokens[1..tokens.len() - 1];
    let inner_keys = &keys[1..keys.len() - 1];
    let mut fields = Vec::new();
    // Each part is followed by exactly one separator token, `,` or `;`.
    let mut offset = 0;
    let parts: Vec<&[&str]> = split_top(inner_keys, ",")
        .into_iter()
        .flat_map(|part| split_top(part, ";"))
        .collect();
    for part in parts {
        let tokens = &inner[offset..offset + part.len()];
        offset += part.len() + 1;
        let access = part.len() >= 3
            && matches!(part[0], "read" | "write")
            && is_word(part[1])
            && part[2] == ":";
        let at = usize::from(access);
        let named = part.len() > at + 2 && is_word(part[at]) && part[at + 1] == ":";
        if named {
            let ty = &text[tokens[at + 2].start..tokens[tokens.len() - 1].end];
            fields.push((part[at].to_owned(), ty));
        }
    }
    Some(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn same(a: &str, b: &str) {
        assert!(
            same_type(a, b),
            "`{a}` and `{b}` should be the same: `{}` vs `{}`",
            canonical(a),
            canonical(b)
        );
    }

    #[track_caller]
    fn differ(a: &str, b: &str) {
        assert!(!same_type(a, b), "`{a}` and `{b}` should differ");
    }

    #[test]
    fn whitespace_and_quotes_do_not_matter() {
        same("{string}", "{ string }");
        same("{[string]:number}", "{ [string]: number }");
        same("(A,B)->R", "(A, B) -> R");
        same("Map<K,V>", "Map<K, V>");
        same("'a' | 'b'", "\"a\" | \"b\"");
        same("number?", " number? ");
    }

    #[test]
    fn module_qualifiers_do_not_matter() {
        same("Types.WaitReadyFailure?", "WaitReadyFailure?");
        same("{ Types.Connection }", "{ Connection }");
        same("A.B.C", "C");
    }

    #[test]
    fn table_separators_and_trailing_commas_do_not_matter() {
        same("{ a: number; b: string; }", "{ a: number, b: string }");
        same("{ a: number, }", "{ a: number }");
    }

    #[test]
    fn function_parameter_names_do_not_matter() {
        same(
            "(player: Player, n: number) -> ()",
            "(Player, number) -> ()",
        );
        same("(self: Signal) -> ()", "(Signal) -> ()");
        same("((...any) -> ()) -> any", "((...any) -> ()) -> any");
        same("<T>(value: T) -> T", "<T>(T) -> T");
        differ("{ player: Player }", "{ Player }");
    }

    #[test]
    fn redundant_parentheses_do_not_matter() {
        same("(boolean)", "boolean");
        same("((boolean))", "boolean");
        same("(string)?", "string?");
        same("(A | B)", "A | B");
        same("((A | B))?", "(A | B)?");
        same("{ (string) }", "{ string }");
        same("() -> (string)", "() -> string");
        // Parentheses that mean something stay.
        differ("(A) -> B", "A -> B");
        same("typeof(x)", "typeof(x)");
        differ("() -> ()", "() -> nil");
    }

    #[test]
    fn unions_are_sets_and_optional_is_nil() {
        same("string | number", "number | string");
        same("string?", "string | nil");
        same("string?", "nil | string");
        same("(A | B)?", "A | B | nil");
        same("| A | B", "A | B");
        differ("string?", "string");
        differ("string | number", "string");
    }

    #[test]
    fn real_differences_are_kept() {
        differ("Connection", "any");
        differ("{ string }", "{ number }");
        differ("Map<K, V>", "Map<V, K>");
        differ("(A, B) -> R", "(B, A) -> R");
        differ("() -> A | B", "B | () -> A");
        differ("", "");
        differ("x", "");
    }

    #[test]
    fn optional_wraps_any_type() {
        same(&optional("number"), "number?");
        same(&optional("A | B"), "(A | B)?");
        same(&optional("() -> ()"), "(() -> ())?");
    }

    #[test]
    fn tuples_split_into_values() {
        assert_eq!(
            split_tuple("(boolean, Types.WaitReadyFailure?)"),
            Some(vec!["boolean", "Types.WaitReadyFailure?"])
        );
        assert_eq!(
            split_tuple("( (A) -> B , { x: number, y: number } )"),
            Some(vec!["(A) -> B", "{ x: number, y: number }"])
        );
        assert_eq!(split_tuple("()"), Some(vec![]));
        assert_eq!(split_tuple("(boolean)"), Some(vec!["boolean"]));
        assert_eq!(split_tuple("(A) -> B"), None, "a function type");
        assert_eq!(split_tuple("boolean"), None);
        assert_eq!(split_tuple("(A, B"), None, "unclosed");
        assert_eq!(return_values("boolean"), ["boolean"]);
        assert_eq!(return_values("(a, b)"), ["a", "b"]);
        assert_eq!(return_values("()"), [] as [&str; 0]);
    }

    #[test]
    fn variadic_values() {
        assert!(is_variadic("...any"));
        assert!(is_variadic("T..."));
        assert!(!is_variadic("(...any) -> ()"));
        assert!(!is_variadic("string"));
    }

    #[test]
    fn table_fields_are_read() {
        assert_eq!(
            table_fields(
                "{ read Player: Player, Ok: boolean; [string]: any, Fn: (a: A, b: B) -> () }"
            ),
            Some(vec![
                ("Player".to_owned(), "Player"),
                ("Ok".to_owned(), "boolean"),
                ("Fn".to_owned(), "(a: A, b: B) -> ()"),
            ])
        );
        assert_eq!(
            table_fields("{ read: boolean }"),
            Some(vec![("read".to_owned(), "boolean")])
        );
        assert_eq!(table_fields("{ string }"), Some(vec![]));
        assert_eq!(table_fields("{}"), Some(vec![]));
        assert_eq!(table_fields("Map<K, V>"), None);
        assert_eq!(table_fields("{ a: A } & B"), None);
    }

    #[test]
    fn same_tokens_ignores_whitespace_only() {
        assert!(same_tokens("K,V", "K, V"));
        assert!(same_tokens("T = number", "T=number"));
        assert!(!same_tokens("Types.K", "K"));
    }

    #[test]
    fn odd_input_does_not_panic() {
        for text in [
            "\"unclosed",
            "'",
            "((",
            "))",
            "{",
            "é | ü",
            "->",
            "...",
            "a.",
            ".a",
            "(,)",
        ] {
            let _ = canonical(text);
            let _ = split_tuple(text);
            let _ = table_fields(text);
            let _ = is_variadic(text);
            let _ = agrees(text, text, &BTreeMap::new());
            let _ = agrees("table", text, &BTreeMap::new());
            let _ = agrees("Bundle", text, &BTreeMap::new());
            let _ = without_value_name(text);
            let _ = type_name(text);
        }
    }

    #[track_caller]
    fn agree(doc: &str, code: &str, names: &[(&str, &str)]) {
        let names: BTreeMap<&str, &str> = names.iter().copied().collect();
        assert!(
            agrees(doc, code, &names),
            "`{doc}` should agree with `{code}`"
        );
    }

    #[track_caller]
    fn disagree(doc: &str, code: &str, names: &[(&str, &str)]) {
        let names: BTreeMap<&str, &str> = names.iter().copied().collect();
        assert!(
            !agrees(doc, code, &names),
            "`{doc}` should not agree with `{code}`"
        );
    }

    #[test]
    fn same_types_agree() {
        agree("{ [string]: number }", "{[string]:number}", &[]);
        agree("Types.Connection?", "nil | Connection", &[]);
        agree("(player: Player) -> ()", "(Player) -> ()", &[]);
        disagree("", "", &[]);
        disagree("string", "", &[]);
    }

    #[test]
    fn table_stands_for_any_table_type() {
        agree("table", "{}", &[]);
        agree("table", "{ [string]: any }", &[]);
        agree("table", "{ T }", &[]);
        agree("table", "{ a: number, b: { c: string } }", &[]);
        agree("table?", "{}?", &[]);
        agree("table?", "{ [string]: any }?", &[]);
        agree("{ table }", "{ { [string]: any } }", &[]);
        agree("{ [string]: table }", "{ [string]: { number } }", &[]);
        agree("table | string", "string | { x: number }", &[]);
        disagree("table", "string", &[]);
        disagree("table", "{ T }?", &[]);
        disagree("table?", "{ T }", &[]);
        disagree("table", "Map<K, V>", &[]);
        disagree("table", "typeof(setmetatable({}, Meta))", &[]);
        disagree("{ table }", "{ string }", &[]);
        disagree("{}", "table", &[]);
    }

    #[test]
    fn a_doc_may_leave_out_generic_arguments() {
        agree("Bundle", "Bundle<T, S>", &[]);
        agree("Types.Bundle", "Bundle<T, S>", &[]);
        agree("{ Signal }", "{ Signal<T...> }", &[]);
        agree("Bundle?", "Bundle<T>?", &[]);
        agree("Map<K, V>", "Map<K, V>", &[]);
        disagree("Bundle<A>", "Bundle<B>", &[]);
        disagree("Bundle<T>", "Bundle", &[]);
        disagree("Map<K>", "Map<K, V>", &[]);
        disagree("T", "Timed<T>", &[]);
        disagree("Timed", "Bundle<T>", &[]);
    }

    #[test]
    fn mapped_names_agree() {
        let class = [("Big", "BigValue")];
        agree("BigValue", "Big", &class);
        agree("BigValue", "Types.Big", &class);
        agree("BigValue?", "BigMath.Big?", &class);
        agree("{ BigValue }", "{ Big }", &class);
        agree("(BigValue) -> BigValue", "(Big) -> Big", &class);
        disagree("BigValue", "Big", &[]);
        // A field called `Big` is not the type.
        disagree("{ BigValue: number }", "{ Big: number }", &class);
    }

    #[test]
    fn precise_docs_still_disagree() {
        // Without the alias, `ProductState` is just a name.
        disagree("ProductState", "string", &[]);
        disagree("PassTrial?", "{ EndsAt: number? }?", &[]);
        disagree("{ LeaderboardEntry }", "{ string }", &[]);
    }

    #[test]
    fn string_literals_fill_in_the_codes_string() {
        agree("\"Healthy\" | \"Degraded\" | \"Outage\"", "string", &[]);
        agree("\"owned\"", "string", &[]);
        agree("\"a\" | \"b\" | nil", "string?", &[]);
        agree("\"a\" | string", "string", &[]);
        agree("{ Kind: \"Gift\" | \"Trade\" }", "{ Kind: string }", &[]);
        agree("{ (\"a\" | \"b\") }", "{ string }", &[]);
        agree("(state: \"owned\" | \"not-loaded\") -> ()", "(state: string) -> ()", &[]);
        // Only that way round, and only for `string`.
        disagree("string", "\"Healthy\" | \"Outage\"", &[]);
        disagree("\"a\" | number", "string", &[]);
        disagree("\"a\"", "number", &[]);
        disagree("{ Kind: \"Gift\" }", "{ Kind: number }", &[]);
        disagree("\"a\" | \"b\"", "string | number", &[]);
    }

    #[test]
    fn the_doc_fills_in_what_the_code_leaves_any() {
        agree("Connection", "any", &[]);
        agree("BigValue", "any", &[("Big", "BigValue")]);
        agree("{ LeaderboardEntry }", "{ any }", &[]);
        agree("SaveInfo", "{ [string]: any }", &[]);
        agree("PurchaseSpec", "any", &[]);
        // Anywhere inside a type.
        agree("Connection?", "any", &[]);
        agree("Signal<SaveInfo>", "Signal<any>", &[]);
        agree("(Player) -> Connection", "(Player) -> any", &[]);
        agree("(player: Player, data: { Coins: number }) -> ()", "(Player, any) -> ()", &[]);
        agree("{ [string]: SaveInfo }", "{ [string]: any }", &[]);
        agree("SaveInfo?", "{ [string]: any }?", &[]);
        agree("(SaveInfo?) -> ()", "({ [string]: any }?) -> ()", &[]);
        agree("{ Version: number, Slots: { string } }", "{ [string]: any }", &[]);
        agree("table", "{ [string]: any }", &[]);
        // `...any`: any parameters, or none.
        agree("(Player) -> ()", "(...any) -> ()", &[]);
        agree("(Player, string) -> ()", "(...any) -> ()", &[]);
        agree("() -> ()", "(...any) -> ()", &[]);
        agree("(string, ...number) -> ()", "(string, ...any) -> ()", &[]);
        // What is not `any` must still agree.
        disagree("(Player, string) -> ()", "(any) -> ()", &[]);
        disagree("(Player) -> number", "(any) -> string", &[]);
        disagree("number", "{ [string]: any }", &[]);
        disagree("string?", "{ [string]: any }?", &[]);
        disagree("Signal<SaveInfo>", "Event<any>", &[]);
        // A doc that says less than the code is still a difference.
        disagree("any", "Connection", &[]);
        disagree("{ any }", "{ LeaderboardEntry }", &[]);
    }

    #[test]
    fn aliases_stand_for_their_types() {
        let aliases: BTreeMap<&str, &str> = [
            ("PassTrial", "{ EndsAt: number? }"),
            ("Status", "\"Healthy\" | \"Degraded\" | \"Outage\""),
            ("Percentiles", "{ P50: number, Age: number }"),
            ("Trials", "{ [string]: PassTrial }"),
            ("Node", "{ next: Node? }"),
        ]
        .into_iter()
        .collect();
        let none = BTreeMap::new();
        let agree = |doc: &str, code: &str| agrees_with_aliases(doc, code, &none, &aliases);
        assert!(agree("PassTrial?", "{ EndsAt: number? }?"));
        assert!(agree("{ EndsAt: number? }?", "Types.PassTrial?"));
        assert!(agree("\"Healthy\" | \"Degraded\" | \"Outage\"", "Status"));
        assert!(agree("\"Outage\" | \"Healthy\" | \"Degraded\" | nil", "Status?"));
        assert!(agree("{ [string]: { P50: number, Age: number } }", "{ [string]: Metrics.Percentiles }"));
        assert!(agree("{ [string]: { EndsAt: number? } }", "Trials"), "an alias of an alias");
        assert!(agree("Node", "{ next: Node? }"), "a recursive alias, one level");
        // The code's `string` covers the literals an alias names.
        assert!(agree("Status", "string"));
        assert!(agree("Status?", "string?"));
        assert!(!agree("PassTrial", "{ EndsAt: number }"));
        assert!(!agree("string", "Status"));
        assert!(!agree("PassTrial", "string"));
        assert!(!agree("T", "Timed<T>"));
        // A field called `Status` is not the type.
        assert!(!agree("{ Status: string }", "{ \"Healthy\": string }"));
        assert!(!agrees_with_aliases("PassTrial", "{ EndsAt: number? }", &none, &BTreeMap::new()));
    }

    #[test]
    fn docs_fill_in_any_only_where_they_agree() {
        assert!(fills_any("Connection", "any"));
        assert!(fills_any("{ LeaderboardEntry }", "{ any }"));
        assert!(fills_any("(value: number) -> ()", "(...any) -> ()"));
        assert!(fills_any("(data: { [string]: any }) -> ()", "(data: any) -> ()"));
        assert!(fills_any("{ Perks: { string }? }?", "{ [string]: any }?"));
        // The code says no `any`, or the doc says no more.
        assert!(!fills_any("ProductState", "string"));
        assert!(!fills_any("any", "any"));
        assert!(!fills_any("any?", "{ any }"));
        // A doc that differs beyond the `any`: a stale `@type`, say.
        assert!(!fills_any(
            "(userId: number, flowType, fields: { [string]: any }?) -> ()",
            "(player: Player, flowType: Enum.AnalyticsEconomyFlowType, customFields: { [string]: any }?) -> ()"
        ));
        assert!(!fills_any("number", "{ [string]: any }"));
    }

    #[test]
    fn docs_fill_in_string_with_literals() {
        let aliases: BTreeMap<&str, &str> = [
            ("ProductState", "\"purchasable\" | \"owned\" | \"not-loaded\""),
            ("PassTrial", "{ EndsAt: number? }"),
        ]
        .into_iter()
        .collect();
        let none = BTreeMap::new();
        assert!(fills_in("ProductState", "string", &aliases));
        assert!(fills_in("ProductState?", "string?", &aliases));
        assert!(fills_in("\"Healthy\" | \"Outage\"", "string", &none));
        assert!(fills_in("{ Kind: \"Gift\" }", "{ Kind: string }", &none));
        // What fills in `any` still does.
        assert!(fills_in("Connection", "any", &none));
        // No literals, an alias that names none, or one gloss doesn't know.
        assert!(!fills_in("string", "string", &aliases));
        assert!(!fills_in("PassTrial", "string", &aliases));
        assert!(!fills_in("ProductState", "string", &none));
        // The same literals as the code: nothing to fill in.
        assert!(!fills_in("\"a\" | \"b\"", "\"a\" | \"b\"", &none));
    }

    #[test]
    fn value_names_come_off_documented_returns() {
        assert_eq!(without_value_name("onCooldown: boolean"), "boolean");
        assert_eq!(without_value_name(" remaining : number? "), "number?");
        assert_eq!(without_value_name("boolean"), "boolean");
        assert_eq!(without_value_name("{ a: number }"), "{ a: number }");
        assert_eq!(without_value_name("(a: number) -> ()"), "(a: number) -> ()");
        assert_eq!(without_value_name("name:"), "name:");
    }

    #[test]
    fn type_names_are_read_from_plain_annotations() {
        assert_eq!(type_name("Big"), Some("Big"));
        assert_eq!(type_name("BigMath.Big"), Some("Big"));
        assert_eq!(type_name("Signal<T...>"), Some("Signal"));
        for text in [
            "any",
            "number",
            "Big?",
            "{ Big }",
            "(Big) -> ()",
            "Big | Small",
            "",
        ] {
            assert_eq!(type_name(text), None, "{text}");
        }
    }
}
