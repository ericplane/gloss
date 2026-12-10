//! The lowered, parser-independent view of one Luau file, as plain data.
//! Lines and columns are 1-based; byte offsets into the source are 0-based.

use std::fmt;
use std::ops::Range;
use std::path::PathBuf;

use crate::SyntaxError;

/// Index into [`FileSyntax::decls`].
pub type DeclId = usize;
/// Index into [`FileSyntax::scopes`]. Scope 0 is always the file scope.
pub type ScopeId = usize;

/// The lowered view of one file.
#[derive(Debug, Clone, Default)]
pub struct FileSyntax {
    pub path: PathBuf,
    /// Declarations at every depth, in source order (a function before those in its body).
    pub decls: Vec<Decl>,
    /// Every comment in the file, directives included, in source order.
    pub comments: Vec<Comment>,
    /// Lexical scopes. `scopes[0]` is the file.
    pub scopes: Vec<Scope>,
    /// The top-level `return` of the chunk, if any.
    pub module_return: Option<Return>,
    /// Parse errors. When non-empty the declarations are a best-effort recovery.
    pub errors: Vec<SyntaxError>,
}

impl FileSyntax {
    /// The comments a [`Leading`] run points at.
    pub fn comments_of(&self, leading: &Leading) -> &[Comment] {
        self.comments.get(leading.comments.clone()).unwrap_or(&[])
    }

    /// The leading comments of a declaration.
    pub fn leading_comments(&self, decl: DeclId) -> &[Comment] {
        match self.decls.get(decl) {
            Some(decl) => self.comments_of(&decl.leading),
            None => &[],
        }
    }

    /// Resolves `name` in `scope` at byte `at`: the nearest local or parameter, else a global.
    /// A `local` is visible after its statement, a `local function` from its own name on.
    pub fn resolve_name(&self, scope: ScopeId, name: &str, at: usize) -> Binding {
        let mut current = Some(scope);
        let mut guard = 0usize;
        while let Some(id) = current {
            guard += 1;
            if guard > self.scopes.len() + 1 {
                break;
            }
            let Some(s) = self.scopes.get(id) else { break };
            let mut found: Option<DeclId> = None;
            for &decl_id in &s.locals {
                let Some(decl) = self.decls.get(decl_id) else { continue };
                let visible = match &decl.kind {
                    DeclKind::Local(local) if local.name == name => decl.span.end_byte <= at,
                    DeclKind::Function(f) if f.is_local && f.path.root == name => {
                        decl.span.start_byte <= at
                    }
                    _ => false,
                };
                if visible {
                    found = Some(decl_id); // later declarations shadow earlier ones
                }
            }
            if let Some(decl_id) = found {
                return Binding::Local(decl_id);
            }
            if s.params.iter().any(|p| p == name) {
                return Binding::Param(id);
            }
            current = s.parent;
        }
        Binding::Global
    }

    /// The declaration `id`, if it exists.
    pub fn decl(&self, id: DeclId) -> Option<&Decl> {
        self.decls.get(id)
    }

    /// Exported or local type alias named `name` at the top level of the file.
    pub fn type_alias(&self, name: &str) -> Option<(DeclId, &TypeAliasDecl)> {
        self.decls.iter().enumerate().find_map(|(id, decl)| match &decl.kind {
            DeclKind::TypeAlias(alias) if alias.name == name && decl.depth == 0 => {
                Some((id, alias))
            }
            _ => None,
        })
    }

    /// Exported or local type function named `name` at the top level of the file.
    pub fn type_function(&self, name: &str) -> Option<(DeclId, &TypeFunctionDecl)> {
        self.decls.iter().enumerate().find_map(|(id, decl)| match &decl.kind {
            DeclKind::TypeFunction(tf) if tf.name == name && decl.depth == 0 => Some((id, tf)),
            _ => None,
        })
    }

