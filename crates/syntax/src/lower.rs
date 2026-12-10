//! Lowering from the `full_moon` AST to [`FileSyntax`] in one pass. Type function bodies are
//! not lowered: they run in the type checker, not in the module.

use std::collections::HashMap;
use std::path::Path;

use full_moon::ast::luau::{IndexedTypeInfo, TypeDeclaration, TypeFieldKey as FmTypeFieldKey};
use full_moon::ast::luau::{TypeField as FmTypeField, TypeFunction as FmTypeFunction, TypeInfo};
use full_moon::ast::{
    Ast, Block, Call, Expression, Field, FunctionArgs, FunctionBody, FunctionCall, Index, LastStmt,
    Parameter, Prefix, Stmt, Suffix, TableConstructor, Var,
};
use full_moon::node::Node;
use full_moon::tokenizer::{Token, TokenReference, TokenType};
use full_moon::visitors::Visitor;

use crate::model::*;
use crate::print::{callback_type, generic_params, join_tokens, token_text, type_text};
use crate::SyntaxError;

/// Blocks and expressions nested deeper than this are not lowered further.
const MAX_NESTING: u32 = 160;

/// Lowers a parsed AST; `source` must be the text it was parsed from.
pub(crate) fn lower_ast(path: &Path, source: &str, ast: &Ast, errors: Vec<SyntaxError>) -> FileSyntax {
    let mut collector = CommentCollector::default();
    collector.visit_ast(ast);
    let mut comments = collector.comments;
    comments.sort_by_key(|(start, _)| *start);
    comments.dedup_by_key(|(start, _)| *start);
    let mut comment_at = HashMap::with_capacity(comments.len());
    let comments: Vec<Comment> = comments
        .into_iter()
        .enumerate()
        .map(|(index, (start, mut comment))| {
            comment.trailing = code_before(source, start);
            comment_at.insert(start, index);
            comment
        })
        .collect();

    let file_span = Span {
        start_line: 1,
        start_col: 1,
        end_line: count_lines(source),
        end_col: 1,
        start_byte: 0,
        end_byte: source.len(),
    };
    let mut lowerer = Lowerer {
        comments,
        comment_at,
        decls: Vec::new(),
        scopes: vec![Scope {
            parent: None,
            kind: ScopeKind::File,
            params: Vec::new(),
            locals: Vec::new(),
            returns: Vec::new(),
            span: file_span,
        }],
        current: 0,
        enclosing: Vec::new(),
        depth: 0,
        nesting: 0,
        module_return: None,
    };
    lowerer.block(ast.nodes(), 0, true);
    FileSyntax {
        path: path.to_path_buf(),
        decls: lowerer.decls,
        comments: lowerer.comments,
        scopes: lowerer.scopes,
        module_return: lowerer.module_return,
        errors,
    }
}

fn count_lines(source: &str) -> u32 {
    (source.bytes().filter(|&b| b == b'\n').count() + 1) as u32
}

/// True when something other than whitespace precedes byte `at` on its line.
fn code_before(source: &str, at: usize) -> bool {
    let Some(before) = source.get(..at) else { return false };
    let line_start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
    before.get(line_start..).is_some_and(|text| !text.trim().is_empty())
}

#[derive(Default)]
struct CommentCollector {
    /// (start byte, comment)
    comments: Vec<(usize, Comment)>,
}

impl CommentCollector {
    fn push(&mut self, token: &Token) {
        let start = token.start_position();
        let end = token.end_position();
        let (kind, text) = match token.token_type() {
            TokenType::MultiLineComment { blocks, comment } => (
                CommentKind::Block { level: *blocks },
                comment.as_str().replace("\r\n", "\n"),
            ),
            TokenType::SingleLineComment { comment } => {
                let raw = comment.as_str();
                let raw = raw.strip_suffix('\r').unwrap_or(raw);
                match raw.strip_prefix('-') {
                    Some(rest) if !rest.starts_with('-') => {
                        (CommentKind::TripleDash, rest.to_string())
                    }
                    _ => (CommentKind::DoubleDash, raw.to_string()),
                }
            }
            _ => return,
        };
        self.comments.push((
            start.bytes(),
            Comment {
                kind,
                text,
                start_line: start.line() as u32,
                end_line: (end.line().max(start.line())) as u32,
                trailing: false,
            },
        ));
    }
}

