//! Reading a `.d.ts` file with oxc into an owned tree of declarations and members.

use std::ops::Range;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    BindingPattern, Class, ClassElement, Declaration, Expression, FormalParameters, Function, PropertyKey,
    Statement, TSEnumMemberName, TSInterfaceDeclaration, TSLiteral, TSNamespaceDeclaration, TSNamespaceDeclarationBody,
    TSSignature, TSType, TSTypeName, TSTypeOperatorOperator, TSTypeParameterInstantiation,
};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};

use gloss_edit::LineIndex;

/// One parsed declaration file.
#[derive(Debug, Clone, Default)]
pub struct DtsFile {
    /// Relative to the project root, with `/` separators.
    pub path: String,
    pub text: String,
    /// Every declaration and member, indexed by [`DeclId`].
    pub decls: Vec<Decl>,
    /// The top-level declarations.
    pub top: Vec<DeclId>,
    /// The name in `export = Name`.
    pub export_assign: Option<String>,
    /// Every interface, class, enum and namespace body and object type, indexed by [`Decl::holder`].
    pub bodies: Vec<Body>,
}

/// An index into [`DtsFile::decls`].
pub type DeclId = usize;

/// Members between braces: an interface, class, enum or namespace body, or an object type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Body {
    /// Where `{` and `}` are.
    pub open: usize,
    pub close: usize,
    /// Every member in order, those gloss reads or not.
    pub members: Vec<Slot>,
}

/// Where a member of a [`Body`] starts, and its `/** */` comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub start: usize,
    pub doc: Option<Range<usize>>,
}

/// A declaration, or a member of an interface, class or object type.
#[derive(Debug, Clone)]
pub struct Decl {
    /// The name; `()` for a call signature.
    pub name: String,
    pub kind: DeclKind,
    /// Where it starts, at `export`, `declare` or `readonly` when written, and ends.
    pub start: usize,
    pub end: usize,
    pub line: u32,
    /// The `/** */` comment right before it.
    pub doc: Option<DocComment>,
    /// A namespace's declarations, or the members of an interface, class or enum.
    pub children: Vec<DeclId>,
    /// The interfaces an interface extends.
    pub extends: Vec<Ty>,
    /// The type of a variable or property, or the body of a type alias.
    pub ty: Ty,
    /// A type alias's type parameters, in order.
    pub type_params: Vec<String>,
    /// The parameters of something callable, without `this`.
    pub params: Option<Vec<Param>>,
    /// What something callable returns.
    pub returns: Ty,
    /// A key named in `Pick<T, "Key">`: a member with no place for a comment.
    pub picked: bool,
    /// The body that lists this member, by index into [`DtsFile::bodies`].
    pub holder: Option<usize>,
}

/// What a [`Decl`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclKind {
    Namespace,
    Interface,
    TypeAlias,
    Variable,
    Function,
    Class,
    Enum,
    /// A property signature, class property or enum member.
    Property,
    Method,
    /// A call signature, `()`.
    Call,
}

impl DeclKind {
    /// Declarations that name a type.
    pub fn is_type(self) -> bool {
        matches!(self, DeclKind::Interface | DeclKind::TypeAlias | DeclKind::Class | DeclKind::Enum)
    }

    /// Declarations that name a value.
    pub fn is_value(self) -> bool {
        matches!(self, DeclKind::Variable | DeclKind::Function | DeclKind::Class | DeclKind::Enum | DeclKind::Namespace)
    }

    pub fn is_member(self) -> bool {
        matches!(self, DeclKind::Property | DeclKind::Method | DeclKind::Call)
    }
}

/// A `/** */` comment, with its byte range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocComment {
    pub start: usize,
    pub end: usize,
    /// The comment as written, `/**` to `*/`.
    pub text: String,
}

/// A parameter of a callable declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    /// `None` for a destructured parameter.
    pub name: Option<String>,
    pub rest: bool,
    pub line: u32,
}

/// The parts of a type that members come from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Ty {
    /// An object type: its members.
    Object(Vec<DeclId>),
    /// A named type, `A.B`, and its type arguments.
    Ref { name: String, args: Vec<Ty> },
    Union(Vec<Ty>),
    Intersection(Vec<Ty>),
    /// A conditional type's two branches.
    Conditional(Box<Ty>, Box<Ty>),
    Function { params: Vec<Param>, returns: Box<Ty> },
    /// Anything else.
    #[default]
    Other,
}

