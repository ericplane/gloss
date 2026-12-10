//! Alias names back on a tree: subtrees equal to an alias's expansion become the alias name.
//! Types compare as the trees they stand for (a cycle name means its binding, an alias name its
//! expansion), so a match does not depend on how the printer cut cycles into bindings.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::print::{Ctx, write_type};
use crate::{Entry, Pack, Tail, Type, parse};

/// Cycle bindings: what the cycle names of one type stand for.
type Bindings = [(String, Type)];

/// Alias expansions parsed once, to re-sugar many types as [`crate::resugar`] does.
#[derive(Debug, Clone, Default)]
pub struct Aliases {
    /// Every pair, longest expansion first, for text replacement.
    ordered: Vec<(String, String)>,
    /// The expansions that parse, longest first.
    expansions: Vec<Expansion>,
    /// Alias name to its index in `expansions`.
    by_name: HashMap<String, usize>,
    /// The expansions to look for, by [`Aliases::shape`].
    by_shape: HashMap<u64, Vec<usize>>,
    /// The pairs whose expansion does not parse, longest first.
    unparsed: Vec<(String, String)>,
}

/// One alias's expansion, parsed.
#[derive(Debug, Clone)]
struct Expansion {
    /// The expansion without its cycle bindings.
    body: Type,
    bindings: Vec<(String, Type)>,
    /// When the body is only a cycle name (`t1 where t1 = ...`): the binding it names.
    root: Option<usize>,
    /// The alias name, as a type.
    name: Type,
}

impl Expansion {
    /// What the alias is: the body, or the binding the body names.
    fn root(&self) -> &Type {
        match self.root {
            Some(index) => &self.bindings[index].1,
            None => &self.body,
        }
    }
}

impl Aliases {
    /// Reads `(expansion, name)` pairs, as [`crate::resugar`] takes them.
    pub fn new(aliases: &[(String, String)]) -> Aliases {
        let mut ordered: Vec<(String, String)> = aliases
            .iter()
            .map(|(expansion, name)| (expansion.trim().to_owned(), name.clone()))
            .filter(|(expansion, _)| !expansion.is_empty())
            .collect();
        ordered.sort_by_key(|(expansion, _)| std::cmp::Reverse(expansion.len()));

        let mut out = Aliases::default();
        // In `ordered` order, so that ties between aliases go the same way every time.
        let mut wanted = Vec::new();
        for (text, name) in &ordered {
            let (body, bindings) = match parse(text) {
                // A cut text is not the whole expansion.
                Ok(Type::Truncated(_)) => continue,
                Ok(Type::Cycle { body, bindings }) => (*body, bindings),
                Ok(tree) => (tree, Vec::new()),
                Err(_) => {
                    out.unparsed.push((text.clone(), name.clone()));
                    continue;
                }
            };
            let root = bindings
                .iter()
                .position(|(binding, _)| body.is_name(binding));
            let expansion = Expansion {
                body,
                bindings,
                root,
                name: name_type(name),
            };
            // Plain expansions would rename unrelated uses; they still resolve by name.
            if !plain(expansion.root(), &expansion.bindings) {
                wanted.push(out.expansions.len());
            }
            out.by_name
                .entry(name.clone())
                .or_insert(out.expansions.len());
            out.expansions.push(expansion);
        }
        // After `by_name` is complete: shapes read alias names inside expansions.
        for index in wanted {
            let expansion = &out.expansions[index];
            let shape = out.shape(expansion.root(), &expansion.bindings);
            out.by_shape.entry(shape).or_default().push(index);
        }
        out.ordered = ordered;
        out
    }

    /// `ty` with alias names put back, as [`crate::resugar`] gives it.
    pub fn resugar(&self, ty: &str) -> String {
        let Ok(mut tree) = parse(ty) else {
            return replace_text(ty, &self.ordered);
        };
        self.resugar_tree(&mut tree);
        let out = tree.to_string();
        if self.unparsed.is_empty() {
            out
        } else {
            replace_text(&out, &self.unparsed)
        }
    }