impl Visitor for CommentCollector {
    fn visit_single_line_comment(&mut self, token: &Token) {
        self.push(token);
    }

    fn visit_multi_line_comment(&mut self, token: &Token) {
        self.push(token);
    }
}

fn span_of(node: &impl Node) -> Span {
    match node.range() {
        Some((start, end)) => Span {
            start_line: start.line() as u32,
            start_col: start.character() as u32,
            end_line: end.line() as u32,
            end_col: end.character() as u32,
            start_byte: start.bytes(),
            end_byte: end.bytes(),
        },
        None => Span::default(),
    }
}

fn line_of(node: &impl Node) -> u32 {
    node.start_position().map(|p| p.line() as u32).unwrap_or(0)
}

/// The contents of a string literal token.
fn string_literal(token: &TokenReference) -> String {
    match token.token().token_type() {
        TokenType::StringLiteral { literal, .. } => literal.as_str().to_string(),
        _ => token_text(token),
    }
}

fn field_value(base: Value, name: String) -> Value {
    match base {
        Value::Path(mut path) => {
            path.fields.push(name);
            Value::Path(path)
        }
        other => Value::Index { base: Box::new(other), field: name },
    }
}

fn child_hint(hint: Option<&str>, key: &str) -> String {
    match hint {
        Some(hint) => format!("{hint}.{key}"),
        None => key.to_string(),
    }
}

struct Lowerer {
    comments: Vec<Comment>,
    /// Comment start byte -> index in `comments`.
    comment_at: HashMap<usize, usize>,
    decls: Vec<Decl>,
    scopes: Vec<Scope>,
    current: ScopeId,
    enclosing: Vec<String>,
    depth: u32,
    nesting: u32,
    module_return: Option<Return>,
}

impl Lowerer {
    fn leading_for(&self, node: &impl Node) -> Leading {
        match node.tokens().next() {
            Some(first) => self.leading_before(first),
            None => Leading::default(),
        }
    }

    fn leading_before(&self, token: &TokenReference) -> Leading {
        let mut first: Option<usize> = None;
        let mut last: Option<usize> = None;
        for trivia in token.leading_trivia() {
            if !matches!(
                trivia.token_type(),
                TokenType::SingleLineComment { .. } | TokenType::MultiLineComment { .. }
            ) {
                continue;
            }
            if let Some(&index) = self.comment_at.get(&trivia.start_position().bytes()) {
                first = Some(first.map_or(index, |f| f.min(index)));
                last = Some(last.map_or(index, |l| l.max(index)));
            }
        }
        let (Some(first), Some(last)) = (first, last) else { return Leading::default() };
        let range = first..last + 1;
        let Some(run) = self.comments.get(range.clone()) else { return Leading::default() };
        let token_line = token.token().start_position().line() as u32;
        let blank_line_after = run.last().is_some_and(|c| token_line > c.end_line + 1);
        let blank_line_inside = run.windows(2).any(|w| w[1].start_line > w[0].end_line + 1);
        Leading { comments: range, blank_line_after, blank_line_inside }
    }

    fn push_scope(&mut self, kind: ScopeKind, params: Vec<String>, span: Span) -> ScopeId {
        let id = self.scopes.len();
        self.scopes.push(Scope {
            parent: Some(self.current),
            kind,
            params,
            locals: Vec::new(),
            returns: Vec::new(),
            span,
        });
        id
    }

    fn function_scope_of(&self, mut scope: ScopeId) -> ScopeId {
        let mut guard = 0;
        while let Some(s) = self.scopes.get(scope) {
            if !matches!(s.kind, ScopeKind::Block) {
                return scope;
            }
            match s.parent {
                Some(parent) if guard < self.scopes.len() => {
                    scope = parent;
                    guard += 1;
                }
                _ => break,
            }
        }
        0
    }