/// Why a file could not be read as declarations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub line: u32,
    pub message: String,
}

/// Parses `text`, the file at `path`; a syntax error fails it.
pub fn parse(path: &str, text: &str) -> Result<DtsFile, ParseError> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, text, SourceType::d_ts()).parse();
    let index = LineIndex::new(text);
    if parsed.fatal_error || !parsed.diagnostics.is_empty() {
        let first = parsed.diagnostics.first();
        let offset = first.and_then(|error| error.labels.first()).map_or(0, |label| label.offset() as usize);
        let message = first.map_or_else(|| "the file could not be parsed".to_owned(), |error| error.message.to_string());
        return Err(ParseError { line: index.line_of(offset), message });
    }
    // JSDoc comments by the start of the token they come before; the last one wins.
    let mut docs = std::collections::BTreeMap::new();
    for comment in &parsed.program.comments {
        if comment.is_jsdoc() {
            let (start, end) = (comment.span.start as usize, comment.span.end as usize);
            docs.insert(comment.attached_to as usize, DocComment { start, end, text: text[start..end].to_owned() });
        }
    }
    let mut reader = Reader { text, index, docs, decls: Vec::new(), bodies: Vec::new() };
    let mut top = Vec::new();
    let mut export_assign = None;
    for statement in &parsed.program.body {
        if let Statement::TSExportAssignment(assign) = statement
            && let Expression::Identifier(name) = &assign.expression
        {
            export_assign = Some(name.name.as_str().to_owned());
        }
        reader.statement(statement, &mut top);
    }
    let (decls, bodies) = (reader.decls, reader.bodies);
    Ok(DtsFile { path: path.to_owned(), text: text.to_owned(), decls, top, export_assign, bodies })
}

struct Reader<'t> {
    text: &'t str,
    index: LineIndex,
    docs: std::collections::BTreeMap<usize, DocComment>,
    decls: Vec<Decl>,
    bodies: Vec<Body>,
}