    /// Every non-empty leading comment run with the declaration or field it sits above, in
    /// source order. A comment in no run is standalone; `local a, b` gives two owners one run.
    pub fn owners(&self) -> Vec<(Range<usize>, Owner)> {
        let mut out = Vec::new();
        for (id, decl) in self.decls.iter().enumerate() {
            if !decl.leading.is_empty() {
                out.push((decl.leading.comments.clone(), Owner::Decl(id)));
            }
            match &decl.kind {
                DeclKind::Local(LocalDecl { value: Some(value), .. })
                | DeclKind::Assign(AssignDecl { value: Some(value), .. }) => {
                    table_owners(value, &mut Vec::new(), &mut |path, leading| {
                        out.push((leading.comments.clone(), Owner::TableField { decl: id, path }));
                    });
                }
                DeclKind::TypeAlias(alias) => {
                    for (index, field) in alias.fields.iter().flatten().enumerate() {
                        if !field.leading.is_empty() {
                            out.push((field.leading.comments.clone(), Owner::TypeField { decl: id, index }));
                        }
                    }
                }
                _ => {}
            }
        }
        for (scope_id, scope) in self.scopes.iter().enumerate() {
            for (ret, statement) in scope.returns.iter().enumerate() {
                for (value_index, value) in statement.values.iter().enumerate() {
                    table_owners(value, &mut Vec::new(), &mut |path, leading| {
                        out.push((
                            leading.comments.clone(),
                            Owner::ReturnField { scope: scope_id, ret, value: value_index, path },
                        ));
                    });
                }
            }
        }
        out.sort_by_key(|(range, _)| (range.start, range.end));
        out
    }
}

fn table_owners(value: &Value, path: &mut Vec<usize>, push: &mut dyn FnMut(Vec<usize>, &Leading)) {
    if path.len() > 32 {
        return;
    }
    let Some(fields) = value.table_fields() else { return };
    for (i, field) in fields.iter().enumerate() {
        path.push(i);
        if !field.leading.is_empty() {
            push(path.clone(), &field.leading);
        }
        table_owners(&field.value, path, push);
        path.pop();
    }
}

/// What a leading comment run sits above (see [`FileSyntax::owners`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// The declaration `decls[id]`.
    Decl(DeclId),
    /// A field of the table constructor in `decls[decl]`, by field indices, outermost first.
    TableField { decl: DeclId, path: Vec<usize> },
    /// `fields[index]` of the type alias `decls[decl]`.
    TypeField { decl: DeclId, index: usize },
    /// A field of a table constructor in `scopes[scope].returns[ret].values[value]`.
    ReturnField { scope: ScopeId, ret: usize, value: usize, path: Vec<usize> },
}

/// What a name refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Binding {
    /// A `local` or `local function` declaration.
    Local(DeclId),
    /// A function parameter, `for` variable or condition binding of this scope.
    Param(ScopeId),
    /// Not declared in the file: a global such as `game`, `script`, `table`.
    Global,
}

/// A comment. `text` is the body without delimiters (`" x"` for `--- x`), with `\n` line ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    pub kind: CommentKind,
    pub text: String,
    pub start_line: u32,
    pub end_line: u32,
    /// True when code precedes the comment on its first line (`x = 1 -- note`).
    pub trailing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentKind {
    /// `--[[ ]]` (level 0), `--[=[ ]=]` (level 1), and so on.
    Block { level: usize },
    /// `--- text`: exactly three dashes.
    TripleDash,
    /// `-- text`, and any other line comment (`----` separators included).
    DoubleDash,
}

/// The comments between the previous code and a declaration or field, trailing ones excluded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Leading {
    /// Index range into [`FileSyntax::comments`].
    pub comments: Range<usize>,
    /// A blank line separates the last comment of the run from the declaration.
    pub blank_line_after: bool,
    /// A blank line separates two comments inside the run.
    pub blank_line_inside: bool,
}

impl Leading {
    pub fn is_empty(&self) -> bool {
        self.comments.is_empty()
    }
}

/// A source range. Lines and columns 1-based, inclusive start, exclusive end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Span {
    pub start_line: u32,
    pub start_col: u32,
    pub end_line: u32,
    pub end_col: u32,
    pub start_byte: usize,
    pub end_byte: usize,
}

/// One declaration.
#[derive(Debug, Clone)]
pub struct Decl {
    pub kind: DeclKind,
    /// The whole statement.
    pub span: Span,
    pub leading: Leading,
    /// Number of enclosing blocks; 0 at the top level.
    pub depth: u32,
    /// The scope the declaration belongs to (where a `local` is visible).
    pub scope: ScopeId,
    /// Display names of the enclosing functions, outermost first. An anonymous function is
    /// named after its assignment target, else `function@<line>`.
    pub enclosing: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum DeclKind {
    /// `function A.b.c(...)`, `function A:b(...)`, `local function f(...)`.
    Function(FunctionDecl),
    /// `A.b = value` and `x = value`, one per assigned target.
    Assign(AssignDecl),
    /// `local x = value`, one per declared name.
    Local(LocalDecl),
    /// `type X = ...` / `export type X = ...`.
    TypeAlias(TypeAliasDecl),
    /// `type function X(...)` / `export type function X(...)`.
    TypeFunction(TypeFunctionDecl),
    /// A statement-level `setmetatable(target, metatable)` call.
    SetMetatable(SetMetatableDecl),
}

impl DeclKind {
    /// A short lowercase label such as `function` or `type function`.
    pub fn label(&self) -> &'static str {
        match self {
            DeclKind::Function(_) => "function",
            DeclKind::Assign(_) => "assign",
            DeclKind::Local(_) => "local",
            DeclKind::TypeAlias(_) => "type",
            DeclKind::TypeFunction(_) => "type function",
            DeclKind::SetMetatable(_) => "setmetatable",
        }
    }
}

