//! One-line, comment-free, canonically spaced text for types and expressions, so annotations
//! that differ only in layout print the same.

use full_moon::ast::luau::{
    GenericDeclaration, GenericParameterInfo, IndexedTypeInfo, TypeArgument, TypeField,
    TypeFieldKey, TypeInfo,
};
use full_moon::ast::{Call, Expression, Field, FunctionArgs, Index, Prefix, Suffix, TableConstructor, Var};
use full_moon::node::Node;
use full_moon::tokenizer::{Token, TokenReference, TokenType};

use crate::model::{CallbackParam, CallbackType, GenericParam};

/// Deeper than this, a type prints as `…` instead of recursing further.
const MAX_DEPTH: u32 = 128;

/// The text of a token without its trivia.
pub(crate) fn token_text(token: &TokenReference) -> String {
    token.token().to_string()
}

/// The canonical one-line text of a type.
pub fn type_text(ty: &TypeInfo) -> String {
    let mut out = String::new();
    write_type(&mut out, ty, 0);
    out
}

fn write_type(out: &mut String, ty: &TypeInfo, depth: u32) {
    if depth > MAX_DEPTH {
        out.push('…');
        return;
    }
    let next = depth + 1;
    match ty {
        TypeInfo::Array { access, type_info, .. } => {
            out.push_str("{ ");
            if let Some(access) = access {
                out.push_str(&token_text(access));
                out.push(' ');
            }
            write_type(out, type_info, next);
            out.push_str(" }");
        }
        TypeInfo::Basic(token) | TypeInfo::String(token) | TypeInfo::Boolean(token) => {
            out.push_str(&token_text(token));
        }
        TypeInfo::Callback { generics, arguments, return_type, .. } => {
            if let Some(generics) = generics {
                write_generic_declaration(out, generics, next);
            }
            out.push('(');
            for (i, argument) in arguments.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_type_argument(out, argument, next);
            }
            out.push_str(") -> ");
            write_type(out, return_type, next);
        }
        TypeInfo::Generic { base, generics, .. } => {
            out.push_str(&token_text(base));
            out.push('<');
            write_list(out, generics.iter(), next);
            out.push('>');
        }
        TypeInfo::GenericPack { name, .. } => {
            out.push_str(&token_text(name));
            out.push_str("...");
        }
        TypeInfo::Intersection(intersection) => {
            write_joined(out, intersection.types().iter(), " & ", next);
        }
        TypeInfo::Union(union) => {
            write_joined(out, union.types().iter(), " | ", next);
        }
        TypeInfo::Module { module, type_info, .. } => {
            out.push_str(&token_text(module));
            out.push('.');
            match type_info.as_ref() {
                IndexedTypeInfo::Basic(name) => out.push_str(&token_text(name)),
                IndexedTypeInfo::Generic { base, generics, .. } => {
                    out.push_str(&token_text(base));
                    out.push('<');
                    write_list(out, generics.iter(), next);
                    out.push('>');
                }
                other => out.push_str(&join_tokens(other.tokens())),
            }
        }
        TypeInfo::Optional { base, .. } => {
            write_type(out, base, next);
            out.push('?');
        }
        TypeInfo::Table { fields, .. } => {
            if fields.is_empty() {
                out.push_str("{}");
            } else {
                out.push_str("{ ");
                for (i, field) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    write_type_field(out, field, next);
                }
                out.push_str(" }");
            }
        }
        TypeInfo::Typeof { inner, .. } => {
            out.push_str("typeof(");
            write_expr(out, inner, next);
            out.push(')');
        }
        TypeInfo::Tuple { types, .. } => {
            out.push('(');
            write_list(out, types.iter(), next);
            out.push(')');
        }
        TypeInfo::Variadic { type_info, .. } => {
            out.push_str("...");
            write_type(out, type_info, next);
        }
        TypeInfo::VariadicPack { name, .. } => {
            out.push_str("...");
            out.push_str(&token_text(name));
        }
        other => out.push_str(&join_tokens(other.tokens())),
    }
}