    /// The same on a parsed tree, in place, without the expansions that do not parse.
    pub fn resugar_tree(&self, ty: &mut Type) {
        if self.by_shape.is_empty() {
            return;
        }
        match ty {
            Type::Truncated(inner) => self.resugar_tree(inner),
            Type::Cycle { body, bindings } => {
                self.resugar_cycles(body, bindings);
                if bindings.is_empty() {
                    *ty = std::mem::replace(body.as_mut(), Type::Pack(Pack::default()));
                }
            }
            _ => {
                self.sugar(ty, &[]);
            }
        }
    }

    /// Re-sugars a type with cycle bindings, then tidies the bindings up.
    fn resugar_cycles(&self, body: &mut Type, bindings: &mut Vec<(String, Type)>) {
        // A binding that is an alias: its cycle name becomes the alias name.
        let current: &Bindings = bindings;
        let renamed: Vec<(String, Type)> = current
            .iter()
            .filter_map(|(binding, value)| {
                let name = self.find(value, current)?;
                Some((binding.clone(), name.clone()))
            })
            .collect();
        // Subtrees, compared under the bindings as parsed while the tree changes.
        let parsed = bindings.clone();
        let mut changed = !renamed.is_empty();
        changed |= self.sugar(body, &parsed);
        for (binding, value) in bindings.iter_mut() {
            if renamed.iter().all(|(own, _)| own != binding) {
                changed |= self.sugar_children(value, &parsed);
            }
        }
        if changed {
            tidy(body, bindings, &renamed);
        }
    }

    /// Puts alias names on `ty` and its subtrees, outermost first; true when anything changed.
    fn sugar(&self, ty: &mut Type, env: &Bindings) -> bool {
        if let Some(name) = self.find(ty, env) {
            *ty = name.clone();
            return true;
        }
        self.sugar_children(ty, env)
    }

    fn sugar_children(&self, ty: &mut Type, env: &Bindings) -> bool {
        let mut changed = false;
        children_mut(ty, &mut |child| changed |= self.sugar(child, env));
        if changed {
            sort_members(ty);
        }
        changed
    }

    /// The alias name for `ty`, when `ty` is one of the expansions.
    fn find(&self, ty: &Type, env: &Bindings) -> Option<&Type> {
        // A name already is one; a pack or a cut type is no alias.
        let skip = match ty {
            Type::Name { args, .. } => args.is_empty(),
            Type::Pack(_) | Type::Cycle { .. } | Type::Truncated(_) => true,
            _ => false,
        };
        if skip {
            return None;
        }
        self.by_shape
            .get(&self.shape(ty, env))?
            .iter()
            .map(|&index| &self.expansions[index])
            .find(|expansion| Matcher::new(self).same_root(ty, env, expansion))
            .map(|expansion| &expansion.name)
    }

    /// What a cycle name or an alias name stands for, one step.
    fn unfold<'a>(&'a self, ty: &'a Type, env: &'a Bindings) -> Option<(&'a Type, &'a Bindings)> {
        let Type::Name { name, args } = ty else {
            return None;
        };
        if !args.is_empty() {
            return None;
        }
        if let Some((_, value)) = env.iter().find(|(binding, _)| binding == name) {
            return Some((value, env));
        }
        let expansion = &self.expansions[*self.by_name.get(name)?];
        Some((expansion.root(), &expansion.bindings))
    }

    /// `ty`, past the names that stand for something.
    fn resolve<'a>(&'a self, mut ty: &'a Type, mut env: &'a Bindings) -> (&'a Type, &'a Bindings) {
        // A name can stand for another name; a few steps are enough for anything real.
        for _ in 0..8 {
            match self.unfold(ty, env) {
                Some((next, next_env)) => (ty, env) = (next, next_env),
                None => break,
            }
        }
        (ty, env)
    }

    /// A hash of the outlines of `ty` and its children, the same however cycles were cut.
    fn shape(&self, ty: &Type, env: &Bindings) -> u64 {
        let (ty, env) = self.resolve(ty, env);
        let mut hasher = DefaultHasher::new();
        outline(ty, &mut hasher);
        match ty {
            Type::Union(members) | Type::Intersection(members) => {
                // Order-free: a cycle name sorts differently from what it stands for.
                let sum = members
                    .iter()
                    .fold(0u64, |sum, member| sum.wrapping_add(self.head(member, env)));
                sum.hash(&mut hasher);
            }
            _ => children(ty, &mut |child| self.head(child, env).hash(&mut hasher)),
        }
        hasher.finish()
    }

    /// The hash of [`outline`] alone, read through cycle and alias names.
    fn head(&self, ty: &Type, env: &Bindings) -> u64 {
        let (ty, _) = self.resolve(ty, env);
        let mut hasher = DefaultHasher::new();
        outline(ty, &mut hasher);
        hasher.finish()
    }
}