/// A dotted name: `root.fields[0].fields[1]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NamePath {
    pub root: String,
    pub fields: Vec<String>,
}

impl NamePath {
    pub fn new(root: impl Into<String>) -> Self {
        NamePath { root: root.into(), fields: Vec::new() }
    }

    /// The last segment (the root when there are no fields).
    pub fn last(&self) -> &str {
        self.fields.last().map(String::as_str).unwrap_or(&self.root)
    }

    /// Every segment, root first.
    pub fn segments(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.root.as_str()).chain(self.fields.iter().map(String::as_str))
    }
}

impl fmt::Display for NamePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.root)?;
        for field in &self.fields {
            write!(f, ".{field}")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct FunctionDecl {
    /// The full name: `A.b` for both `function A.b` and `function A:b`.
    pub path: NamePath,
    /// Declared with `:` (an implicit `self` precedes `sig.params`).
    pub is_method: bool,
    /// `local function f` (or `const function f`).
    pub is_local: bool,
    pub sig: FunctionSig,
    /// One line, normalized: `function A:b<T>(x: T, ...: any): string`.
    pub signature_text: String,
    /// Attribute names without `@` (`native`, `deprecated`).
    pub attributes: Vec<String>,
}

impl FunctionDecl {
    /// `A.b.c`, or `A:b` for a method.
    pub fn display_path(&self) -> String {
        display_function_path(&self.path, self.is_method)
    }
}

/// `A.b.c`, or `A.b:c` when `is_method`.
pub fn display_function_path(path: &NamePath, is_method: bool) -> String {
    if !is_method || path.fields.is_empty() {
        return path.to_string();
    }
    let mut out = path.root.clone();
    let last = path.fields.len() - 1;
    for (i, field) in path.fields.iter().enumerate() {
        out.push(if i == last { ':' } else { '.' });
        out.push_str(field);
    }
    out
}

/// A function's signature as written: nothing is inferred.
#[derive(Debug, Clone, Default)]
pub struct FunctionSig {
    pub generics: Vec<GenericParam>,
    pub params: Vec<Param>,
    /// `...` and its annotation, when the function takes varargs.
    pub varargs: Option<VarArgs>,
    /// The annotated return type, e.g. `string` or `(boolean, string?)`.
    pub return_type: Option<String>,
    /// The scope of the body (parameters live here).
    pub body_scope: ScopeId,
    /// Line of the `function` keyword.
    pub line: u32,
}

impl FunctionSig {
    /// `<head><generics>(params): ret` on one line.
    pub fn render(&self, head: &str) -> String {
        let mut out = String::from(head);
        out.push_str(&render_generics(&self.generics));
        out.push('(');
        let mut first = true;
        for param in &self.params {
            if !first {
                out.push_str(", ");
            }
            first = false;
            out.push_str(&param.name);
            if let Some(ty) = &param.type_text {
                out.push_str(": ");
                out.push_str(ty);
            }
        }
        if let Some(varargs) = &self.varargs {
            if !first {
                out.push_str(", ");
            }
            out.push_str("...");
            if let Some(ty) = &varargs.type_text {
                out.push_str(": ");
                out.push_str(ty);
            }
        }
        out.push(')');
        if let Some(ret) = &self.return_type {
            out.push_str(": ");
            out.push_str(ret);
        }
        out
    }

    /// True when the first parameter is literally named `self`.
    pub fn takes_self(&self) -> bool {
        self.params.first().is_some_and(|p| p.name == "self")
    }
}

/// `<T, U = number, V...>`; empty when there are no generics.
pub fn render_generics(generics: &[GenericParam]) -> String {
    if generics.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = generics.iter().map(GenericParam::to_string).collect();
    format!("<{}>", parts.join(", "))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    pub type_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VarArgs {
    pub type_text: Option<String>,
}

/// One generic parameter: `T`, `T...` (`pack`), `T = number` (`default`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenericParam {
    pub name: String,
    pub pack: bool,
    pub default: Option<String>,
}

impl fmt::Display for GenericParam {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)?;
        if self.pack {
            f.write_str("...")?;
        }
        if let Some(default) = &self.default {
            write!(f, " = {default}")?;
        }
        Ok(())
    }
}