fn write_list<'a>(out: &mut String, types: impl Iterator<Item = &'a TypeInfo>, depth: u32) {
    write_joined(out, types, ", ", depth);
}

fn write_joined<'a>(
    out: &mut String,
    types: impl Iterator<Item = &'a TypeInfo>,
    separator: &str,
    depth: u32,
) {
    for (i, ty) in types.enumerate() {
        if i > 0 {
            out.push_str(separator);
        }
        write_type(out, ty, depth);
    }
}

fn write_type_argument(out: &mut String, argument: &TypeArgument, depth: u32) {
    if let Some((name, _colon)) = argument.name() {
        out.push_str(&token_text(name));
        out.push_str(": ");
    }
    write_type(out, argument.type_info(), depth);
}

fn write_type_field(out: &mut String, field: &TypeField, depth: u32) {
    if let Some(access) = field.access() {
        out.push_str(&token_text(access));
        out.push(' ');
    }
    out.push_str(&type_field_key_text(field.key(), depth));
    out.push_str(": ");
    write_type(out, field.value(), depth);
}

/// `name` or `[K]` for a table type key.
pub(crate) fn type_field_key_text(key: &TypeFieldKey, depth: u32) -> String {
    match key {
        TypeFieldKey::Name(name) => token_text(name),
        TypeFieldKey::IndexSignature { inner, .. } => {
            let mut out = String::from("[");
            write_type(&mut out, inner, depth + 1);
            out.push(']');
            out
        }
        other => join_tokens(other.tokens()),
    }
}

fn write_generic_declaration(out: &mut String, generics: &GenericDeclaration, depth: u32) {
    let params = generic_params(generics, depth);
    out.push_str(&crate::model::render_generics(&params));
}

/// The parameters of a `<...>` generic declaration.
pub(crate) fn generic_params(generics: &GenericDeclaration, depth: u32) -> Vec<GenericParam> {
    generics
        .generics()
        .iter()
        .map(|param| {
            let (name, pack) = match param.parameter() {
                GenericParameterInfo::Name(name) => (token_text(name), false),
                GenericParameterInfo::Variadic { name, .. } => (token_text(name), true),
                other => (join_tokens(other.tokens()), false),
            };
            let default = param.default_type().map(|ty| {
                let mut out = String::new();
                write_type(&mut out, ty, depth + 1);
                out
            });
            GenericParam { name, pack, default }
        })
        .collect()
}

/// The structure of a function type, looking through parentheses; `None` for other types.
pub(crate) fn callback_type(ty: &TypeInfo) -> Option<CallbackType> {
    match ty {
        TypeInfo::Callback { generics, arguments, return_type, .. } => Some(CallbackType {
            generics: generics.as_ref().map(|g| generic_params(g, 0)).unwrap_or_default(),
            params: arguments
                .iter()
                .map(|argument| CallbackParam {
                    name: argument.name().map(|(name, _)| token_text(name)),
                    type_text: type_text(argument.type_info()),
                })
                .collect(),
            return_type: type_text(return_type),
        }),
        TypeInfo::Tuple { types, .. } if types.len() == 1 => {
            types.iter().next().and_then(callback_type)
        }
        _ => None,
    }
}

/// The canonical one-line text of an expression.
pub fn expr_text(expression: &Expression) -> String {
    let mut out = String::new();
    write_expr(&mut out, expression, 0);
    out
}

