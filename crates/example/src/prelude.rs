//! The context injected above each block: a free name comes from the prelude (with the
//! statements it depends on), else is a Roblox service, else is declared `any`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use gloss_syntax::full_moon::ast::{Ast, Stmt};
use gloss_syntax::full_moon::node::Node;
use gloss_syntax::full_moon::visitors::Visit;

use crate::defs::Globals;
use crate::scan::{Names, name};

/// The byte span of a node's tokens; `Node::range` can stop before a closing bracket.
fn span(node: &impl Node) -> Option<(usize, usize)> {
    let mut bounds: Option<(usize, usize)> = None;
    for token in node.tokens() {
        let (start, end) = (
            token.token().start_position().bytes(),
            token.token().end_position().bytes(),
        );
        bounds = Some(match bounds {
            Some((s, e)) => (s.min(start), e.max(end)),
            None => (start, end),
        });
    }
    bounds.filter(|(start, end)| start < end)
}

/// One top-level statement of the prelude.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Statement {
    values: Vec<String>,
    types: Vec<String>,
    text: String,
    uses_values: BTreeSet<String>,
    uses_types: BTreeMap<String, usize>,
}

/// The top-level declarations of a prelude file, which can be injected into blocks.
#[derive(Debug, Clone, Default)]
pub(crate) struct Prelude {
    statements: Vec<Statement>,
    by_value: HashMap<String, usize>,
    by_type: HashMap<String, usize>,
}

impl Prelude {
    /// Reads the statements of a parsed prelude. `source` is the text `ast` came from.
    pub fn from_ast(ast: &Ast, source: &str) -> Prelude {
        let mut prelude = Prelude::default();
        for stmt in ast.nodes().stmts() {
            let (values, types, range) = match stmt {
                Stmt::LocalAssignment(node) => {
                    (node.names().iter().map(name).collect(), vec![], span(node))
                }
                Stmt::LocalFunction(node) => (vec![name(node.name())], vec![], span(node)),
                Stmt::ConstAssignment(node) => {
                    (node.names().iter().map(name).collect(), vec![], span(node))
                }
                Stmt::ConstFunction(node) => (vec![name(node.name())], vec![], span(node)),
                Stmt::FunctionDeclaration(node)
                    if node.name().names().len() == 1 && node.name().method_name().is_none() =>
                {
                    (
                        node.name().names().iter().map(name).collect(),
                        vec![],
                        span(node),
                    )
                }
                Stmt::TypeDeclaration(node) => (vec![], vec![name(node.type_name())], span(node)),
                // Injected without `export`: the block may be a Script.
                Stmt::ExportedTypeDeclaration(node) => {
                    let declaration = node.type_declaration();
                    (
                        vec![],
                        vec![name(declaration.type_name())],
                        span(declaration),
                    )
                }
                Stmt::TypeFunction(node) => (vec![], vec![name(node.function_name())], span(node)),
                Stmt::ExportedTypeFunction(node) => {
                    let function = node.type_function();
                    (vec![], vec![name(function.function_name())], span(function))
                }
                _ => continue,
            };
            let Some((start, end)) = range else { continue };
            let Some(text) = source.get(start..end) else {
                continue;
            };
            let mut uses = Names::default();
            stmt.visit(&mut uses);
            let own_values: BTreeSet<&String> = values.iter().collect();
            let own_types: BTreeSet<&String> = types.iter().collect();
            let statement = Statement {
                uses_values: uses
                    .free_values()
                    .into_iter()
                    .filter(|v| !own_values.contains(v))
                    .collect(),
                uses_types: uses
                    .free_types()
                    .into_iter()
                    .filter(|(t, _)| !own_types.contains(t))
                    .collect(),
                values,
                types,
                text: text.to_owned(),
            };
            let index = prelude.statements.len();
            for value in &statement.values {
                prelude.by_value.insert(value.clone(), index);
            }
            for ty in &statement.types {
                prelude.by_type.insert(ty.clone(), index);
            }
            prelude.statements.push(statement);
        }
        prelude
    }

    /// The statements `values` and `types` need, with their dependencies, in prelude order.
    fn select(&self, values: &BTreeSet<String>, types: &BTreeSet<String>) -> Vec<usize> {
        let mut todo: Vec<usize> = values
            .iter()
            .filter_map(|v| self.by_value.get(v))
            .chain(types.iter().filter_map(|t| self.by_type.get(t)))
            .copied()
            .collect();
        let mut needed = BTreeSet::new();
        while let Some(index) = todo.pop() {
            if !needed.insert(index) {
                continue;
            }
            let statement = &self.statements[index];
            todo.extend(
                statement
                    .uses_values
                    .iter()
                    .filter_map(|v| self.by_value.get(v)),
            );
            todo.extend(
                statement
                    .uses_types
                    .keys()
                    .filter_map(|t| self.by_type.get(t)),
            );
        }
        needed.into_iter().collect()
    }
}

/// The context injected above one block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Injection {
    /// The injected lines, in order.
    pub lines: Vec<String>,
    /// Value names declared `any` (placeholders the block never defines).
    pub assumed_values: BTreeSet<String>,
    /// Type names declared `any`.
    pub assumed_types: BTreeSet<String>,
}