/// What one node is, without its children: its kind, name, keys and sizes.
fn outline(ty: &Type, hasher: &mut DefaultHasher) {
    std::mem::discriminant(ty).hash(hasher);
    match ty {
        Type::Name { name, args } => {
            name.hash(hasher);
            args.len().hash(hasher);
        }
        Type::String(text) | Type::Typeof(text) | Type::Placeholder(text) => text.hash(hasher),
        Type::Boolean(value) => value.hash(hasher),
        Type::Table(entries) => {
            for entry in entries {
                std::mem::discriminant(entry).hash(hasher);
                match entry {
                    Entry::Prop { access, key, .. } => {
                        access.hash(hasher);
                        key.hash(hasher);
                    }
                    Entry::Indexer { access, .. } => access.hash(hasher),
                }
            }
        }
        Type::Function(function) => {
            function.generics.hash(hasher);
            function.params.len().hash(hasher);
            function
                .variadic
                .as_ref()
                .map(std::mem::discriminant)
                .hash(hasher);
            function.returns.types.len().hash(hasher);
            function
                .returns
                .tail
                .as_ref()
                .map(std::mem::discriminant)
                .hash(hasher);
        }
        Type::Union(members) | Type::Intersection(members) => members.len().hash(hasher),
        Type::Pack(pack) => {
            pack.types.len().hash(hasher);
            pack.tail.as_ref().map(std::mem::discriminant).hash(hasher);
        }
        Type::Optional(_) | Type::Negation(_) | Type::Truncated(_) | Type::Cycle { .. } => {}
    }
}

/// Compares types as the trees they stand for, unfolding cycle and alias names.
struct Matcher<'a> {
    aliases: &'a Aliases,
    /// Pairs reached by unfolding a name; one met again is equal, as both trees cycled in step.
    assumed: Vec<(*const Type, *const Type)>,
}

