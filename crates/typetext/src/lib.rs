//! Luau type text as `luau-lsp` prints it. The `never` printer (Luau's own) keeps `read`, alias
//! names and cycles but no parameter names; the `--annotate` printer has parameter names but
//! drops `read` and prints `<Cycle>`. This crate parses, prints and merges both.

use std::fmt;

mod lex;
mod merge;
mod parse;
mod print;
mod sugar;
#[cfg(test)]
mod tests;

pub use sugar::Aliases;

/// A parsed Luau type. Parentheses are not kept, and equality is structural.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    /// A name with optional generic arguments: `number`, `Net.Connection`, `Codec<number>`, `t1`.
    /// `Foo<>` has one argument, an empty [`Type::Pack`].
    Name { name: String, args: Vec<Type> },
    /// A string singleton, unescaped.
    String(String),
    /// `true` or `false`.
    Boolean(bool),
    /// A table type. `{T}` is one [`Entry::Indexer`] with key `number`.
    Table(Vec<Entry>),
    /// A function type.
    Function(Box<Function>),
    /// `A | B`, members in printed order.
    Union(Vec<Type>),
    /// `A & B`.
    Intersection(Vec<Type>),
    /// `T?`.
    Optional(Box<Type>),
    /// `~T`, which `--annotate` prints as `negate<T>`.
    Negation(Box<Type>),
    /// `typeof(expr)`, the expression as written.
    Typeof(String),
    /// A type pack standing as a type: `Foo<(A, B)>`, `Guard<A...>`, or a whole text `(A, B)`.
    Pack(Pack),
    /// A printer's stand-in for a type: `*error-type*`, `<Cycle>`, `... *TRUNCATED*`.
    Placeholder(String),
    /// Named cycles: `t1 where t1 = { Next: t1? }`, bindings separated by ` ; `.
    Cycle {
        body: Box<Type>,
        bindings: Vec<(String, Type)>,
    },
    /// Text cut off after this type (`... *TRUNCATED*`); missing closing brackets are filled in.
    Truncated(Box<Type>),
}

/// A field of a table type.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Entry {
    /// `Key: T`, `read Key: T`, or `["not an identifier"]: T`.
    Prop {
        access: Access,
        key: String,
        ty: Type,
    },
    /// `[K]: V`.
    Indexer {
        access: Access,
        key: Type,
        value: Type,
    },
}

/// The `read`/`write` modifier of a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Access {
    /// No modifier.
    #[default]
    ReadWrite,
    Read,
    Write,
}

/// A function type: `<T, U...>(name: T, ...any) -> (U...)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Function {
    /// Generic parameters in order: `T`, or `U...` for a pack.
    pub generics: Vec<String>,
    /// The fixed parameters.
    pub params: Vec<Param>,
    /// What follows the fixed parameters: `...T` or `U...`.
    pub variadic: Option<Tail>,
    pub returns: Pack,
}

/// A function parameter.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Param {
    /// `None` when the printer gave no name.
    pub name: Option<String>,
    pub ty: Type,
}

/// A type pack: `(A, B, ...C)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Pack {
    pub types: Vec<Type>,
    pub tail: Option<Tail>,
}

/// The open end of a type pack.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Tail {
    /// `...T`: any number of values of type `T`.
    Variadic(Box<Type>),
    /// `T...`: a generic type pack.
    Generic(String),
}

impl Type {
    /// A plain name with no generic arguments.
    pub fn name(name: &str) -> Type {
        Type::Name {
            name: name.to_owned(),
            args: Vec::new(),
        }
    }

    /// Whether this is the plain name `name`, with no generic arguments.
    pub fn is_name(&self, name: &str) -> bool {
        matches!(self, Type::Name { name: own, args } if args.is_empty() && own == name)
    }

    /// Whether this is a function type, also behind cycle bindings. Overloads are not.
    pub fn is_function(&self) -> bool {
        self.as_function().is_some()
    }