impl Reader<'_> {
    /// Records the body that `span` covers, `{` to `}`, with members starting at `starts`.
    fn body(&mut self, span: Span, starts: impl Iterator<Item = u32>) -> Option<usize> {
        let (open, close) = (span.start as usize, (span.end as usize).checked_sub(1)?);
        let bytes = self.text.as_bytes();
        if bytes.get(open) != Some(&b'{') || bytes.get(close) != Some(&b'}') {
            return None;
        }
        let members = starts
            .map(|start| {
                let start = start as usize;
                Slot { start, doc: self.docs.get(&start).map(|doc| doc.start..doc.end) }
            })
            .collect();
        self.bodies.push(Body { open, close, members });
        Some(self.bodies.len() - 1)
    }

    /// Links each of `ids` that starts a member of the body `holder` to it.
    fn hold(&mut self, holder: Option<usize>, ids: &[DeclId]) {
        let Some(body) = holder else { return };
        for &id in ids {
            let start = self.decls[id].start;
            if self.bodies[body].members.iter().any(|slot| slot.start == start) {
                self.decls[id].holder = holder;
            }
        }
    }

    fn new_decl(&mut self, name: &str, kind: DeclKind, start: u32, end: u32) -> Decl {
        let (start, end) = (start as usize, end as usize);
        Decl {
            name: name.to_owned(),
            kind,
            start,
            end,
            line: self.index.line_of(start),
            doc: self.docs.get(&start).cloned(),
            children: Vec::new(),
            extends: Vec::new(),
            ty: Ty::Other,
            type_params: Vec::new(),
            params: None,
            returns: Ty::Other,
            picked: false,
            holder: None,
        }
    }

    fn push(&mut self, decl: Decl) -> DeclId {
        self.decls.push(decl);
        self.decls.len() - 1
    }

    fn statement(&mut self, statement: &Statement, out: &mut Vec<DeclId>) {
        let start = statement_start(statement);
        match statement {
            Statement::ExportDeclaration(export) => self.declaration(&export.declaration, start, out),
            _ => {
                if let Some(declaration) = statement.as_declaration() {
                    self.declaration(declaration, start, out);
                }
            }
        }
    }

    /// A declaration whose statement starts at `start` (its `export`, when written).
    fn declaration(&mut self, declaration: &Declaration, start: u32, out: &mut Vec<DeclId>) {
        match declaration {
            Declaration::VariableDeclaration(variable) => {
                for (index, declarator) in variable.declarations.iter().enumerate() {
                    let BindingPattern::BindingIdentifier(id) = &declarator.id else { continue };
                    // Only the first declarator starts at the statement.
                    let at = if index == 0 { start } else { declarator.span.start };
                    let mut decl = self.new_decl(id.name.as_str(), DeclKind::Variable, at, declarator.span.end);
                    if let Some(annotation) = &declarator.type_annotation {
                        self.callable_type(&mut decl, &annotation.type_annotation);
                        decl.ty = self.ty(&annotation.type_annotation);
                    }
                    out.push(self.push(decl));
                }
            }
            Declaration::FunctionDeclaration(function) => {
                let Some(id) = &function.id else { return };
                let mut decl = self.new_decl(id.name.as_str(), DeclKind::Function, start, function.span.end);
                self.function(&mut decl, function);
                out.push(self.push(decl));
            }
            Declaration::ClassDeclaration(class) => {
                let Some(id) = &class.id else { return };
                let decl = self.new_decl(id.name.as_str(), DeclKind::Class, start, class.span.end);
                let id = self.push(decl);
                let children = self.class(class);
                self.decls[id].children = children;
                out.push(id);
            }
            Declaration::TSTypeAliasDeclaration(alias) => {
                let mut decl = self.new_decl(alias.id.name.as_str(), DeclKind::TypeAlias, start, alias.span.end);
                decl.ty = self.ty(&alias.type_annotation);
                let params = alias.type_parameters.iter().flat_map(|params| params.params.iter());
                decl.type_params = params.map(|param| param.name.name.as_str().to_owned()).collect();
                out.push(self.push(decl));
            }
            Declaration::TSInterfaceDeclaration(interface) => {
                let decl = self.new_decl(interface.id.name.as_str(), DeclKind::Interface, start, interface.span.end);
                let id = self.push(decl);
                self.interface(id, interface);
                out.push(id);
            }
            Declaration::TSEnumDeclaration(enumeration) => {
                let decl = self.new_decl(enumeration.id.name.as_str(), DeclKind::Enum, start, enumeration.span.end);
                let id = self.push(decl);
                let body = &enumeration.body;
                let holder = self.body(body.span, body.members.iter().map(|member| member.span.start));
                let mut children = Vec::new();
                for member in &body.members {
                    let name = match &member.id {
                        TSEnumMemberName::Identifier(id) => Some(id.name.as_str()),
                        TSEnumMemberName::String(string) | TSEnumMemberName::ComputedString(string) => string.value.as_str(),
                        TSEnumMemberName::ComputedTemplateString(_) => None,
                    };
                    let Some(name) = name else { continue };
                    let decl = self.new_decl(name, DeclKind::Property, member.span.start, member.span.end);
                    children.push(self.push(decl));
                }
                self.hold(holder, &children);
                self.decls[id].children = children;
                out.push(id);
            }
            Declaration::TSNamespaceDeclaration(namespace) => {
                let id = self.namespace(namespace, start);
                out.push(id);
            }
            _ => {}
        }
    }

    /// A namespace; `namespace A.B {}` gives B as A's only child.
    fn namespace(&mut self, namespace: &TSNamespaceDeclaration, start: u32) -> DeclId {
        let decl = self.new_decl(namespace.id.name.as_str(), DeclKind::Namespace, start, namespace.span.end);
        let id = self.push(decl);
        let mut children = Vec::new();
        match &namespace.body {
            TSNamespaceDeclarationBody::TSModuleBlock(block) => {
                let holder = self.body(block.span, block.body.iter().map(statement_start));
                for statement in &block.body {
                    self.statement(statement, &mut children);
                }
                self.hold(holder, &children);
            }
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
                children.push(self.namespace(inner, inner.span.start));
            }
        }
        self.decls[id].children = children;
        id
    }

    fn interface(&mut self, id: DeclId, interface: &TSInterfaceDeclaration) {
        let extends = interface
            .extends
            .iter()
            .map(|heritage| Ty::Ref {
                name: type_name(&heritage.type_name),
                args: self.args(heritage.type_arguments.as_deref()),
            })
            .collect();
        let children = self.signatures(interface.body.span, &interface.body.body);
        let decl = &mut self.decls[id];
        decl.extends = extends;
        decl.children = children;
    }

    fn class(&mut self, class: &Class) -> Vec<DeclId> {
        let holder = self.body(class.body.span, class.body.body.iter().map(|element| element.span().start));
        let mut children = Vec::new();
        for element in &class.body.body {
            match element {
                ClassElement::MethodDefinition(method) => {
                    let Some(name) = key_name(&method.key) else { continue };
                    let mut decl = self.new_decl(name, DeclKind::Method, method.span.start, method.span.end);
                    self.function(&mut decl, &method.value);
                    children.push(self.push(decl));
                }
                ClassElement::PropertyDefinition(property) => {
                    let Some(name) = key_name(&property.key) else { continue };
                    let mut decl = self.new_decl(name, DeclKind::Property, property.span.start, property.span.end);
                    if let Some(annotation) = &property.type_annotation {
                        self.callable_type(&mut decl, &annotation.type_annotation);
                        decl.ty = self.ty(&annotation.type_annotation);
                    }
                    children.push(self.push(decl));
                }
                _ => {}
            }
        }
        self.hold(holder, &children);
        children
    }

    fn function(&mut self, decl: &mut Decl, function: &Function) {
        decl.params = Some(self.params(&function.params));
        if let Some(returns) = &function.return_type {
            decl.returns = self.ty(&returns.type_annotation);
        }
    }

    /// Interface or object type members, in the body that `span` covers.
    fn signatures(&mut self, span: Span, signatures: &[TSSignature]) -> Vec<DeclId> {
        let holder = self.body(span, signatures.iter().map(|signature| signature.span().start));
        let mut out = Vec::new();
        for signature in signatures {
            match signature {
                TSSignature::TSPropertySignature(property) => {
                    let Some(name) = key_name(&property.key) else { continue };
                    let mut decl = self.new_decl(name, DeclKind::Property, property.span.start, property.span.end);
                    if let Some(annotation) = &property.type_annotation {
                        self.callable_type(&mut decl, &annotation.type_annotation);
                        decl.ty = self.ty(&annotation.type_annotation);
                    }
                    out.push(self.push(decl));
                }
                TSSignature::TSMethodSignature(method) => {
                    let Some(name) = key_name(&method.key) else { continue };
                    let mut decl = self.new_decl(name, DeclKind::Method, method.span.start, method.span.end);
                    decl.params = Some(self.params(&method.params));
                    if let Some(returns) = &method.return_type {
                        decl.returns = self.ty(&returns.type_annotation);
                    }
                    out.push(self.push(decl));
                }
                TSSignature::TSCallSignatureDeclaration(call) => {
                    let mut decl = self.new_decl("()", DeclKind::Call, call.span.start, call.span.end);
                    decl.params = Some(self.params(&call.params));
                    if let Some(returns) = &call.return_type {
                        decl.returns = self.ty(&returns.type_annotation);
                    }
                    out.push(self.push(decl));
                }
                _ => {}
            }
        }
        self.hold(holder, &out);
        out
    }

    /// Gives a variable or property of function type its parameters and return type.
    fn callable_type(&mut self, decl: &mut Decl, ty: &TSType) {
        let mut ty = ty;
        while let TSType::TSParenthesizedType(inner) = ty {
            ty = &inner.type_annotation;
        }
        if let TSType::TSFunctionType(function) = ty {
            decl.params = Some(self.params(&function.params));
            decl.returns = self.ty(&function.return_type.type_annotation);
        }
    }

    fn params(&self, params: &FormalParameters) -> Vec<Param> {
        let mut out: Vec<Param> = params
            .items
            .iter()
            .map(|param| Param {
                name: binding_name(&param.pattern),
                rest: false,
                line: self.index.line_of(param.span.start as usize),
            })
            .collect();
        if let Some(rest) = &params.rest {
            out.push(Param {
                name: binding_name(&rest.rest.argument),
                rest: true,
                line: self.index.line_of(rest.span.start as usize),
            });
        }
        out
    }

    fn args(&mut self, args: Option<&TSTypeParameterInstantiation>) -> Vec<Ty> {
        args.map(|args| args.params.iter().map(|arg| self.ty(arg)).collect()).unwrap_or_default()
    }

    fn ty(&mut self, ty: &TSType) -> Ty {
        match ty {
            TSType::TSTypeLiteral(literal) => Ty::Object(self.signatures(literal.span, &literal.members)),
            TSType::TSTypeReference(reference) => {
                let name = type_name(&reference.type_name);
                let args = reference.type_arguments.as_deref();
                if name == "Pick"
                    && let Some(args) = args
                    && let [_, keys] = args.params.as_slice()
                {
                    let mut picked = Vec::new();
                    self.picked(keys, &mut picked);
                    if !picked.is_empty() {
                        return Ty::Object(picked);
                    }
                }
                Ty::Ref { name, args: self.args(args) }
            }
            TSType::TSUnionType(union) => Ty::Union(union.types.iter().map(|ty| self.ty(ty)).collect()),
            TSType::TSIntersectionType(both) => Ty::Intersection(both.types.iter().map(|ty| self.ty(ty)).collect()),
            TSType::TSParenthesizedType(inner) => self.ty(&inner.type_annotation),
            TSType::TSConditionalType(conditional) => {
                Ty::Conditional(Box::new(self.ty(&conditional.true_type)), Box::new(self.ty(&conditional.false_type)))
            }
            // `{ [K in keyof T]: ... }` without an `as` clause has the members of `T`.
            TSType::TSMappedType(mapped) if mapped.name_type.is_none() => match &mapped.constraint {
                TSType::TSTypeOperatorType(keyof) if keyof.operator == TSTypeOperatorOperator::Keyof => {
                    self.ty(&keyof.type_annotation)
                }
                _ => Ty::Other,
            },
            TSType::TSFunctionType(function) => Ty::Function {
                params: self.params(&function.params),
                returns: Box::new(self.ty(&function.return_type.type_annotation)),
            },
            _ => Ty::Other,
        }
    }
}

