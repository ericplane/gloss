//! The names-only pass: `Alias.Member` references against the package's API.

use std::collections::{BTreeMap, BTreeSet};

use gloss_check::{Diagnostic, Rule, suggest};
use gloss_syntax::{DeclKind, FieldKey, Value, parse_and_lower};

use crate::lex::{self, Tok};
use crate::markdown::Block;

/// The names each package alias (`Net`) exports, which the names-only pass checks against.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApiIndex {
    /// Alias to member names.
    pub members: BTreeMap<String, BTreeSet<String>>,
}

impl ApiIndex {
    /// An empty index: the names-only pass checks nothing.
    pub fn new() -> ApiIndex {
        ApiIndex::default()
    }

    /// Adds `members` to `alias`.
    pub fn insert<I, S>(&mut self, alias: impl Into<String>, members: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.members
            .entry(alias.into())
            .or_default()
            .extend(members.into_iter().map(Into::into));
    }

    /// Whether `alias` is indexed and exports `member`.
    pub fn has_member(&self, alias: &str, member: &str) -> bool {
        self.members.get(alias).is_some_and(|m| m.contains(member))
    }

    /// Whether the index has no aliases.
    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    /// Adds `alias` with the fields of the table `source` returns and its exported types.
    /// Returns how many members were found.
    pub fn insert_module_source(&mut self, alias: impl Into<String>, source: &str) -> usize {
        let syntax = parse_and_lower("module.luau", source.to_owned());
        let mut members = BTreeSet::new();
        let returned = syntax
            .module_return
            .as_ref()
            .and_then(|r| r.values.first())
            .map(Value::unwrapped);
        let table = match returned {
            Some(Value::Path(path)) if path.fields.is_empty() => Some(path.root.clone()),
            Some(Value::Table(fields)) => {
                members.extend(fields.iter().filter_map(|f| match &f.key {
                    FieldKey::Name(name) => Some(name.clone()),
                    _ => None,
                }));
                None
            }
            _ => None,
        };
        for decl in syntax.decls.iter().filter(|d| d.depth == 0) {
            match &decl.kind {
                DeclKind::TypeAlias(alias) if alias.exported => {
                    members.insert(alias.name.clone());
                }
                DeclKind::TypeFunction(function) if function.exported => {
                    members.insert(function.name.clone());
                }
                DeclKind::Function(function) => {
                    if table.as_deref() == Some(function.path.root.as_str())
                        && function.path.fields.len() == 1
                    {
                        members.insert(function.path.fields[0].clone());
                    }
                }
                DeclKind::Assign(assign) => {
                    if table.as_deref() == Some(assign.target.root.as_str())
                        && assign.target.fields.len() == 1
                    {
                        members.insert(assign.target.fields[0].clone());
                    }
                }
                DeclKind::Local(local) if table.as_deref() == Some(local.name.as_str()) => {
                    if let Some(fields) = local.value.as_ref().and_then(Value::table_fields) {
                        members.extend(fields.iter().filter_map(|f| match &f.key {
                            FieldKey::Name(name) => Some(name.clone()),
                            _ => None,
                        }));
                    }
                }
                _ => {}
            }
        }
        let found = members.len();
        self.insert(alias, members);
        found
    }
}

/// The result of the names-only pass.
#[derive(Debug, Default)]
pub(crate) struct NamesResult {
    pub diagnostics: Vec<Diagnostic>,
    pub references: usize,
    /// Indexes of the blocks with an unknown member.
    pub failing: BTreeSet<usize>,
}