    fn push_decl(&mut self, kind: DeclKind, span: Span, leading: Leading) -> DeclId {
        let id = self.decls.len();
        self.decls.push(Decl {
            kind,
            span,
            leading,
            depth: self.depth,
            scope: self.current,
            enclosing: self.enclosing.clone(),
        });
        id
    }

    fn register_local(&mut self, decl: DeclId) {
        if let Some(scope) = self.scopes.get_mut(self.current) {
            scope.locals.push(decl);
        }
    }

    /// Lowers `block` as the body of `scope`. `file` marks the chunk itself.
    fn block(&mut self, block: &Block, scope: ScopeId, file: bool) {
        if self.depth > MAX_NESTING {
            return;
        }
        let saved = self.current;
        self.current = scope;
        for stmt in block.stmts() {
            self.stmt(stmt);
        }
        if let Some(LastStmt::Return(ret)) = block.last_stmt() {
            let span = span_of(ret);
            let values = ret.returns().iter().map(|e| self.value(e, None)).collect();
            let leading = self.leading_for(ret);
            let ret = Return { values, line: span.start_line, scope, span, leading };
            let owner = self.function_scope_of(scope);
            if let Some(owner) = self.scopes.get_mut(owner) {
                owner.returns.push(ret.clone());
            }
            if file {
                self.module_return = Some(ret);
            }
        }
        self.current = saved;
    }

    /// Lowers a nested control-flow block in a new scope.
    fn child_block(&mut self, block: &Block, params: Vec<String>, span: Span) {
        let scope = self.push_scope(ScopeKind::Block, params, span);
        self.depth += 1;
        self.block(block, scope, false);
        self.depth -= 1;
    }