/// `target = value`. For `a, b = f()` the second target has `result_index` 1.
#[derive(Debug, Clone)]
pub struct AssignDecl {
    pub target: NamePath,
    pub value: Option<Value>,
    /// Which result of a multi-value call this target receives (0 normally).
    pub result_index: u32,
}

/// `local name: type = value`. For `local a, b = f()` the second name has `result_index` 1.
#[derive(Debug, Clone)]
pub struct LocalDecl {
    pub name: String,
    pub type_text: Option<String>,
    pub value: Option<Value>,
    pub result_index: u32,
    /// Declared with `const` rather than `local`.
    pub is_const: bool,
}

#[derive(Debug, Clone)]
pub struct TypeAliasDecl {
    pub name: String,
    pub exported: bool,
    pub generics: Vec<GenericParam>,
    /// The body on one line, comments stripped, canonical spacing.
    pub type_text: String,
    /// The fields when the body is a table type (`{ ... }`).
    pub fields: Option<Vec<TypeField>>,
    /// Set when the body is a single named type such as `Types.X<A>` or `X`.
    pub reference: Option<TypeReference>,
}

impl TypeAliasDecl {
    /// `export type Name<T> = body` on one line.
    pub fn declaration_text(&self) -> String {
        format!(
            "{}type {}{} = {}",
            if self.exported { "export " } else { "" },
            self.name,
            render_generics(&self.generics),
            self.type_text
        )
    }

    /// True for a pure re-export: `export type X<A, B> = M.X<A, B>`.
    pub fn is_forwarding(&self) -> bool {
        let Some(reference) = &self.reference else { return false };
        reference.args.len() == self.generics.len()
            && reference.args.iter().zip(&self.generics).all(|(arg, generic)| {
                if generic.pack {
                    *arg == format!("{}...", generic.name)
                } else {
                    *arg == generic.name
                }
            })
    }
}

/// A named type reference: `module.name<args>` or `name<args>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeReference {
    /// `Types` in `Types.Codec<T>`; `None` for a local name.
    pub module: Option<String>,
    pub name: String,
    /// Type arguments as text.
    pub args: Vec<String>,
}

/// One field of a table type.
#[derive(Debug, Clone)]
pub struct TypeField {
    pub key: TypeFieldKey,
    pub access: Option<Access>,
    pub type_text: String,
    /// Set when the field's type is a function type `(...) -> ...`.
    pub callback: Option<CallbackType>,
    pub leading: Leading,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeFieldKey {
    /// `name: T`
    Name(String),
    /// `[K]: V`, holding the key type text.
    Index(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

/// A function type `<G>(a: A, B) -> R`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallbackType {
    pub generics: Vec<GenericParam>,
    pub params: Vec<CallbackParam>,
    pub return_type: String,
}

impl CallbackType {
    /// True when the first parameter is named `self`.
    pub fn takes_self(&self) -> bool {
        self.params.first().is_some_and(|p| p.name.as_deref() == Some("self"))
    }
}

/// A function type parameter; the name is optional in type syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallbackParam {
    pub name: Option<String>,
    pub type_text: String,
}

#[derive(Debug, Clone)]
pub struct TypeFunctionDecl {
    pub name: String,
    pub exported: bool,
    pub sig: FunctionSig,
    /// `export type function Name(a: type): type`
    pub signature_text: String,
}

#[derive(Debug, Clone)]
pub struct SetMetatableDecl {
    pub target: Value,
    pub metatable: Value,
}

/// A summarized expression: enough to follow tables, functions and requires.
#[derive(Debug, Clone)]
pub enum Value {
    /// An anonymous `function(...) ... end`.
    Function(Box<FunctionSig>),
    /// A table constructor.
    Table(Vec<TableField>),
    /// `require(arg)`.
    Require(Box<Value>),
    /// `setmetatable(target, metatable)` used as a value.
    SetMetatable { target: Box<Value>, metatable: Box<Value> },
    /// Any other call: `f(args)`, `a.b(args)`, `obj:method(args)`.
    Call(Box<CallValue>),
    /// A name or field path: `x`, `a.b.c`, `a["b"]`.
    Path(NamePath),
    /// A field of something that is not a plain path: `f().x`.
    Index { base: Box<Value>, field: String },
    /// `value :: Type`
    Cast { value: Box<Value>, type_text: String },
    /// A string literal (its contents).
    String(String),
    /// The branches of an `if ... then a elseif ... then b else c` expression.
    Choice(Vec<Value>),
    /// Anything else, as a label such as `"number"`, `"nil"`, `"vararg"` or `"operator"`.
    Other(&'static str),
}

impl Value {
    /// Strips casts: `(x :: T)` gives `x`.
    pub fn uncast(&self) -> &Value {
        let mut value = self;
        let mut guard = 0;
        while let Value::Cast { value: inner, .. } = value {
            value = inner;
            guard += 1;
            if guard > 64 {
                break;
            }
        }
        value
    }