/// Plans the context for a block that uses `names`.
pub(crate) fn inject(names: &Names, globals: &Globals, prelude: &Prelude) -> Injection {
    let free_values: BTreeSet<String> = names
        .free_values()
        .into_iter()
        .filter(|v| !globals.values.contains(v))
        .collect();
    let mut free_types: BTreeMap<String, usize> = names
        .free_types()
        .into_iter()
        .filter(|(t, _)| !globals.types.contains(t))
        .collect();
    let type_names: BTreeSet<String> = free_types.keys().cloned().collect();
    let selected = prelude.select(&free_values, &type_names);

    let mut provided_values = BTreeSet::new();
    let mut provided_types = BTreeSet::new();
    for &index in &selected {
        let statement = &prelude.statements[index];
        provided_values.extend(statement.values.iter().cloned());
        provided_types.extend(statement.types.iter().cloned());
    }
    // What the block and the injected statements still need.
    let mut needed_values = free_values;
    for &index in &selected {
        let statement = &prelude.statements[index];
        needed_values.extend(
            statement
                .uses_values
                .iter()
                .filter(|v| !globals.values.contains(*v))
                .cloned(),
        );
        for (ty, arity) in &statement.uses_types {
            if !globals.types.contains(ty) {
                let entry = free_types.entry(ty.clone()).or_insert(0);
                *entry = (*entry).max(*arity);
            }
        }
    }
    needed_values.retain(|v| !provided_values.contains(v));
    free_types.retain(|t, _| !provided_types.contains(t));

    let (services, assumed): (BTreeSet<String>, BTreeSet<String>) = needed_values
        .into_iter()
        .partition(|v| globals.services.contains(v));

    let mut lines = Vec::new();
    for (ty, arity) in &free_types {
        if *arity == 0 {
            lines.push(format!("type {ty} = any"));
        } else {
            let params: Vec<String> = (1..=*arity).map(|i| format!("T{i}")).collect();
            lines.push(format!("type {ty}<{}> = any", params.join(", ")));
        }
    }
    if !assumed.is_empty() {
        let decls: Vec<String> = assumed.iter().map(|v| format!("{v}: any")).collect();
        lines.push(format!("local {}", decls.join(", ")));
    }
    for service in &services {
        lines.push(format!("local {service} = game:GetService(\"{service}\")"));
    }
    for &index in &selected {
        lines.extend(
            prelude.statements[index]
                .text
                .split('\n')
                .map(str::to_owned),
        );
    }
    Injection {
        lines,
        assumed_values: assumed,
        assumed_types: free_types.into_keys().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gloss_syntax::parse_source;

    fn prelude(source: &str) -> Prelude {
        let parsed = parse_source("prelude.luau", source.to_owned());
        assert!(parsed.is_ok());
        Prelude::from_ast(&parsed.ast, source)
    }

    fn names(code: &str) -> Names {
        let parsed = parse_source("b.luau", code.to_owned());
        assert!(parsed.is_ok());
        Names::of(parsed.ast.nodes())
    }

    fn globals() -> Globals {
        let mut g = Globals::builtin();
        g.values.insert("game".into());
        g.services.insert("ReplicatedStorage".into());
        g.services.insert("Players".into());
        g.types.insert("Player".into());
        g
    }

    const PRELUDE: &str = "-- names the guides use\n\
        local ReplicatedStorage = game:GetService(\"ReplicatedStorage\")\n\
        local Net = require(ReplicatedStorage.Packages.Signet)\n\
        local t = Net.T\n\
        export type Config = Net.Config\n\
        local player: Player = nil :: any\n\
        local function expect(value: any): any\n\treturn value\nend\n";

    #[test]
    fn statements_come_with_their_dependencies_in_prelude_order() {
        let p = prelude(PRELUDE);
        let injected = inject(&names("local s = t.String(32)\nexpect(s)"), &globals(), &p);
        assert_eq!(
            injected.lines,
            [
                "local ReplicatedStorage = game:GetService(\"ReplicatedStorage\")",
                "local Net = require(ReplicatedStorage.Packages.Signet)",
                "local t = Net.T",
                "local function expect(value: any): any",
                "\treturn value",
                "end",
            ]
        );
        assert!(injected.assumed_values.is_empty());
    }

    #[test]
    fn statements_keep_their_closing_brackets() {
        let p = prelude(
            "local Server = {}
local player: any = nil
local data = Server[player]
             local Data = (nil :: any) :: typeof(Server)
",
        );
        let injected = inject(&names("print(data, Data)"), &globals(), &p);
        assert_eq!(
            injected.lines,
            [
                "local Server = {}",
                "local player: any = nil",
                "local data = Server[player]",
                "local Data = (nil :: any) :: typeof(Server)",
            ]
        );
    }

    #[test]
    fn services_anys_and_types_fill_the_rest() {
        let p = prelude(PRELUDE);
        let injected = inject(
            &names(
                "local c: Config = shop.Price(Players.LocalPlayer, x)\nlocal f: Foo<number, string>",
            ),
            &globals(),
            &p,
        );
        assert_eq!(
            injected.lines,
            [
                "type Foo<T1, T2> = any",
                "local shop: any, x: any",
                "local Players = game:GetService(\"Players\")",
                "local ReplicatedStorage = game:GetService(\"ReplicatedStorage\")",
                "local Net = require(ReplicatedStorage.Packages.Signet)",
                "type Config = Net.Config",
            ]
        );
        assert_eq!(
            injected.assumed_values.iter().collect::<Vec<_>>(),
            ["shop", "x"]
        );
        assert_eq!(injected.assumed_types.iter().collect::<Vec<_>>(), ["Foo"]);
    }

    #[test]
    fn names_the_block_defines_are_not_injected() {
        let p = prelude(PRELUDE);
        let injected = inject(&names("local Net = {}\nprint(Net.T)"), &globals(), &p);
        assert!(injected.lines.is_empty());
    }
}
