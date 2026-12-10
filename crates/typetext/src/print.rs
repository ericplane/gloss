//! Luau-style printing, spaced like the `never` printer, with parentheses where Luau puts them.
//! The one deliberate difference: an empty table prints `{}`, not Luau's `{  }`.

use crate::{Access, Entry, Function, Pack, Tail, Type};

/// Where a type is printed, for deciding on parentheses.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ctx {
    /// Anywhere a whole type fits: the top, a parameter, a field, a generic argument.
    Free,
    Union,
    Intersection,
    /// Before `?`.
    Optional,
    /// After `~`.
    Negation,
}

fn needs_parens(ty: &Type, ctx: Ctx) -> bool {
    match ctx {
        Ctx::Free => false,
        Ctx::Union => matches!(
            ty,
            Type::Function(_) | Type::Intersection(_) | Type::Union(_)
        ),
        Ctx::Intersection => {
            matches!(
                ty,
                Type::Function(_) | Type::Union(_) | Type::Optional(_) | Type::Intersection(_)
            )
        }
        Ctx::Optional => matches!(
            ty,
            Type::Function(_) | Type::Union(_) | Type::Intersection(_)
        ),
        Ctx::Negation => {
            matches!(
                ty,
                Type::Function(_) | Type::Union(_) | Type::Intersection(_) | Type::Optional(_)
            )
        }
    }
}

pub(crate) fn write_type(out: &mut String, ty: &Type, ctx: Ctx) {
    let parens = needs_parens(ty, ctx);
    if parens {
        out.push('(');
    }
    match ty {
        Type::Name { name, args } => {
            out.push_str(name);
            write_args(out, args);
        }
        Type::String(value) => {
            out.push('"');
            escape_into(out, value);
            out.push('"');
        }
        Type::Boolean(value) => out.push_str(if *value { "true" } else { "false" }),
        Type::Table(entries) => write_table(out, entries),
        Type::Function(function) => write_function(out, function),
        Type::Union(members) => {
            for (i, member) in members.iter().enumerate() {
                if i > 0 {
                    out.push_str(" | ");
                }
                write_type(out, member, Ctx::Union);
            }
        }
        Type::Intersection(members) => {
            for (i, member) in members.iter().enumerate() {
                if i > 0 {
                    out.push_str(" & ");
                }
                write_type(out, member, Ctx::Intersection);
            }
        }
        Type::Optional(inner) => {
            write_type(out, inner, Ctx::Optional);
            out.push('?');
        }
        Type::Negation(inner) => {
            out.push('~');
            write_type(out, inner, Ctx::Negation);
        }
        Type::Typeof(expr) => {
            out.push_str("typeof(");
            out.push_str(expr);
            out.push(')');
        }
        Type::Pack(pack) => write_pack(out, pack, false),
        Type::Placeholder(text) => out.push_str(text),
        Type::Cycle { body, bindings } => {
            write_type(out, body, Ctx::Free);
            out.push_str(" where ");
            write_bindings(out, bindings);
        }
        Type::Truncated(inner) => {
            write_type(out, inner, Ctx::Free);
            out.push_str("... *TRUNCATED*");
        }
    }
    if parens {
        out.push(')');
    }
}

/// `t1 = ... ; t2 = ...`, Luau's separator between cycle bindings.
pub(crate) fn write_bindings(out: &mut String, bindings: &[(String, Type)]) {
    for (i, (name, value)) in bindings.iter().enumerate() {
        if i > 0 {
            out.push_str(" ; ");
        }
        out.push_str(name);
        out.push_str(" = ");
        write_type(out, value, Ctx::Free);
    }
}

fn write_args(out: &mut String, args: &[Type]) {
    if args.is_empty() {
        return;
    }
    out.push('<');
    // Luau prints an empty pack as the only argument as nothing: `Signal<>`.
    let sole_empty =
        matches!(args, [Type::Pack(pack)] if pack.types.is_empty() && pack.tail.is_none());
    if !sole_empty {
        for (i, arg) in args.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            write_type(out, arg, Ctx::Free);
        }
    }
    out.push('>');
}

