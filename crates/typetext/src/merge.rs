//! Copies parameter names from the `--annotate` tree into the `never` tree wherever both have
//! the same shape. Only the `never` printer sorts union members, so they pair up by [`Shape`].

use crate::{Entry, Function, Pack, Tail, Type};

pub(crate) fn merge(typed: &mut Type, named: &Type) {
    let named = match named {
        Type::Cycle { body, .. } | Type::Truncated(body) => body,
        other => other,
    };
    match typed {
        Type::Cycle { body, .. } | Type::Truncated(body) => return merge(body, named),
        _ => {}
    }
    if is_union(typed) || is_union(named) {
        let mut typed_members = Vec::new();
        union_members_mut(typed, &mut typed_members);
        let mut named_members = Vec::new();
        union_members(named, &mut named_members);
        pair(typed_members, &named_members);
        return;
    }
    match (typed, named) {
        (Type::Function(typed), Type::Function(named)) => merge_function(typed, named),
        (Type::Intersection(typed), Type::Intersection(named)) => {
            pair(
                typed.iter_mut().collect(),
                &named.iter().collect::<Vec<_>>(),
            );
        }
        (Type::Table(typed), Type::Table(named)) => merge_table(typed, named),
        // `--annotate` flattens `setmetatable<T, M>` into `T`.
        (Type::Name { name, args }, Type::Table(_))
            if name == "setmetatable" && !args.is_empty() =>
        {
            merge(&mut args[0], named);
        }
        (
            Type::Name { name, args },
            Type::Name {
                name: other,
                args: other_args,
            },
        ) if name == other && args.len() == other_args.len() => {
            for (arg, other) in args.iter_mut().zip(other_args) {
                merge(arg, other);
            }
        }
        (Type::Negation(typed), Type::Negation(named)) => merge(typed, named),
        (Type::Pack(typed), Type::Pack(named)) => merge_pack(typed, named),
        _ => {}
    }
}

fn merge_function(typed: &mut Function, named: &Function) {
    if typed.params.len() != named.params.len()
        || typed.variadic.is_some() != named.variadic.is_some()
    {
        return;
    }
    for (param, other) in typed.params.iter_mut().zip(&named.params) {
        if param.name.is_none() {
            param.name.clone_from(&other.name);
        }
        merge(&mut param.ty, &other.ty);
    }
    if let (Some(Tail::Variadic(typed)), Some(Tail::Variadic(named))) =
        (&mut typed.variadic, &named.variadic)
    {
        merge(typed, named);
    }
    merge_pack(&mut typed.returns, &named.returns);
}

fn merge_pack(typed: &mut Pack, named: &Pack) {
    if typed.types.len() != named.types.len() || typed.tail.is_some() != named.tail.is_some() {
        return;
    }
    for (ty, other) in typed.types.iter_mut().zip(&named.types) {
        merge(ty, other);
    }
    if let (Some(Tail::Variadic(typed)), Some(Tail::Variadic(named))) =
        (&mut typed.tail, &named.tail)
    {
        merge(typed, named);
    }
}

fn merge_table(typed: &mut [Entry], named: &[Entry]) {
    for entry in typed {
        match entry {
            Entry::Prop { key, ty, .. } => {
                let other = named.iter().find_map(|e| match e {
                    Entry::Prop { key: other, ty, .. } if other == key => Some(ty),
                    _ => None,
                });
                if let Some(other) = other {
                    merge(ty, other);
                }
            }
            Entry::Indexer { key, value, .. } => {
                let other = named.iter().find_map(|e| match e {
                    Entry::Indexer { key, value, .. } => Some((key, value)),
                    _ => None,
                });
                if let Some((other_key, other_value)) = other {
                    merge(key, other_key);
                    merge(value, other_value);
                }
            }
        }
    }
}

fn is_union(ty: &Type) -> bool {
    matches!(ty, Type::Union(_) | Type::Optional(_))
}

/// The members of a union with `?` and `nil` taken out, nested unions flattened.
fn union_members_mut<'a>(ty: &'a mut Type, out: &mut Vec<&'a mut Type>) {
    if ty.is_name("nil") {
        return;
    }
    match ty {
        Type::Union(members) => {
            for member in members {
                union_members_mut(member, out);
            }
        }
        Type::Optional(inner) => union_members_mut(inner, out),
        _ => out.push(ty),
    }
}

fn union_members<'a>(ty: &'a Type, out: &mut Vec<&'a Type>) {
    match ty {
        _ if ty.is_name("nil") => {}
        Type::Union(members) => {
            for member in members {
                union_members(member, out);
            }
        }
        Type::Optional(inner) => union_members(inner, out),
        _ => out.push(ty),
    }
}

/// Merges the only member on each side, or else the members whose shape is unique on both.
fn pair(mut typed: Vec<&mut Type>, named: &[&Type]) {
    if typed.len() == 1 && named.len() == 1 {
        if let Some(only) = typed.pop() {
            merge(only, named[0]);
        }
        return;
    }
    let typed_shapes: Vec<Option<Shape>> = typed.iter().map(|ty| shape(ty)).collect();
    let named_shapes: Vec<Option<Shape>> = named.iter().map(|ty| shape(ty)).collect();
    for (i, ty) in typed.into_iter().enumerate() {
        let Some(key) = &typed_shapes[i] else {
            continue;
        };
        if typed_shapes
            .iter()
            .filter(|s| s.as_ref() == Some(key))
            .count()
            != 1
        {
            continue;
        }
        let mut found = named_shapes
            .iter()
            .enumerate()
            .filter(|(_, s)| s.as_ref() == Some(key));
        if let (Some((j, _)), None) = (found.next(), found.next()) {
            merge(ty, named[j]);
        }
    }
}

/// What two printings of one member agree on, whatever names, `read` or quotes they use.
#[derive(PartialEq, Eq)]
enum Shape {
    /// Parameter count, variadic, return count, variadic return.
    Function(usize, bool, usize, bool),
    /// Sorted field keys; `[]` stands for an indexer.
    Table(Vec<String>),
    /// A generic name and its argument count.
    Generic(String, usize),
}

fn shape(ty: &Type) -> Option<Shape> {
    match ty {
        Type::Function(f) => Some(Shape::Function(
            f.params.len(),
            f.variadic.is_some(),
            f.returns.types.len(),
            f.returns.tail.is_some(),
        )),
        Type::Table(entries) => {
            let mut keys: Vec<String> = entries
                .iter()
                .map(|e| match e {
                    Entry::Prop { key, .. } => key.clone(),
                    Entry::Indexer { .. } => "[]".to_owned(),
                })
                .collect();
            keys.sort();
            keys.dedup();
            Some(Shape::Table(keys))
        }
        Type::Name { name, args } if name == "setmetatable" && args.len() == 2 => shape(&args[0]),
        Type::Name { name, args } if !args.is_empty() => {
            Some(Shape::Generic(name.clone(), args.len()))
        }
        _ => None,
    }
}