    fn stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::LocalAssignment(local) => {
                let names: Vec<String> = local.names().iter().map(token_text).collect();
                let types: Vec<Option<String>> = local
                    .type_specifiers()
                    .map(|spec| spec.map(|s| type_text(s.type_info())))
                    .collect();
                let exprs: Vec<&Expression> = local.expressions().iter().collect();
                self.locals(stmt, &names, &types, &exprs, false);
            }
            Stmt::ConstAssignment(local) => {
                let names: Vec<String> = local.names().iter().map(token_text).collect();
                let types: Vec<Option<String>> = local
                    .type_specifiers()
                    .map(|spec| spec.map(|s| type_text(s.type_info())))
                    .collect();
                let exprs: Vec<&Expression> = local.expressions().iter().collect();
                self.locals(stmt, &names, &types, &exprs, true);
            }
            Stmt::LocalFunction(function) => {
                let attributes = function.attributes().map(|a| token_text(a.name())).collect();
                let path = NamePath::new(token_text(function.name()));
                self.function_decl(stmt, path, false, true, function.body(), attributes);
            }
            Stmt::ConstFunction(function) => {
                let attributes = function.attributes().map(|a| token_text(a.name())).collect();
                let path = NamePath::new(token_text(function.name()));
                self.function_decl(stmt, path, false, true, function.body(), attributes);
            }
            Stmt::FunctionDeclaration(function) => {
                let attributes = function.attributes().map(|a| token_text(a.name())).collect();
                let name = function.name();
                let mut segments = name.names().iter().map(token_text);
                let mut path = NamePath::new(segments.next().unwrap_or_default());
                path.fields.extend(segments);
                let is_method = match name.method_name() {
                    Some(method) => {
                        path.fields.push(token_text(method));
                        true
                    }
                    None => false,
                };
                self.function_decl(stmt, path, is_method, false, function.body(), attributes);
            }
            Stmt::Assignment(assignment) => {
                let targets: Vec<Option<NamePath>> =
                    assignment.variables().iter().map(|v| self.var_path(v)).collect();
                let exprs: Vec<&Expression> = assignment.expressions().iter().collect();
                self.assigns(stmt, &targets, &exprs);
            }
            Stmt::FunctionCall(call) => self.call_stmt(stmt, call),
            Stmt::Do(block) => self.child_block(block.block(), Vec::new(), span_of(block.as_ref())),
            Stmt::If(branch) => {
                let mut params = Vec::new();
                if let Some(binding) = branch.binding() {
                    params.push(token_text(binding.name()));
                }
                self.value(branch.condition(), None);
                self.child_block(branch.block(), params, span_of(branch.block()));
                if let Some(else_ifs) = branch.else_if() {
                    for else_if in else_ifs {
                        let mut params = Vec::new();
                        if let Some(binding) = else_if.binding() {
                            params.push(token_text(binding.name()));
                        }
                        self.value(else_if.condition(), None);
                        self.child_block(else_if.block(), params, span_of(else_if.block()));
                    }
                }
                if let Some(block) = branch.else_block() {
                    self.child_block(block, Vec::new(), span_of(block));
                }
            }
            Stmt::While(while_loop) => {
                let mut params = Vec::new();
                if let Some(binding) = while_loop.binding() {
                    params.push(token_text(binding.name()));
                }
                self.value(while_loop.condition(), None);
                self.child_block(while_loop.block(), params, span_of(while_loop.as_ref()));
            }
            Stmt::Repeat(repeat) => {
                self.child_block(repeat.block(), Vec::new(), span_of(repeat.as_ref()));
                self.value(repeat.until(), None);
            }
            Stmt::NumericFor(for_loop) => {
                self.value(for_loop.start(), None);
                self.value(for_loop.end(), None);
                if let Some(step) = for_loop.step() {
                    self.value(step, None);
                }
                let params = vec![token_text(for_loop.index_variable())];
                self.child_block(for_loop.block(), params, span_of(for_loop.as_ref()));
            }
            Stmt::GenericFor(for_loop) => {
                for expr in for_loop.expressions().iter() {
                    self.value(expr, None);
                }
                let params = for_loop.names().iter().map(token_text).collect();
                self.child_block(for_loop.block(), params, span_of(for_loop.as_ref()));
            }
            Stmt::CompoundAssignment(compound) => {
                self.value(compound.rhs(), None);
            }
            Stmt::ExportedTypeDeclaration(exported) => {
                self.type_alias(stmt, exported.type_declaration(), true);
            }
            Stmt::TypeDeclaration(declaration) => self.type_alias(stmt, declaration, false),
            Stmt::ExportedTypeFunction(exported) => {
                self.type_function(stmt, exported.type_function(), true);
            }
            Stmt::TypeFunction(function) => self.type_function(stmt, function, false),
            _ => {}
        }
    }

    fn locals(
        &mut self,
        stmt: &Stmt,
        names: &[String],
        types: &[Option<String>],
        exprs: &[&Expression],
        is_const: bool,
    ) {
        let span = span_of(stmt);
        let leading = self.leading_for(stmt);
        // Reserve the declarations first so they precede anything nested in the values.
        let ids: Vec<DeclId> = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let kind = DeclKind::Local(LocalDecl {
                    name: name.clone(),
                    type_text: types.get(i).cloned().flatten(),
                    value: None,
                    result_index: 0,
                    is_const,
                });
                self.push_decl(kind, span, leading.clone())
            })
            .collect();
        let hint = names.first().map(String::as_str);
        let values: Vec<Value> = exprs
            .iter()
            .enumerate()
            .map(|(i, e)| self.value(e, if i == 0 && names.len() == 1 { hint } else { None }))
            .collect();
        for (i, &id) in ids.iter().enumerate() {
            let (value, result_index) = spread(&values, i);
            if let Some(Decl { kind: DeclKind::Local(local), .. }) = self.decls.get_mut(id) {
                local.value = value;
                local.result_index = result_index;
            }
            self.register_local(id);
        }
    }

    fn assigns(&mut self, stmt: &Stmt, targets: &[Option<NamePath>], exprs: &[&Expression]) {
        let span = span_of(stmt);
        let leading = self.leading_for(stmt);
        let ids: Vec<Option<DeclId>> = targets
            .iter()
            .map(|target| {
                target.as_ref().map(|target| {
                    let kind = DeclKind::Assign(AssignDecl {
                        target: target.clone(),
                        value: None,
                        result_index: 0,
                    });
                    self.push_decl(kind, span, leading.clone())
                })
            })
            .collect();
        let hint = match targets {
            [Some(target)] => Some(target.to_string()),
            _ => None,
        };
        let values: Vec<Value> = exprs
            .iter()
            .enumerate()
            .map(|(i, e)| self.value(e, if i == 0 { hint.as_deref() } else { None }))
            .collect();
        for (i, id) in ids.iter().enumerate() {
            let Some(id) = id else { continue };
            let (value, result_index) = spread(&values, i);
            if let Some(Decl { kind: DeclKind::Assign(assign), .. }) = self.decls.get_mut(*id) {
                assign.value = value;
                assign.result_index = result_index;
            }
        }
    }

    fn call_stmt(&mut self, stmt: &Stmt, call: &FunctionCall) {
        let is_setmetatable = matches!(call.prefix(), Prefix::Name(name) if token_text(name) == "setmetatable")
            && call.suffixes().count() == 1;
        if !is_setmetatable {
            self.call_value(call, None);
            return;
        }
        let span = span_of(stmt);
        let leading = self.leading_for(stmt);
        let placeholder = DeclKind::SetMetatable(SetMetatableDecl {
            target: Value::Other("nil"),
            metatable: Value::Other("nil"),
        });
        let id = self.push_decl(placeholder, span, leading);
        if let Value::SetMetatable { target, metatable } = self.call_value(call, None)
            && let Some(decl) = self.decls.get_mut(id)
        {
            decl.kind = DeclKind::SetMetatable(SetMetatableDecl {
                target: *target,
                metatable: *metatable,
            });
        }
    }

    fn function_decl(
        &mut self,
        stmt: &Stmt,
        path: NamePath,
        is_method: bool,
        is_local: bool,
        body: &FunctionBody,
        attributes: Vec<String>,
    ) {
        let span = span_of(stmt);
        let leading = self.leading_for(stmt);
        let display = display_function_path(&path, is_method);
        let placeholder = DeclKind::Function(FunctionDecl {
            path: path.clone(),
            is_method,
            is_local,
            sig: FunctionSig::default(),
            signature_text: String::new(),
            attributes: Vec::new(),
        });
        let id = self.push_decl(placeholder, span, leading);
        if is_local {
            self.register_local(id);
        }
        let sig = self.function_body(body, &display, is_method, span);
        let head = if is_local {
            format!("local function {display}")
        } else {
            format!("function {display}")
        };
        let signature_text = sig.render(&head);
        if let Some(decl) = self.decls.get_mut(id) {
            decl.kind = DeclKind::Function(FunctionDecl {
                path,
                is_method,
                is_local,
                sig,
                signature_text,
                attributes,
            });
        }
    }

    /// Reads a function's signature and lowers its body in a new scope.
    fn function_body(&mut self, body: &FunctionBody, name: &str, implicit_self: bool, span: Span) -> FunctionSig {
        let mut sig = signature(body, span.start_line);
        let mut params = Vec::with_capacity(sig.params.len() + 1);
        if implicit_self {
            params.push("self".to_string());
        }
        params.extend(sig.params.iter().map(|p| p.name.clone()));
        let scope = self.push_scope(ScopeKind::Function { name: name.to_string() }, params, span);
        sig.body_scope = scope;
        self.enclosing.push(name.to_string());
        self.depth += 1;
        self.block(body.block(), scope, false);
        self.depth -= 1;
        self.enclosing.pop();
        sig
    }

    fn type_alias(&mut self, stmt: &Stmt, declaration: &TypeDeclaration, exported: bool) {
        let body = declaration.type_definition();
        let fields = match body {
            TypeInfo::Table { fields, .. } => {
                Some(fields.iter().map(|field| self.type_field(field)).collect())
            }
            _ => None,
        };
        let alias = TypeAliasDecl {
            name: token_text(declaration.type_name()),
            exported,
            generics: declaration.generics().map(|g| generic_params(g, 0)).unwrap_or_default(),
            type_text: type_text(body),
            fields,
            reference: type_reference(body),
        };
        let leading = self.leading_for(stmt);
        self.push_decl(DeclKind::TypeAlias(alias), span_of(stmt), leading);
    }

    fn type_field(&self, field: &FmTypeField) -> TypeField {
        let key = match field.key() {
            FmTypeFieldKey::Name(name) => TypeFieldKey::Name(token_text(name)),
            FmTypeFieldKey::IndexSignature { inner, .. } => TypeFieldKey::Index(type_text(inner)),
            other => TypeFieldKey::Index(join_tokens(other.tokens())),
        };
        let access = field.access().map(|token| {
            if token_text(token) == "write" { Access::Write } else { Access::Read }
        });
        TypeField {
            key,
            access,
            type_text: type_text(field.value()),
            callback: callback_type(field.value()),
            leading: self.leading_for(field),
            line: line_of(field),
        }
    }

    fn type_function(&mut self, stmt: &Stmt, function: &FmTypeFunction, exported: bool) {
        let span = span_of(stmt);
        let name = token_text(function.function_name());
        let mut sig = signature(function.function_body(), span.start_line);
        let params = sig.params.iter().map(|p| p.name.clone()).collect();
        sig.body_scope = self.push_scope(
            ScopeKind::Function { name: format!("type function {name}") },
            params,
            span,
        );
        let head = format!("{}type function {name}", if exported { "export " } else { "" });
        let signature_text = sig.render(&head);
        let leading = self.leading_for(stmt);
        let kind = DeclKind::TypeFunction(TypeFunctionDecl { name, exported, sig, signature_text });
        self.push_decl(kind, span, leading);
    }

    /// The name path of an assignment target, or `None` for `a[i]`, `f().x`.
    fn var_path(&mut self, var: &Var) -> Option<NamePath> {
        match var {
            Var::Name(name) => Some(NamePath::new(token_text(name))),
            Var::Expression(expression) => {
                let Prefix::Name(root) = expression.prefix() else {
                    // Lower the prefix for nested functions, then give up on the path.
                    self.chain(expression.prefix(), expression.suffixes(), None);
                    return None;
                };
                let mut path = NamePath::new(token_text(root));
                for suffix in expression.suffixes() {
                    match suffix {
                        Suffix::Index(Index::Dot { name, .. }) => path.fields.push(token_text(name)),
                        Suffix::Index(Index::Brackets { expression, .. }) => {
                            match self.value(expression, None) {
                                Value::String(key) => path.fields.push(key),
                                _ => return None,
                            }
                        }
                        _ => return None,
                    }
                }
                Some(path)
            }
            _ => None,
        }
    }

    fn value(&mut self, expression: &Expression, hint: Option<&str>) -> Value {
        if self.nesting > MAX_NESTING {
            return Value::Other("expression");
        }
        self.nesting += 1;
        let value = self.value_inner(expression, hint);
        self.nesting -= 1;
        value
    }

    fn value_inner(&mut self, expression: &Expression, hint: Option<&str>) -> Value {
        match expression {
            Expression::Parentheses { expression, .. } => self.value(expression, hint),
            Expression::Function(function) => {
                let span = span_of(function.as_ref());
                let name = match hint {
                    Some(hint) => hint.to_string(),
                    None => format!("function@{}", span.start_line),
                };
                Value::Function(Box::new(self.function_body(function.body(), &name, false, span)))
            }
            Expression::FunctionCall(call) => self.call_value(call, hint),
            Expression::TableConstructor(table) => Value::Table(self.table(table, hint)),
            Expression::String(token) => Value::String(string_literal(token)),
            Expression::TypeAssertion { expression, type_assertion } => Value::Cast {
                value: Box::new(self.value(expression, hint)),
                type_text: type_text(type_assertion.cast_to()),
            },
            Expression::Var(var) => match var {
                Var::Name(name) => Value::Path(NamePath::new(token_text(name))),
                Var::Expression(expression) => {
                    self.chain(expression.prefix(), expression.suffixes(), hint)
                }
                _ => Value::Other("expression"),
            },
            Expression::IfExpression(branch) => {
                self.value(branch.condition(), None);
                let mut branches = vec![self.value(branch.if_expression(), hint)];
                if let Some(else_ifs) = branch.else_if_expressions() {
                    for else_if in else_ifs {
                        self.value(else_if.condition(), None);
                        branches.push(self.value(else_if.expression(), hint));
                    }
                }
                branches.push(self.value(branch.else_expression(), hint));
                Value::Choice(branches)
            }
            Expression::Number(_) => Value::Other("number"),
            Expression::Symbol(token) => match token_text(token).as_str() {
                "nil" => Value::Other("nil"),
                "true" | "false" => Value::Other("boolean"),
                "..." => Value::Other("vararg"),
                _ => Value::Other("symbol"),
            },
            Expression::BinaryOperator { lhs, rhs, .. } => {
                self.value(lhs, None);
                self.value(rhs, None);
                Value::Other("operator")
            }
            Expression::UnaryOperator { expression, .. } => {
                self.value(expression, None);
                Value::Other("operator")
            }
            Expression::InterpolatedString(string) => {
                for expression in string.expressions() {
                    self.value(expression, None);
                }
                Value::Other("string")
            }
            _ => Value::Other("expression"),
        }
    }

    fn call_value(&mut self, call: &FunctionCall, hint: Option<&str>) -> Value {
        self.chain(call.prefix(), call.suffixes(), hint)
    }

    fn chain<'a>(
        &mut self,
        prefix: &Prefix,
        suffixes: impl Iterator<Item = &'a Suffix>,
        hint: Option<&str>,
    ) -> Value {
        let mut current = match prefix {
            Prefix::Name(name) => Value::Path(NamePath::new(token_text(name))),
            Prefix::Expression(expression) => self.value(expression, None),
            _ => Value::Other("expression"),
        };
        for suffix in suffixes {
            current = match suffix {
                Suffix::Index(Index::Dot { name, .. }) => field_value(current, token_text(name)),
                Suffix::Index(Index::Brackets { expression, .. }) => {
                    match self.value(expression, None) {
                        Value::String(key) => field_value(current, key),
                        _ => Value::Other("index"),
                    }
                }
                Suffix::Call(Call::AnonymousCall(args)) => {
                    let line = line_of(args.as_ref());
                    self.make_call(current, None, args, hint, line)
                }
                Suffix::Call(Call::MethodCall(method)) => {
                    let line = line_of(method.as_ref());
                    let name = token_text(method.name());
                    self.make_call(current, Some(name), method.args(), hint, line)
                }
                _ => current, // type instantiation `f<<T>>`
            };
        }
        current
    }

    fn make_call(
        &mut self,
        callee: Value,
        method: Option<String>,
        args: &FunctionArgs,
        hint: Option<&str>,
        line: u32,
    ) -> Value {
        let is_plain = |name: &str| {
            method.is_none()
                && matches!(&callee, Value::Path(path) if path.fields.is_empty() && path.root == name)
        };
        // The metatable of `setmetatable(x, { __call = function ... })` inherits the hint.
        let arg_hint = if is_plain("setmetatable") { hint } else { None };
        let mut values: Vec<Value> = match args {
            FunctionArgs::Parentheses { arguments, .. } => arguments
                .iter()
                .enumerate()
                .map(|(i, argument)| self.value(argument, if i == 1 { arg_hint } else { None }))
                .collect(),
            FunctionArgs::String(token) => vec![Value::String(string_literal(token))],
            FunctionArgs::TableConstructor(table) => vec![Value::Table(self.table(table, None))],
            _ => Vec::new(),
        };
        if is_plain("require") {
            let argument = if values.is_empty() { Value::Other("nil") } else { values.swap_remove(0) };
            return Value::Require(Box::new(argument));
        }
        if is_plain("setmetatable") {
            let mut values = values.into_iter();
            let target = values.next().unwrap_or(Value::Other("nil"));
            let metatable = values.next().unwrap_or(Value::Other("nil"));
            return Value::SetMetatable { target: Box::new(target), metatable: Box::new(metatable) };
        }
        Value::Call(Box::new(CallValue { callee, method, args: values, line }))
    }

    fn table(&mut self, table: &TableConstructor, hint: Option<&str>) -> Vec<TableField> {
        let mut fields = Vec::new();
        let mut position = 0u32;
        for field in table.fields().iter() {
            let leading = self.leading_for(field);
            let line = line_of(field);
            let (key, value) = match field {
                Field::NameKey { key, value, .. } => {
                    let key = token_text(key);
                    let hint = child_hint(hint, &key);
                    let value = self.value(value, Some(&hint));
                    (FieldKey::Name(key), value)
                }
                Field::ExpressionKey { key, value, .. } => {
                    let key = match self.value(key, None) {
                        Value::String(name) => FieldKey::Name(name),
                        _ => FieldKey::Expr(join_tokens(key.tokens())),
                    };
                    let hint = match &key {
                        FieldKey::Name(name) => Some(child_hint(hint, name)),
                        _ => None,
                    };
                    let value = self.value(value, hint.as_deref());
                    (key, value)
                }
                Field::NoKey(value) => {
                    position += 1;
                    (FieldKey::Positional(position), self.value(value, None))
                }
                _ => continue,
            };
            fields.push(TableField { key, value, leading, line });
        }
        fields
    }
}

