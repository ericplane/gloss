//! The names a block uses and declares, for deciding what context to inject.
//! Flow-insensitive on purpose: a name declared anywhere in the block counts as declared.

use std::collections::{BTreeMap, BTreeSet};

use gloss_syntax::full_moon::ast::luau::{
    ConstAssignment, ConstFunction, GenericDeclarationParameter, GenericParameterInfo,
    IndexedTypeInfo, TypeDeclaration, TypeFunction, TypeInfo,
};
use gloss_syntax::full_moon::ast::{
    FunctionDeclaration, GenericFor, LocalAssignment, LocalFunction, NumericFor, Parameter, Prefix,
    Var,
};
use gloss_syntax::full_moon::tokenizer::TokenReference;
use gloss_syntax::full_moon::visitors::{Visit, Visitor};

pub(crate) fn name(token: &TokenReference) -> String {
    token.token().to_string()
}

/// Names used and declared by a piece of code.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Names {
    pub values_used: BTreeSet<String>,
    pub values_declared: BTreeSet<String>,
    /// Names read in their own `local x = <expr>` initializer, before they are in scope.
    pub self_refs: BTreeSet<String>,
    /// Type names used, with the largest number of type arguments seen.
    pub types_used: BTreeMap<String, usize>,
    pub types_declared: BTreeSet<String>,
    /// `Alias.Type` references, which a stub for `Alias`'s module must export, with their arity.
    pub module_types: BTreeMap<(String, String), usize>,
    /// Inside a type function body, which runs in the type checker's own environment.
    type_function_depth: usize,
}

impl Names {
    pub fn of(node: &impl Visit) -> Names {
        let mut names = Names::default();
        node.visit(&mut names);
        names
    }

    /// Values the code uses without declaring them (including self references).
    pub fn free_values(&self) -> BTreeSet<String> {
        let mut free: BTreeSet<String> = self
            .values_used
            .difference(&self.values_declared)
            .cloned()
            .collect();
        free.extend(self.self_refs.iter().cloned());
        free
    }

    /// Types the code uses without declaring them, with their largest arity.
    pub fn free_types(&self) -> BTreeMap<String, usize> {
        self.types_used
            .iter()
            .filter(|(name, _)| !self.types_declared.contains(*name))
            .map(|(name, arity)| (name.clone(), *arity))
            .collect()
    }

    fn active(&self) -> bool {
        self.type_function_depth == 0
    }

    fn use_type(&mut self, name: String, arity: usize) {
        let entry = self.types_used.entry(name).or_insert(0);
        *entry = (*entry).max(arity);
    }
}

impl Visitor for Names {
    fn visit_local_assignment(&mut self, node: &LocalAssignment) {
        if !self.active() {
            return;
        }
        let declared: BTreeSet<String> = node.names().iter().map(name).collect();
        let mut inner = Names::default();
        for expression in node.expressions() {
            expression.visit(&mut inner);
        }
        self.self_refs
            .extend(inner.values_used.intersection(&declared).cloned());
        self.values_declared.extend(declared);
    }

    fn visit_const_assignment(&mut self, node: &ConstAssignment) {
        if self.active() {
            self.values_declared.extend(node.names().iter().map(name));
        }
    }

    fn visit_local_function(&mut self, node: &LocalFunction) {
        if self.active() {
            self.values_declared.insert(name(node.name()));
        }
    }

    fn visit_const_function(&mut self, node: &ConstFunction) {
        if self.active() {
            self.values_declared.insert(name(node.name()));
        }
    }

    fn visit_function_declaration(&mut self, node: &FunctionDeclaration) {
        if !self.active() {
            return;
        }
        let names: Vec<&TokenReference> = node.name().names().iter().collect();
        if let Some(first) = names.first() {
            if names.len() == 1 && node.name().method_name().is_none() {
                // `function foo()` defines a global.
                self.values_declared.insert(name(first));
            } else {
                // `function a.b()` and `function a:b()` use `a`.
                self.values_used.insert(name(first));
            }
        }
    }

    fn visit_parameter(&mut self, node: &Parameter) {
        if let (true, Parameter::Name(token)) = (self.active(), node) {
            self.values_declared.insert(name(token));
        }
    }