impl<'a> Matcher<'a> {
    fn new(aliases: &'a Aliases) -> Matcher<'a> {
        Matcher {
            aliases,
            assumed: Vec::new(),
        }
    }

    /// Whether `ty`, under the bindings `env`, is the type `expansion` stands for.
    fn same_root(&mut self, ty: &'a Type, env: &'a Bindings, expansion: &'a Expansion) -> bool {
        let root = expansion.root();
        // `ty` can be a binding of `env`, met again through its cycle name.
        self.assumed.push((ty, root));
        self.same_node(ty, env, root, &expansion.bindings)
    }

    fn same(&mut self, a: &'a Type, ea: &'a Bindings, b: &'a Type, eb: &'a Bindings) -> bool {
        if std::ptr::eq(a, b) && std::ptr::eq(ea, eb) {
            return true;
        }
        let (next_a, next_b) = (self.aliases.unfold(a, ea), self.aliases.unfold(b, eb));
        if next_a.is_none() && next_b.is_none() {
            return self.same_node(a, ea, b, eb);
        }
        let (a, ea) = next_a.unwrap_or((a, ea));
        let (b, eb) = next_b.unwrap_or((b, eb));
        let pair: (*const Type, *const Type) = (a, b);
        if self.assumed.contains(&pair) {
            return true;
        }
        self.assumed.push(pair);
        self.same(a, ea, b, eb)
    }

    /// Compares two nodes and then their children.
    fn same_node(&mut self, a: &'a Type, ea: &'a Bindings, b: &'a Type, eb: &'a Bindings) -> bool {
        match (a, b) {
            (Type::Name { name: x, args: xs }, Type::Name { name: y, args: ys }) => {
                x == y && self.same_all(xs, ea, ys, eb)
            }
            (Type::String(x), Type::String(y))
            | (Type::Typeof(x), Type::Typeof(y))
            | (Type::Placeholder(x), Type::Placeholder(y)) => x == y,
            (Type::Boolean(x), Type::Boolean(y)) => x == y,
            (Type::Table(xs), Type::Table(ys)) => {
                xs.len() == ys.len()
                    && xs.iter().zip(ys).all(|pair| match pair {
                        (
                            Entry::Prop { access, key, ty },
                            Entry::Prop {
                                access: other_access,
                                key: other_key,
                                ty: other,
                            },
                        ) => {
                            access == other_access
                                && key == other_key
                                && self.same(ty, ea, other, eb)
                        }
                        (
                            Entry::Indexer { access, key, value },
                            Entry::Indexer {
                                access: other_access,
                                key: other_key,
                                value: other,
                            },
                        ) => {
                            access == other_access
                                && self.same(key, ea, other_key, eb)
                                && self.same(value, ea, other, eb)
                        }
                        _ => false,
                    })
            }
            (Type::Function(f), Type::Function(g)) => {
                // Parameter names do not change the type.
                f.generics == g.generics
                    && f.params.len() == g.params.len()
                    && f.params
                        .iter()
                        .zip(&g.params)
                        .all(|(p, q)| self.same(&p.ty, ea, &q.ty, eb))
                    && self.same_tail(&f.variadic, ea, &g.variadic, eb)
                    && self.same_pack(&f.returns, ea, &g.returns, eb)
            }
            (Type::Union(xs), Type::Union(ys))
            | (Type::Intersection(xs), Type::Intersection(ys)) => self.same_members(xs, ea, ys, eb),
            (Type::Optional(x), Type::Optional(y))
            | (Type::Negation(x), Type::Negation(y))
            | (Type::Truncated(x), Type::Truncated(y)) => self.same(x, ea, y, eb),
            (Type::Pack(x), Type::Pack(y)) => self.same_pack(x, ea, y, eb),
            // A cycle only stands at the top, where it is unwrapped.
            _ => false,
        }
    }

    fn same_all(
        &mut self,
        xs: &'a [Type],
        ea: &'a Bindings,
        ys: &'a [Type],
        eb: &'a Bindings,
    ) -> bool {
        xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| self.same(x, ea, y, eb))
    }

    fn same_pack(&mut self, x: &'a Pack, ea: &'a Bindings, y: &'a Pack, eb: &'a Bindings) -> bool {
        self.same_all(&x.types, ea, &y.types, eb) && self.same_tail(&x.tail, ea, &y.tail, eb)
    }

    fn same_tail(
        &mut self,
        x: &'a Option<Tail>,
        ea: &'a Bindings,
        y: &'a Option<Tail>,
        eb: &'a Bindings,
    ) -> bool {
        match (x, y) {
            (None, None) => true,
            (Some(Tail::Variadic(x)), Some(Tail::Variadic(y))) => self.same(x, ea, y, eb),
            (Some(Tail::Generic(x)), Some(Tail::Generic(y))) => x == y,
            _ => false,
        }
    }

    /// Union or intersection members, paired in any order, since a cycle name changes their sort.
    fn same_members(
        &mut self,
        xs: &'a [Type],
        ea: &'a Bindings,
        ys: &'a [Type],
        eb: &'a Bindings,
    ) -> bool {
        if xs.len() != ys.len() {
            return false;
        }
        let mut used = vec![false; ys.len()];
        for (index, x) in xs.iter().enumerate() {
            // The same place first: that is where the member usually is.
            let order = std::iter::once(index).chain((0..ys.len()).filter(|&other| other != index));
            let mut found = None;
            for other in order {
                if used[other] {
                    continue;
                }
                // What a failed try assumed is not known to hold.
                let mark = self.assumed.len();
                if self.same(x, ea, &ys[other], eb) {
                    found = Some(other);
                    break;
                }
                self.assumed.truncate(mark);
            }
            match found {
                Some(other) => used[other] = true,
                None => return false,
            }
        }
        true
    }
}

