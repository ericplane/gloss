//! Instance-path requires in a block: `require(ReplicatedStorage.Shared.Net.Shop)`.

use std::collections::{BTreeSet, HashMap};

use gloss_syntax::full_moon::ast::{
    Call, Expression, FunctionArgs, FunctionCall, Index, LocalAssignment, Prefix, Suffix, Var,
    VarExpression,
};
use gloss_syntax::full_moon::node::Node;
use gloss_syntax::full_moon::tokenizer::{TokenReference, TokenType};
use gloss_syntax::full_moon::visitors::{Visit, Visitor};

use crate::scan::name;

/// One `require` of an instance path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Require {
    /// The DataModel path, root first: `["ReplicatedStorage", "Shared", "Net", "Shop"]`.
    pub path: Vec<String>,
    /// 1-based line of the `require`.
    pub line: usize,
}

/// The requires of a chunk, and the locals bound to each required module.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Requires {
    pub requires: Vec<Require>,
    /// Local name -> the module path its `local X = require(...)` binds.
    pub module_locals: HashMap<String, Vec<String>>,
}

/// Finds the instance-path requires in `node`, the chunk at `here`, given `services` as roots.
pub(crate) fn requires(
    node: &impl Visit,
    here: &[String],
    services: &BTreeSet<String>,
) -> Requires {
    let mut walker = Walker {
        here,
        services,
        instance_locals: HashMap::new(),
        found: Requires::default(),
    };
    node.visit(&mut walker);
    walker.found
}

struct Walker<'a> {
    here: &'a [String],
    services: &'a BTreeSet<String>,
    /// Locals bound to an instance: `local Shared = ReplicatedStorage.Shared`.
    instance_locals: HashMap<String, Vec<String>>,
    found: Requires,
}

impl Visitor for Walker<'_> {
    fn visit_local_assignment(&mut self, node: &LocalAssignment) {
        for (token, expression) in node.names().iter().zip(node.expressions().iter()) {
            let local = name(token);
            if let Some(path) = self.module_path(expression) {
                self.found.module_locals.insert(local.clone(), path);
                self.instance_locals.remove(&local);
            } else if let Some(path) = self.instance(expression) {
                self.instance_locals.insert(local, path);
            } else {
                self.instance_locals.remove(&local);
            }
        }
    }

    fn visit_function_call(&mut self, call: &FunctionCall) {
        if let Some(path) = self.require_call(call.prefix(), call.suffixes()) {
            let line = call.start_position().map_or(0, |p| p.line());
            self.found.requires.push(Require { path, line });
        }
    }

    /// `require(path).Server` is an index, not a call.
    fn visit_var_expression(&mut self, var: &VarExpression) {
        if let Some(path) = self.require_call(var.prefix(), var.suffixes()) {
            let line = var.start_position().map_or(0, |p| p.line());
            self.found.requires.push(Require { path, line });
        }
    }
}

impl Walker<'_> {
    /// `require(<instance path>)` with nothing after the call.
    fn module_path(&self, expression: &Expression) -> Option<Vec<String>> {
        match strip(expression) {
            Expression::FunctionCall(call) if call.suffixes().count() == 1 => {
                self.require_call(call.prefix(), call.suffixes())
            }
            _ => None,
        }
    }

    /// The path a `require(...)` loads, whatever follows the call.
    fn require_call<'s>(
        &self,
        prefix: &Prefix,
        mut suffixes: impl Iterator<Item = &'s Suffix>,
    ) -> Option<Vec<String>> {
        let Prefix::Name(callee) = prefix else {
            return None;
        };
        if name(callee) != "require" {
            return None;
        }
        let Some(Suffix::Call(Call::AnonymousCall(args))) = suffixes.next() else {
            return None;
        };
        let FunctionArgs::Parentheses { arguments, .. } = args.as_ref() else {
            return None;
        };
        let mut arguments = arguments.iter();
        let (Some(argument), None) = (arguments.next(), arguments.next()) else {
            return None;
        };
        self.instance(argument)
    }

    /// The DataModel path an expression names, if it is an instance path.
    fn instance(&self, expression: &Expression) -> Option<Vec<String>> {
        match strip(expression) {
            Expression::Var(Var::Name(token)) => self.root(token),
            Expression::Var(Var::Expression(var)) => self.chain(var.prefix(), var.suffixes()),
            Expression::FunctionCall(call) => self.chain(call.prefix(), call.suffixes()),
            _ => None,
        }
    }

    fn root(&self, token: &TokenReference) -> Option<Vec<String>> {
        let local = name(token);
        if let Some(path) = self.instance_locals.get(&local) {
            return Some(path.clone());
        }
        match local.as_str() {
            "game" => Some(Vec::new()),
            "script" => Some(self.here.to_vec()),
            "workspace" => Some(vec!["Workspace".to_owned()]),
            _ if self.services.contains(&local) => Some(vec![local]),
            _ => None,
        }
    }

    fn chain<'s>(
        &self,
        prefix: &Prefix,
        suffixes: impl Iterator<Item = &'s Suffix>,
    ) -> Option<Vec<String>> {
        let mut path = match prefix {
            Prefix::Name(token) => self.root(token)?,
            Prefix::Expression(expression) => self.instance(expression)?,
            _ => return None,
        };
        for suffix in suffixes {
            match suffix {
                Suffix::Index(Index::Dot { name: field, .. }) => {
                    let field = name(field);
                    if field == "Parent" {
                        path.pop()?;
                    } else {
                        path.push(field);
                    }
                }
                Suffix::Index(Index::Brackets { expression, .. }) => {
                    path.push(string_literal(strip(expression))?);
                }
                Suffix::Call(Call::MethodCall(method)) => {
                    let method_name = name(method.name());
                    let argument = single_string(method.args())?;
                    match method_name.as_str() {
                        "GetService" if path.is_empty() => path.push(argument),
                        "WaitForChild" | "FindFirstChild" => path.push(argument),
                        _ => return None,
                    }
                }
                _ => return None,
            }
        }
        Some(path)
    }
}