    fn visit_numeric_for(&mut self, node: &NumericFor) {
        if self.active() {
            self.values_declared.insert(name(node.index_variable()));
        }
    }

    fn visit_generic_for(&mut self, node: &GenericFor) {
        if self.active() {
            self.values_declared.extend(node.names().iter().map(name));
        }
    }

    fn visit_var(&mut self, node: &Var) {
        if let (true, Var::Name(token)) = (self.active(), node) {
            self.values_used.insert(name(token));
        }
    }

    fn visit_prefix(&mut self, node: &Prefix) {
        if let (true, Prefix::Name(token)) = (self.active(), node) {
            self.values_used.insert(name(token));
        }
    }

    fn visit_type_info(&mut self, node: &TypeInfo) {
        if !self.active() {
            return;
        }
        match node {
            TypeInfo::Basic(token) => self.use_type(name(token), 0),
            TypeInfo::Generic { base, generics, .. } => self.use_type(name(base), generics.len()),
            // `Net.Config` needs a local `Net` bound to a require.
            TypeInfo::Module {
                module, type_info, ..
            } => {
                self.values_used.insert(name(module));
                let base = match type_info.as_ref() {
                    IndexedTypeInfo::Basic(token) => Some((name(token), 0)),
                    IndexedTypeInfo::Generic { base, generics, .. } => {
                        Some((name(base), generics.len()))
                    }
                    _ => None,
                };
                if let Some((base, arity)) = base {
                    let entry = self.module_types.entry((name(module), base)).or_insert(0);
                    *entry = (*entry).max(arity);
                }
            }
            _ => {}
        }
    }

    fn visit_type_declaration(&mut self, node: &TypeDeclaration) {
        if self.active() {
            self.types_declared.insert(name(node.type_name()));
        }
    }

    fn visit_generic_declaration_parameter(&mut self, node: &GenericDeclarationParameter) {
        if !self.active() {
            return;
        }
        match node.parameter() {
            GenericParameterInfo::Name(token) => {
                self.types_declared.insert(name(token));
            }
            GenericParameterInfo::Variadic { name: token, .. } => {
                self.types_declared.insert(name(token));
            }
            _ => {}
        }
    }

    fn visit_type_function(&mut self, node: &TypeFunction) {
        if self.active() {
            self.types_declared.insert(name(node.function_name()));
        }
        self.type_function_depth += 1;
    }

    fn visit_type_function_end(&mut self, _node: &TypeFunction) {
        self.type_function_depth = self.type_function_depth.saturating_sub(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gloss_syntax::parse_source;

    fn names(code: &str) -> Names {
        let parsed = parse_source("t.luau", code.to_owned());
        assert!(parsed.is_ok(), "{:?}", parsed.errors);
        Names::of(parsed.ast.nodes())
    }

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn free_values_and_types() {
        let n = names(
            "local data = Data.WaitForData(player)\n\
             local function f(x: Net.Config, y: Foo<number>): Bar return x end\n\
             for i, v in pairs(t) do print(i, v, z) end\n\
             function g() return h end\n\
             function Mod.helper() end\n\
             type Local = { a: Local }",
        );
        assert_eq!(
            n.free_values(),
            set(&[
                "Data", "Mod", "Net", "h", "pairs", "player", "print", "t", "z"
            ])
        );
        let free_types = n.free_types();
        assert_eq!(
            free_types.keys().cloned().collect::<BTreeSet<_>>(),
            set(&["Bar", "Foo", "number"])
        );
        assert_eq!(free_types["Foo"], 1);
        assert_eq!(
            n.module_types.keys().collect::<Vec<_>>(),
            [&("Net".to_owned(), "Config".to_owned())]
        );
    }

    #[test]
    fn self_references_count_as_free() {
        let n = names("local data = data or {}");
        assert!(n.free_values().contains("data"));
    }

    #[test]
    fn generics_and_type_functions_are_declared() {
        let n = names(
            "local function id<T>(x: T): T return x end\n\
             type function Keys(t) return types.singleton(1) end\n\
             local k: Keys<{ a: number }>",
        );
        assert!(n.free_types().keys().all(|t| t == "number"));
        // `types` inside the type function is not a free value of the block.
        assert!(!n.free_values().contains("types"));
    }
}