impl Reader<'_> {
    /// The string keys of a `Pick`, as members.
    fn picked(&mut self, ty: &TSType, out: &mut Vec<DeclId>) {
        match ty {
            TSType::TSUnionType(union) => union.types.iter().for_each(|ty| self.picked(ty, out)),
            TSType::TSParenthesizedType(inner) => self.picked(&inner.type_annotation, out),
            TSType::TSLiteralType(literal) => {
                if let TSLiteral::StringLiteral(string) = &literal.literal
                    && let Some(name) = string.value.as_str()
                {
                    let mut decl = self.new_decl(name, DeclKind::Property, string.span.start, string.span.end);
                    decl.doc = None;
                    decl.picked = true;
                    out.push(self.push(decl));
                }
            }
            _ => {}
        }
    }
}

/// Where a statement starts, including `export` and `declare`.
fn statement_start(statement: &Statement) -> u32 {
    statement.span().start
}

/// `A.B.C` for a qualified name.
fn type_name(name: &TSTypeName) -> String {
    match name {
        TSTypeName::IdentifierReference(id) => id.name.as_str().to_owned(),
        TSTypeName::QualifiedName(qualified) => format!("{}.{}", type_name(&qualified.left), qualified.right.name.as_str()),
        TSTypeName::ThisExpression(_) => "this".to_owned(),
    }
}

fn key_name<'k>(key: &'k PropertyKey) -> Option<&'k str> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
        PropertyKey::StringLiteral(string) => string.value.as_str(),
        _ => None,
    }
}

fn binding_name(pattern: &BindingPattern) -> Option<String> {
    match pattern {
        BindingPattern::BindingIdentifier(id) => Some(id.name.as_str().to_owned()),
        BindingPattern::AssignmentPattern(assign) => binding_name(&assign.left),
        _ => None,
    }
}