/// Looks through parentheses and type assertions.
fn strip(expression: &Expression) -> &Expression {
    let mut current = expression;
    for _ in 0..64 {
        current = match current {
            Expression::Parentheses { expression, .. } => expression,
            Expression::TypeAssertion { expression, .. } => expression,
            _ => return current,
        };
    }
    current
}

fn string_literal(expression: &Expression) -> Option<String> {
    match expression {
        Expression::String(token) => match token.token().token_type() {
            TokenType::StringLiteral { literal, .. } => Some(literal.to_string()),
            _ => None,
        },
        _ => None,
    }
}

fn single_string(args: &FunctionArgs) -> Option<String> {
    match args {
        FunctionArgs::String(token) => match token.token().token_type() {
            TokenType::StringLiteral { literal, .. } => Some(literal.to_string()),
            _ => None,
        },
        FunctionArgs::Parentheses { arguments, .. } => {
            let mut iter = arguments.iter();
            match (iter.next(), iter.next()) {
                (Some(first), None) => string_literal(strip(first)),
                _ => None,
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gloss_syntax::parse_source;

    fn found(code: &str, here: &str) -> Requires {
        let parsed = parse_source("b.luau", code.to_owned());
        assert!(parsed.is_ok(), "{:?}", parsed.errors);
        let here: Vec<String> = here.split('/').map(str::to_owned).collect();
        let services: BTreeSet<String> = ["ReplicatedStorage".to_owned()].into_iter().collect();
        requires(parsed.ast.nodes(), &here, &services)
    }

    fn paths(r: &Requires) -> Vec<(String, usize)> {
        r.requires
            .iter()
            .map(|q| (q.path.join("/"), q.line))
            .collect()
    }

    #[test]
    fn instance_paths() {
        let r = found(
            "local RS = game:GetService(\"ReplicatedStorage\")\n\
             local Shop = require(RS.Shared.Net.Shop)\n\
             local Shared = RS:WaitForChild(\"Shared\")\n\
             local combat = require(Shared.Net.Combat).Server\n\
             local types = require(script.Parent[\"Combat.types\"])\n\
             require(ReplicatedStorage.Packages.Signet)\n\
             require(game.ServerStorage.X)\n\
             local p = require(path.to.Fusion)",
            "ServerScriptService/Examples/a_L1",
        );
        assert_eq!(
            paths(&r),
            [
                ("ReplicatedStorage/Shared/Net/Shop".into(), 2),
                ("ReplicatedStorage/Shared/Net/Combat".into(), 4),
                ("ServerScriptService/Examples/Combat.types".into(), 5),
                ("ReplicatedStorage/Packages/Signet".into(), 6),
                ("ServerStorage/X".into(), 7),
            ]
        );
        assert_eq!(
            r.module_locals["Shop"].join("/"),
            "ReplicatedStorage/Shared/Net/Shop"
        );
        assert_eq!(
            r.module_locals["types"].join("/"),
            "ServerScriptService/Examples/Combat.types"
        );
        // `.Server` after the call: `combat` is not the module itself.
        assert!(!r.module_locals.contains_key("combat"));
    }
}