    /// The function type, also behind cycle bindings. See [`Type::is_function`].
    pub fn as_function(&self) -> Option<&Function> {
        match self {
            Type::Function(function) => Some(function),
            Type::Cycle { body, .. } => match body.as_ref() {
                Type::Function(function) => Some(function),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether a [`Type::Placeholder`] or [`Type::Truncated`] appears anywhere in the type.
    pub fn has_placeholder(&self) -> bool {
        match self {
            Type::Placeholder(_) | Type::Truncated(_) => true,
            Type::Name { args, .. } => args.iter().any(Type::has_placeholder),
            Type::String(_) | Type::Boolean(_) | Type::Typeof(_) => false,
            Type::Table(entries) => entries.iter().any(|entry| match entry {
                Entry::Prop { ty, .. } => ty.has_placeholder(),
                Entry::Indexer { key, value, .. } => {
                    key.has_placeholder() || value.has_placeholder()
                }
            }),
            Type::Function(function) => {
                function
                    .params
                    .iter()
                    .any(|param| param.ty.has_placeholder())
                    || function
                        .variadic
                        .as_ref()
                        .is_some_and(Tail::has_placeholder)
                    || function.returns.has_placeholder()
            }
            Type::Union(members) | Type::Intersection(members) => {
                members.iter().any(Type::has_placeholder)
            }
            Type::Optional(inner) | Type::Negation(inner) => inner.has_placeholder(),
            Type::Pack(pack) => pack.has_placeholder(),
            Type::Cycle { body, bindings } => {
                body.has_placeholder() || bindings.iter().any(|(_, value)| value.has_placeholder())
            }
        }
    }
}

impl Pack {
    fn has_placeholder(&self) -> bool {
        self.types.iter().any(Type::has_placeholder)
            || self.tail.as_ref().is_some_and(Tail::has_placeholder)
    }
}

impl Tail {
    fn has_placeholder(&self) -> bool {
        match self {
            Tail::Variadic(ty) => ty.has_placeholder(),
            Tail::Generic(_) => false,
        }
    }
}

impl fmt::Display for Type {
    /// Luau style, spaced as the `never` printer does, except that an empty table prints `{}`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        print::write_type(&mut out, self, print::Ctx::Free);
        f.write_str(&out)
    }
}

/// Why text did not parse as a type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// Byte offset in the input.
    pub offset: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "at byte {}: {}", self.offset, self.message)
    }
}

impl std::error::Error for ParseError {}

/// Parses type text from either printer, cycle bindings, placeholders and truncation included.
/// A type pack such as `(A, B)` parses as [`Type::Pack`].
pub fn parse(text: &str) -> Result<Type, ParseError> {
    parse::parse(text)
}

/// The `never` text `typed` with the parameter names of the `--annotate` text `named`, in Luau
/// style. Parameters stay unnamed where the shapes disagree; unparsable input returns `typed`.
pub fn merge_names(typed: &str, named: &str) -> String {
    let (Ok(mut typed_tree), Ok(named_tree)) = (parse(typed), parse(named)) else {
        return typed.to_owned();
    };
    merge::merge(&mut typed_tree, &named_tree);
    typed_tree.to_string()
}

/// `ty` with each subtree equal to an alias's expansion replaced by the alias name.
/// `aliases` holds `(expansion, name)` pairs; plain-name or one-literal expansions are skipped.
pub fn resugar(ty: &str, aliases: &[(String, String)]) -> String {
    Aliases::new(aliases).resugar(ty)
}

/// `ty` as a member signature named `name`, such as `Server.Flush(player: Player): boolean`.
/// `drop_self` leaves out the first parameter. `None` when `ty` is not a single function type.
pub fn signature(name: &str, ty: &str, drop_self: bool) -> Option<String> {
    let tree = parse(ty).ok()?;
    let function = tree.as_function()?;
    let mut out = String::from(name);
    print::write_generics(&mut out, &function.generics);
    out.push('(');
    let skip = usize::from(drop_self && !function.params.is_empty());
    print::write_params(&mut out, function, skip, true);
    out.push(')');
    print::write_signature_returns(&mut out, &function.returns);
    if let Type::Cycle { bindings, .. } = &tree {
        out.push_str(" where ");
        print::write_bindings(&mut out, bindings);
    }
    Some(out)
}