fn write_expr(out: &mut String, expression: &Expression, depth: u32) {
    if depth > MAX_DEPTH {
        out.push('…');
        return;
    }
    let next = depth + 1;
    match expression {
        Expression::Parentheses { expression, .. } => {
            out.push('(');
            write_expr(out, expression, next);
            out.push(')');
        }
        Expression::BinaryOperator { lhs, binop, rhs } => {
            write_expr(out, lhs, next);
            out.push(' ');
            out.push_str(&token_text(binop.token()));
            out.push(' ');
            write_expr(out, rhs, next);
        }
        Expression::UnaryOperator { unop, expression } => {
            let op = token_text(unop.token());
            out.push_str(&op);
            if op == "not" {
                out.push(' ');
            }
            write_expr(out, expression, next);
        }
        Expression::FunctionCall(call) => {
            write_prefix(out, call.prefix(), next);
            for suffix in call.suffixes() {
                write_suffix(out, suffix, next);
            }
        }
        Expression::Var(Var::Name(name)) => out.push_str(&token_text(name)),
        Expression::Var(Var::Expression(var)) => {
            write_prefix(out, var.prefix(), next);
            for suffix in var.suffixes() {
                write_suffix(out, suffix, next);
            }
        }
        Expression::TableConstructor(table) => write_table(out, table, next),
        Expression::TypeAssertion { expression, type_assertion } => {
            write_expr(out, expression, next);
            out.push_str(" :: ");
            write_type(out, type_assertion.cast_to(), next);
        }
        Expression::Number(token) | Expression::String(token) | Expression::Symbol(token) => {
            out.push_str(&token_text(token));
        }
        other => out.push_str(&join_tokens(other.tokens())),
    }
}

fn write_prefix(out: &mut String, prefix: &Prefix, depth: u32) {
    match prefix {
        Prefix::Name(name) => out.push_str(&token_text(name)),
        Prefix::Expression(expression) => write_expr(out, expression, depth),
        other => out.push_str(&join_tokens(other.tokens())),
    }
}

fn write_suffix(out: &mut String, suffix: &Suffix, depth: u32) {
    match suffix {
        Suffix::Index(Index::Dot { name, .. }) => {
            out.push('.');
            out.push_str(&token_text(name));
        }
        Suffix::Index(Index::Brackets { expression, .. }) => {
            out.push('[');
            write_expr(out, expression, depth);
            out.push(']');
        }
        Suffix::Call(Call::AnonymousCall(args)) => write_args(out, args, depth),
        Suffix::Call(Call::MethodCall(method)) => {
            out.push(':');
            out.push_str(&token_text(method.name()));
            write_args(out, method.args(), depth);
        }
        other => out.push_str(&join_tokens(other.tokens())),
    }
}

fn write_args(out: &mut String, args: &FunctionArgs, depth: u32) {
    match args {
        FunctionArgs::Parentheses { arguments, .. } => {
            out.push('(');
            for (i, argument) in arguments.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_expr(out, argument, depth);
            }
            out.push(')');
        }
        FunctionArgs::String(token) => {
            out.push(' ');
            out.push_str(&token_text(token));
        }
        FunctionArgs::TableConstructor(table) => {
            out.push(' ');
            write_table(out, table, depth);
        }
        other => out.push_str(&join_tokens(other.tokens())),
    }
}

fn write_table(out: &mut String, table: &TableConstructor, depth: u32) {
    if table.fields().is_empty() {
        out.push_str("{}");
        return;
    }
    out.push_str("{ ");
    for (i, field) in table.fields().iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        match field {
            Field::NameKey { key, value, .. } => {
                out.push_str(&token_text(key));
                out.push_str(" = ");
                write_expr(out, value, depth);
            }
            Field::ExpressionKey { key, value, .. } => {
                out.push('[');
                write_expr(out, key, depth);
                out.push_str("] = ");
                write_expr(out, value, depth);
            }
            Field::NoKey(value) => write_expr(out, value, depth),
            other => out.push_str(&join_tokens(other.tokens())),
        }
    }
    out.push_str(" }");
}