/// The alias name as a type: `Value<Data>` reads as a name with an argument.
fn name_type(name: &str) -> Type {
    match parse(name) {
        Ok(ty @ Type::Name { .. }) => ty,
        _ => Type::name(name),
    }
}

/// Whether `ty` is one literal, or plain names (not cycle names) joined by `|`, `&`, `?`, `~`.
fn plain(ty: &Type, bindings: &Bindings) -> bool {
    matches!(ty, Type::String(_) | Type::Boolean(_)) || names_only(ty, bindings)
}

fn names_only(ty: &Type, bindings: &Bindings) -> bool {
    match ty {
        Type::Name { name, args } => {
            args.is_empty() && bindings.iter().all(|(binding, _)| binding != name)
        }
        Type::Union(members) | Type::Intersection(members) => {
            members.iter().all(|member| names_only(member, bindings))
        }
        Type::Optional(inner) | Type::Negation(inner) => names_only(inner, bindings),
        _ => false,
    }
}

/// Plain text replacement, longest expansion first.
fn replace_text(ty: &str, ordered: &[(String, String)]) -> String {
    let mut out = ty.to_owned();
    for (expansion, name) in ordered {
        out = out.replace(expansion.as_str(), name);
    }
    out
}

/// Swaps renamed bindings for their alias names, drops unused ones and inlines those off a cycle.
fn tidy(body: &mut Type, bindings: &mut Vec<(String, Type)>, renamed: &[(String, Type)]) {
    bindings.retain(|(binding, _)| renamed.iter().all(|(own, _)| own != binding));
    for (binding, name) in renamed {
        substitute(body, binding, name);
        for (_, value) in bindings.iter_mut() {
            substitute(value, binding, name);
        }
    }
    // Which bindings the body and each binding name.
    let current: &Bindings = bindings;
    let uses = |ty: &Type| {
        let mut used = vec![false; current.len()];
        mark(ty, current, &mut used);
        used
    };
    let edges: Vec<Vec<bool>> = current.iter().map(|(_, value)| uses(value)).collect();
    let reach = |start: Vec<bool>| {
        let mut seen = start;
        let mut todo: Vec<usize> = (0..seen.len()).filter(|&index| seen[index]).collect();
        while let Some(index) = todo.pop() {
            for (next, &edge) in edges[index].iter().enumerate() {
                if edge && !seen[next] {
                    seen[next] = true;
                    todo.push(next);
                }
            }
        }
        seen
    };
    let live = reach(uses(body));
    let on_cycle: Vec<bool> = (0..current.len())
        .map(|index| reach(edges[index].clone())[index])
        .collect();
    let mut kept = Vec::new();
    let mut inline = Vec::new();
    for (index, binding) in std::mem::take(bindings).into_iter().enumerate() {
        if live[index] && on_cycle[index] {
            kept.push(binding);
        } else if live[index] {
            inline.push(binding);
        }
    }
    if !inline.is_empty() {
        expand(body, &inline);
        for (_, value) in &mut kept {
            expand(value, &inline);
        }
    }
    *bindings = kept;
}

/// Marks the bindings that `ty` names.
fn mark(ty: &Type, bindings: &Bindings, used: &mut [bool]) {
    if let Type::Name { name, args } = ty
        && args.is_empty()
        && let Some(index) = bindings.iter().position(|(binding, _)| binding == name)
    {
        used[index] = true;
        return;
    }
    children(ty, &mut |child| mark(child, bindings, used));
}