    /// Strips casts and `table.freeze`, `table.clone` and `setmetatable` wrappers.
    pub fn unwrapped(&self) -> &Value {
        let mut value = self;
        for _ in 0..64 {
            value = match value {
                Value::Cast { value, .. } => value,
                Value::SetMetatable { target, .. } => target,
                Value::Call(call)
                    if call.args.len() == 1
                        && matches!(call.callee_path().as_deref(), Some("table.freeze" | "table.clone")) =>
                {
                    &call.args[0]
                }
                _ => return value,
            };
        }
        value
    }

    /// The fields of a table constructor, looking through [`Value::unwrapped`] wrappers.
    pub fn table_fields(&self) -> Option<&[TableField]> {
        match self.unwrapped() {
            Value::Table(fields) => Some(fields),
            _ => None,
        }
    }

    /// The path when the value (ignoring casts) is a plain name path.
    pub fn as_path(&self) -> Option<&NamePath> {
        match self.uncast() {
            Value::Path(path) => Some(path),
            _ => None,
        }
    }

    /// The outermost cast's type, if any.
    pub fn cast_type(&self) -> Option<&str> {
        match self {
            Value::Cast { type_text, .. } => Some(type_text),
            _ => None,
        }
    }

    /// A short label for messages: `table`, `function`, `require`, `call`, ...
    pub fn label(&self) -> &'static str {
        match self {
            Value::Function(_) => "function",
            Value::Table(_) => "table",
            Value::Require(_) => "require",
            Value::SetMetatable { .. } => "setmetatable",
            Value::Call(_) => "call",
            Value::Path(_) => "name",
            Value::Index { .. } => "index",
            Value::Cast { .. } => "cast",
            Value::String(_) => "string",
            Value::Choice(_) => "if-expression",
            Value::Other(kind) => kind,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CallValue {
    pub callee: Value,
    /// `Some("m")` for `obj:m(...)`.
    pub method: Option<String>,
    pub args: Vec<Value>,
    pub line: u32,
}

impl CallValue {
    /// The callee as a dotted path (`"table.freeze"`), unless it is a method call or no path.
    pub fn callee_path(&self) -> Option<String> {
        if self.method.is_some() {
            return None;
        }
        self.callee.as_path().map(NamePath::to_string)
    }
}

/// One field of a table constructor.
#[derive(Debug, Clone)]
pub struct TableField {
    pub key: FieldKey,
    pub value: Value,
    pub leading: Leading,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldKey {
    /// `name = v` or `["name"] = v`.
    Name(String),
    /// `[expr] = v`, holding the key expression as text.
    Expr(String),
    /// A positional value, numbered from 1.
    Positional(u32),
}

/// A `return` statement.
#[derive(Debug, Clone)]
pub struct Return {
    pub values: Vec<Value>,
    pub line: u32,
    /// The innermost scope the statement is in (for resolving names in `values`).
    pub scope: ScopeId,
    pub span: Span,
    /// Comments directly above the statement.
    pub leading: Leading,
}

#[derive(Debug, Clone)]
pub struct Scope {
    pub parent: Option<ScopeId>,
    pub kind: ScopeKind,
    /// Names bound on entry: parameters (`self` included), loop variables, condition bindings.
    pub params: Vec<String>,
    /// `local`/`local function` declarations made directly in this scope.
    pub locals: Vec<DeclId>,
    /// For function and file scopes: every `return` in the body, not in nested functions.
    pub returns: Vec<Return>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeKind {
    File,
    /// A function body, with its display name.
    Function { name: String },
    /// `do`, `if`, `while`, `repeat` or `for` body.
    Block,
}