/// The value the `i`th target of `a, b = x, f()` receives, and which result of it.
fn spread(values: &[Value], i: usize) -> (Option<Value>, u32) {
    if let Some(value) = values.get(i) {
        return (Some(value.clone()), 0);
    }
    match values.last() {
        Some(last @ (Value::Call(_) | Value::Require(_) | Value::Other("vararg"))) => {
            let extra = i.saturating_sub(values.len().saturating_sub(1));
            (Some(last.clone()), extra as u32)
        }
        _ => (None, 0),
    }
}

/// Parameters, generics and annotations of a function, without its body.
fn signature(body: &FunctionBody, line: u32) -> FunctionSig {
    let types: Vec<Option<String>> = body
        .type_specifiers()
        .map(|spec| spec.map(|s| type_text(s.type_info())))
        .collect();
    let mut params = Vec::new();
    let mut varargs = None;
    for (i, parameter) in body.parameters().iter().enumerate() {
        let type_text = types.get(i).cloned().flatten();
        match parameter {
            Parameter::Name(name) => params.push(Param { name: token_text(name), type_text }),
            Parameter::Ellipsis(_) => varargs = Some(VarArgs { type_text }),
            _ => {}
        }
    }
    FunctionSig {
        generics: body.generics().map(|g| generic_params(g, 0)).unwrap_or_default(),
        params,
        varargs,
        return_type: body.return_type().map(|spec| type_text(spec.type_info())),
        body_scope: 0,
        line,
    }
}

/// `Types.X<A>`, `X<A>` or `X` as a reference; anything else is `None`.
fn type_reference(ty: &TypeInfo) -> Option<TypeReference> {
    match ty {
        TypeInfo::Module { module, type_info, .. } => match type_info.as_ref() {
            IndexedTypeInfo::Basic(name) => Some(TypeReference {
                module: Some(token_text(module)),
                name: token_text(name),
                args: Vec::new(),
            }),
            IndexedTypeInfo::Generic { base, generics, .. } => Some(TypeReference {
                module: Some(token_text(module)),
                name: token_text(base),
                args: generics.iter().map(type_text).collect(),
            }),
            _ => None,
        },
        TypeInfo::Basic(name) => Some(TypeReference {
            module: None,
            name: token_text(name),
            args: Vec::new(),
        }),
        TypeInfo::Generic { base, generics, .. } => Some(TypeReference {
            module: None,
            name: token_text(base),
            args: generics.iter().map(type_text).collect(),
        }),
        _ => None,
    }
}