/// Checks `Alias.Member` references against `api`, skipping `no-check` code and expected errors.
pub(crate) fn check(blocks: &[Block], api: &ApiIndex) -> NamesResult {
    let mut result = NamesResult::default();
    if api.is_empty() {
        return result;
    }
    for (index, block) in blocks.iter().enumerate() {
        if block.info.no_check || block.info.fails {
            continue;
        }
        let toks = lex::code_tokens(&block.code());
        for (alias, members) in &api.members {
            if rebinds(&toks, alias) {
                continue;
            }
            for (i, tok) in toks.iter().enumerate() {
                if tok.ident() != Some(alias.as_str()) {
                    continue;
                }
                // `x.Net.Member` is another table's field; a `:` before `Net` starts a type.
                let after_access = i
                    .checked_sub(1)
                    .and_then(|p| toks.get(p))
                    .is_some_and(|prev| prev.is_symbol("."));
                if after_access {
                    continue;
                }
                let (Some(dot), Some(member)) = (toks.get(i + 1), toks.get(i + 2)) else {
                    continue;
                };
                let Some(member) = member.ident().filter(|_| dot.is_symbol(".")) else {
                    continue;
                };
                result.references += 1;
                let line = block.md_line(tok.line.saturating_sub(1));
                if members.contains(member) || block.expect_lines.contains(&line) {
                    continue;
                }
                let mut diagnostic = Diagnostic::new(
                    Rule::UnknownMember,
                    block.md.clone(),
                    line,
                    format!("`{alias}.{member}` is not a member of `{alias}`"),
                )
                .with_column((tok.col as u32).saturating_add(block.indent))
                .with_symbol(format!("{alias}.{member}"));
                if let Some(similar) = suggest(member, members) {
                    diagnostic = diagnostic.with_help(format!("did you mean `{alias}.{similar}`?"));
                }
                result.diagnostics.push(diagnostic);
                result.failing.insert(index);
            }
        }
    }
    result
}

/// Whether the block binds `alias` itself, other than to a `require`.
fn rebinds(toks: &[Tok], alias: &str) -> bool {
    toks.windows(4).any(|w| {
        w[0].is_symbol("local")
            && ((w[1].ident() == Some(alias)
                && w[2].is_symbol("=")
                && w[3].ident() != Some("require"))
                || (w[1].is_symbol("function") && w[2].ident() == Some(alias)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::extract;

    fn api() -> ApiIndex {
        let mut api = ApiIndex::new();
        api.insert("Net", ["Define", "Server", "Config"]);
        api
    }

    #[test]
    fn unknown_members_are_reported_with_a_suggestion() {
        let md = "x\n```lua\nlocal Net = require(ReplicatedStorage.Packages.Signet)\nlocal b = Net.Defne(\"Shop\", {}) -- Net.Nope in a comment\nlocal c: Net.Config = Net.Server\nlocal s = \"Net.Nope\"\nlocal other = thing.Net.Nope\n```\n";
        let blocks = extract("docs/a.md", md);
        let result = check(&blocks, &api());
        assert_eq!(result.references, 3);
        assert_eq!(result.diagnostics.len(), 1);
        let d = &result.diagnostics[0];
        assert_eq!(d.rule, Rule::UnknownMember);
        assert_eq!(d.location(), "docs/a.md:4:11");
        assert_eq!(d.message, "`Net.Defne` is not a member of `Net`");
        assert_eq!(d.help.as_deref(), Some("did you mean `Net.Define`?"));
    }

    #[test]
    fn expected_failures_are_not_reported() {
        let md = "```lua fails
Net.Nope()
```

```lua
Net.Nope() --! error
Net.Define()
```
";
        let result = check(&extract("a.md", md), &api());
        assert!(result.diagnostics.is_empty());
        assert_eq!(result.references, 2);
    }

    #[test]
    fn blocks_that_rebind_the_alias_are_skipped() {
        let md = "```lua\nlocal Net = {}\nNet.Anything = 1\n```\n";
        let result = check(&extract("a.md", md), &api());
        assert!(result.diagnostics.is_empty());
        assert_eq!(result.references, 0);
    }

    #[test]
    fn columns_include_the_fence_indent() {
        let md = "!!! note\n    ```lua\n    Net.Nope()\n    ```\n";
        let result = check(&extract("a.md", md), &api());
        assert_eq!(result.diagnostics[0].location(), "a.md:3:5");
    }

    #[test]
    fn members_from_module_source() {
        let mut api = ApiIndex::new();
        api.insert_module_source(
            "Scribe",
            "local Scribe = {}\nScribe.Version = 1\nfunction Scribe.Int() end\nfunction Scribe:Method() end\nexport type ScribeOptions = {}\ntype Private = {}\nlocal function helper() end\nreturn (Scribe :: any) :: ScribeModule",
        );
        let members: Vec<&String> = api.members["Scribe"].iter().collect();
        assert_eq!(members, ["Int", "Method", "ScribeOptions", "Version"]);
        let mut table = ApiIndex::new();
        table.insert_module_source("M", "return { A = 1, B = function() end }");
        assert_eq!(table.members["M"].len(), 2);
    }
}