/// Joins the tokens of any node on one line, trivia dropped, spaced by a small table.
pub fn join_tokens<'a>(tokens: impl Iterator<Item = &'a TokenReference>) -> String {
    // `Node::tokens` yields bracket pairs before their contents; restore source order.
    let mut tokens: Vec<&TokenReference> = tokens.collect();
    tokens.sort_by_key(|token| token.token().start_position().bytes());
    let mut out = String::new();
    let mut prev: Option<(Class, String)> = None;
    let mut after_unary = false;
    for token in tokens {
        let text = token_text(token);
        if text.is_empty() {
            continue;
        }
        let class = classify(token.token(), &text);
        if let Some((prev_class, prev_text)) = &prev
            && !after_unary
            && wants_space(*prev_class, prev_text, class, &text)
        {
            out.push(' ');
        }
        // A `-` or `#` that starts an operand is unary: no space after it.
        after_unary = matches!(text.as_str(), "-" | "#")
            && prev.as_ref().is_none_or(|(c, t)| is_operand_start(*c, t));
        out.push_str(&text);
        prev = Some((class, text));
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Word,
    Open,
    Close,
    Comma,
    Dot,
    Colon,
    Operator,
    Other,
}

fn classify(token: &Token, text: &str) -> Class {
    match token.token_type() {
        TokenType::Identifier { .. }
        | TokenType::Number { .. }
        | TokenType::StringLiteral { .. }
        | TokenType::InterpolatedString { .. } => Class::Word,
        TokenType::Symbol { .. } => match text {
            "(" | "[" | "{" => Class::Open,
            ")" | "]" | "}" => Class::Close,
            "," | ";" => Class::Comma,
            "." => Class::Dot,
            ":" => Class::Colon,
            "=" | "==" | "~=" | "<=" | ">=" | "<" | ">" | "+" | "-" | "*" | "/" | "//" | "%"
            | "^" | ".." | "->" | "::" | "|" | "&" | "and" | "or" | "+=" | "-=" | "*="
            | "/=" | "//=" | "%=" | "^=" | "..=" => Class::Operator,
            _ if text.chars().all(|c| c.is_ascii_alphabetic()) => Class::Word,
            _ => Class::Other,
        },
        _ => Class::Other,
    }
}

fn is_operand_start(prev: Class, prev_text: &str) -> bool {
    match prev {
        Class::Operator | Class::Open | Class::Comma => true,
        Class::Word => matches!(prev_text, "return" | "not" | "then" | "else" | "do" | "in"),
        _ => false,
    }
}

fn wants_space(prev: Class, prev_text: &str, cur: Class, cur_text: &str) -> bool {
    match (prev, cur) {
        (_, Class::Comma) => false,
        (Class::Open, Class::Close) => false,
        (Class::Open, _) => prev_text == "{",
        (Class::Comma, _) => true,
        (_, Class::Close) => cur_text == "}",
        (Class::Operator, _) | (_, Class::Operator) => true,
        (Class::Dot | Class::Colon, _) | (_, Class::Dot | Class::Colon) => false,
        (Class::Word, Class::Word) => true,
        (Class::Close, Class::Word) => true,
        (Class::Word, Class::Open) => cur_text == "{" && prev_text != "typeof",
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typ(source: &str) -> String {
        let code = format!("type X = {source}");
        let ast = full_moon::parse_fallible(&code, full_moon::LuaVersion::luau()).into_ast();
        for stmt in ast.nodes().stmts() {
            if let full_moon::ast::Stmt::TypeDeclaration(decl) = stmt {
                return type_text(decl.type_definition());
            }
        }
        panic!("no type in {source}");
    }

    #[test]
    fn canonical_spacing() {
        assert_eq!(typ("{read  x:number,[string]:  boolean}"), "{ read x: number, [string]: boolean }");
        assert_eq!(typ("(a:number,  string)->()"), "(a: number, string) -> ()");
        assert_eq!(typ("| \"a\"\n | 'b'"), "\"a\" | 'b'");
        assert_eq!(typ("Types.Codec< T >"), "Types.Codec<T>");
        assert_eq!(typ("<T...>(T...) -> ...number"), "<T...>(T...) -> ...number");
        assert_eq!(typ("((x: number) -> ())?"), "((x: number) -> ())?");
        assert_eq!(typ("{ }"), "{}");
        assert_eq!(typ("{ -- c\n string }"), "{ string }");
        assert_eq!(
            typ("typeof(setmetatable({} :: { string }, {} :: { __x: true }))"),
            "typeof(setmetatable({} :: { string }, {} :: { __x: true }))"
        );
    }
}