/// Writes out the bindings in `inline` where `ty` names them; none may be on a cycle.
fn expand(ty: &mut Type, inline: &Bindings) {
    while let Some((_, value)) = inline.iter().find(|(binding, _)| ty.is_name(binding)) {
        *ty = value.clone();
    }
    children_mut(ty, &mut |child| expand(child, inline));
}

/// Replaces the plain name `from` with `to` everywhere in `ty`.
fn substitute(ty: &mut Type, from: &str, to: &Type) {
    if ty.is_name(from) {
        *ty = to.clone();
    } else {
        children_mut(ty, &mut |child| substitute(child, from, to));
    }
}

/// Calls `f` on each direct subtree of `ty`.
fn children<'a>(ty: &'a Type, f: &mut dyn FnMut(&'a Type)) {
    match ty {
        Type::Name { args: types, .. } | Type::Union(types) | Type::Intersection(types) => {
            types.iter().for_each(f);
        }
        Type::Table(entries) => {
            for entry in entries {
                match entry {
                    Entry::Prop { ty, .. } => f(ty),
                    Entry::Indexer { key, value, .. } => {
                        f(key);
                        f(value);
                    }
                }
            }
        }
        Type::Function(function) => {
            for param in &function.params {
                f(&param.ty);
            }
            if let Some(Tail::Variadic(tail)) = &function.variadic {
                f(tail);
            }
            pack_children(&function.returns, f);
        }
        Type::Optional(inner) | Type::Negation(inner) | Type::Truncated(inner) => f(inner),
        Type::Pack(pack) => pack_children(pack, f),
        Type::Cycle { body, bindings } => {
            f(body);
            for (_, value) in bindings {
                f(value);
            }
        }
        Type::String(_) | Type::Boolean(_) | Type::Typeof(_) | Type::Placeholder(_) => {}
    }
}

fn pack_children<'a>(pack: &'a Pack, f: &mut dyn FnMut(&'a Type)) {
    pack.types.iter().for_each(&mut *f);
    if let Some(Tail::Variadic(tail)) = &pack.tail {
        f(tail);
    }
}

/// Calls `f` on each direct subtree of `ty`, to change it.
fn children_mut(ty: &mut Type, f: &mut dyn FnMut(&mut Type)) {
    match ty {
        Type::Name { args: types, .. } | Type::Union(types) | Type::Intersection(types) => {
            types.iter_mut().for_each(f);
        }
        Type::Table(entries) => {
            for entry in entries {
                match entry {
                    Entry::Prop { ty, .. } => f(ty),
                    Entry::Indexer { key, value, .. } => {
                        f(key);
                        f(value);
                    }
                }
            }
        }
        Type::Function(function) => {
            for param in &mut function.params {
                f(&mut param.ty);
            }
            if let Some(Tail::Variadic(tail)) = &mut function.variadic {
                f(tail);
            }
            pack_children_mut(&mut function.returns, f);
        }
        Type::Optional(inner) | Type::Negation(inner) | Type::Truncated(inner) => f(inner),
        Type::Pack(pack) => pack_children_mut(pack, f),
        Type::Cycle { body, bindings } => {
            f(body);
            for (_, value) in bindings {
                f(value);
            }
        }
        Type::String(_) | Type::Boolean(_) | Type::Typeof(_) | Type::Placeholder(_) => {}
    }
}

fn pack_children_mut(pack: &mut Pack, f: &mut dyn FnMut(&mut Type)) {
    pack.types.iter_mut().for_each(&mut *f);
    if let Some(Tail::Variadic(tail)) = &mut pack.tail {
        f(tail);
    }
}

/// Sorts union or intersection members by their text, as Luau's printer does.
fn sort_members(ty: &mut Type) {
    let (members, ctx) = match ty {
        Type::Union(members) => (members, Ctx::Union),
        Type::Intersection(members) => (members, Ctx::Intersection),
        _ => return,
    };
    let mut keyed: Vec<(String, Type)> = members
        .drain(..)
        .map(|member| {
            let mut text = String::new();
            write_type(&mut text, &member, ctx);
            (text, member)
        })
        .collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    members.extend(keyed.into_iter().map(|(_, member)| member));
}