/// A pack: `(A, B)`, `()` or a bare tail. With `bare_single`, a lone type has no parentheses.
fn write_pack(out: &mut String, pack: &Pack, bare_single: bool) {
    if pack.types.is_empty()
        && let Some(tail) = &pack.tail
        && !bare_single
    {
        write_tail(out, tail);
        return;
    }
    if bare_single && pack.types.len() == 1 && pack.tail.is_none() {
        write_type(out, &pack.types[0], Ctx::Free);
        return;
    }
    out.push('(');
    for (i, ty) in pack.types.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write_type(out, ty, Ctx::Free);
    }
    if let Some(tail) = &pack.tail {
        if !pack.types.is_empty() {
            out.push_str(", ");
        }
        write_tail(out, tail);
    }
    out.push(')');
}

fn write_tail(out: &mut String, tail: &Tail) {
    match tail {
        Tail::Variadic(ty) => {
            out.push_str("...");
            write_type(out, ty, Ctx::Free);
        }
        Tail::Generic(name) => {
            out.push_str(name);
            out.push_str("...");
        }
    }
}

pub(crate) fn write_function(out: &mut String, function: &Function) {
    write_generics(out, &function.generics);
    out.push('(');
    write_params(out, function, 0, false);
    out.push_str(") -> ");
    write_pack(out, &function.returns, true);
}

pub(crate) fn write_generics(out: &mut String, generics: &[String]) {
    if !generics.is_empty() {
        out.push('<');
        out.push_str(&generics.join(", "));
        out.push('>');
    }
}

/// The parameters from `skip` on; `signature_style` prints the variadic as `...: T`.
pub(crate) fn write_params(
    out: &mut String,
    function: &Function,
    skip: usize,
    signature_style: bool,
) {
    let mut first = true;
    for param in function.params.iter().skip(skip) {
        if !first {
            out.push_str(", ");
        }
        first = false;
        if let Some(name) = &param.name {
            out.push_str(name);
            out.push_str(": ");
        }
        write_type(out, &param.ty, Ctx::Free);
    }
    if let Some(tail) = &function.variadic {
        if !first {
            out.push_str(", ");
        }
        if signature_style {
            out.push_str("...: ");
            match tail {
                Tail::Variadic(ty) => write_type(out, ty, Ctx::Free),
                Tail::Generic(name) => {
                    out.push_str(name);
                    out.push_str("...");
                }
            }
        } else {
            write_tail(out, tail);
        }
    }
}

/// The returns for a signature: nothing for `()`, `: T` for one, `: (A, B)` otherwise.
pub(crate) fn write_signature_returns(out: &mut String, returns: &Pack) {
    if returns.types.is_empty() && returns.tail.is_none() {
        return;
    }
    out.push_str(": ");
    write_pack(out, returns, true);
}

fn write_table(out: &mut String, entries: &[Entry]) {
    if entries.is_empty() {
        out.push_str("{}");
        return;
    }
    if let [
        Entry::Indexer {
            access: Access::ReadWrite,
            key,
            value,
        },
    ] = entries
        && key.is_name("number")
    {
        out.push('{');
        write_type(out, value, Ctx::Free);
        out.push('}');
        return;
    }
    out.push_str("{ ");
    for (i, entry) in entries.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        match entry {
            Entry::Prop { access, key, ty } => {
                write_access(out, *access);
                if is_identifier(key) {
                    out.push_str(key);
                } else {
                    out.push_str("[\"");
                    escape_into(out, key);
                    out.push_str("\"]");
                }
                out.push_str(": ");
                write_type(out, ty, Ctx::Free);
            }
            Entry::Indexer { access, key, value } => {
                write_access(out, *access);
                out.push('[');
                write_type(out, key, Ctx::Free);
                out.push_str("]: ");
                write_type(out, value, Ctx::Free);
            }
        }
    }
    out.push_str(" }");
}

fn write_access(out: &mut String, access: Access) {
    match access {
        Access::ReadWrite => {}
        Access::Read => out.push_str("read "),
        Access::Write => out.push_str("write "),
    }
}

fn is_identifier(key: &str) -> bool {
    let mut chars = key.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Escapes a string's contents as Luau's printer does.
fn escape_into(out: &mut String, value: &str) {
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{7}' => out.push_str("\\a"),
            '\u{8}' => out.push_str("\\b"),
            '\u{b}' => out.push_str("\\v"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\{:03}", c as u32)),
            c => out.push(c),
        }
    }
}
