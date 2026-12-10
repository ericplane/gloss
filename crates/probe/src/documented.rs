//! Checking shown types against computed ones. Names in a shown type resolve, in order, to
//! generics and Luau types, `[probe.placeholders]`, Moonwave's loose names, exported types, or
//! `typeof(<root>)` for a class; anything else stays as written or makes the check unchecked.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use gloss_model::types::{fills_in, return_values, split_tuple, without_value_name};
use gloss_model::{DocCheck, Item, Kind, NameDiff, PackageModel, Signature, TypePart, Verdict};
use gloss_typetext::{Entry, Function, Pack, Param, Tail, Type};

use crate::config::{ProbeConfig, ROOT};
use crate::module::CheckBlock;
use crate::parse;
use crate::targets::{Slot, Target};

/// Luau's own type names, which never stand for anything else.
const BUILT_IN: &[&str] = &[
    "any", "unknown", "never", "nil", "boolean", "number", "string", "thread", "buffer",
    "vector", "userdata", "true", "false",
];

/// What the type names of one package resolve to.
pub(crate) struct Names<'a> {
    config: &'a ProbeConfig,
    /// The package's root name: `Scribe`.
    root: &'a str,
    /// Exported types by name: `SaveInfo` → `Scribe.SaveInfo`.
    exported: HashMap<&'a str, &'a str>,
    /// Types of the package that are not exported.
    private: BTreeSet<&'a str>,
    /// Rooted classes by their name, type name and methods' `self` type: the class and its roots.
    classes: HashMap<String, (&'a str, &'a [String])>,
}

impl<'a> Names<'a> {
    pub(crate) fn new(package: &'a PackageModel, config: &'a ProbeConfig) -> Names<'a> {
        let mut exported = HashMap::new();
        let mut private = BTreeSet::new();
        for item in package.items.values().filter(|item| item.kind.is_type()) {
            match item.public_path.as_deref() {
                Some(path) => {
                    exported.entry(item.name.as_str()).or_insert(path);
                }
                None => {
                    private.insert(item.name.as_str());
                }
            }
        }
        private.retain(|name| !exported.contains_key(name));
        let mut classes = HashMap::new();
        for item in package.items.values().filter(|item| item.kind == Kind::Class) {
            let Some(roots) = config.roots.get(&item.id) else {
                continue;
            };
            let class = (item.name.as_str(), roots.as_slice());
            classes.insert(item.name.clone(), class);
            if let Some(ty) = package.class_types.get(&item.id).and_then(|id| package.items.get(id)) {
                classes.entry(ty.name.clone()).or_insert(class);
            }
        }
        // The `self` type of a class's methods names the class (`Big` in `Add(self: Big)`).
        for item in package.items.values().filter(|item| item.kind == Kind::Method) {
            let Some(class) = item.parent.as_deref().and_then(|parent| package.items.get(parent)) else {
                continue;
            };
            let Some(entry) = classes.get(&class.name).copied() else {
                continue;
            };
            let self_ty = item
                .code
                .as_ref()
                .and_then(|code| code.params.first())
                .filter(|param| param.name == "self")
                .and_then(|param| param.ty.as_deref())
                .map(str::trim);
            if let Some(ty) = self_ty.filter(|ty| is_identifier(ty) && !BUILT_IN.contains(ty)) {
                classes.entry(ty.to_owned()).or_insert(entry);
            }
        }
        Names {
            config,
            root: &package.root,
            exported,
            private,
            classes,
        }
    }
}

/// A probed member's shown type, before its names are resolved.
#[derive(Debug, Clone)]
pub(crate) struct Shown {
    ty: Type,
    /// The shown names of the fixed parameters, `self` left out: `""` for one without a name.
    pub params: Vec<String>,
    /// A method whose shown signature leaves out `self`: the check puts `self: any` first.
    add_self: bool,
    /// The type's first parameter is `self`, which the check makes `self: any`.
    has_self: bool,
    /// The docs fill in a type the code leaves open on purpose ([`fills_in`]).
    filled: bool,
}

/// The shown type of `target`, its signature or else its type.
/// `None` when nothing shows one; an error when the shown text is no type.
pub(crate) fn shown(package: &PackageModel, target: &Target) -> Option<Result<Shown, String>> {
    match &target.slot {
        Slot::Item(id) => {
            let item = package.items.get(id)?;
            match (&item.signature, &item.ty) {
                (Some(signature), _) if item.kind.is_callable() => {
                    let code_returns = item.code.as_ref().and_then(|code| code.returns.as_deref());
                    Some(from_signature(signature, code_returns).map(|(ty, params)| Shown {
                        ty,
                        params,
                        add_self: target.drop_self,
                        has_self: false,
                        filled: fills_in_code(package, item),
                    }))
                }
                (_, Some(ty)) => Some(from_type(ty, false).map(|shown| Shown {
                    filled: fills_in_code(package, item),
                    ..shown
                })),
                _ => None,
            }
        }
        Slot::Field { ty, name } => {
            let field = package.items.get(ty)?.fields.iter().find(|f| &f.name == name)?;
            Some(from_type(field.ty.as_deref()?, target.drop_self))
        }
    }
}

fn from_type(text: &str, has_self: bool) -> Result<Shown, String> {
    let ty = parse_type(text)?;
    let params = ty
        .as_function()
        .map(|function| {
            function
                .params
                .iter()
                .skip(usize::from(has_self))
                .map(|param| param.name.clone().unwrap_or_default())
                .collect()
        })
        .unwrap_or_default();
    let has_self = has_self && ty.as_function().is_some_and(|f| !f.params.is_empty());
    Ok(Shown {
        ty,
        params,
        add_self: false,
        has_self,
        filled: false,
    })
}

/// Whether a doc type of `item` [fills in](fills_in) a type its code leaves open on purpose.
fn fills_in_code(package: &PackageModel, item: &Item) -> bool {
    let Some(code) = &item.code else {
        return false;
    };
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    if let Some(signature) = &item.signature {
        let skip = code.params.len().saturating_sub(signature.params.len());
        for (shown, code) in signature.params.iter().zip(code.params.iter().skip(skip)) {
            if let (Some(shown), Some(code)) = (shown.ty.as_deref(), code.ty.as_deref()) {
                pairs.push((shown, code));
            }
        }
        let code_returns = code.returns.as_deref().map(return_values).unwrap_or_default();
        if code_returns.len() == signature.returns.len() {
            for (shown, code) in signature.returns.iter().zip(code_returns) {
                if let Some(shown) = shown.ty.as_deref() {
                    pairs.push((shown, code));
                }
            }
        }
    } else if let (Some(shown), Some(code)) = (item.ty.as_deref(), code.ty.as_deref()) {
        pairs.push((shown, code));
    }
    pairs.retain(|(shown, code)| shown.trim() != code.trim());
    if pairs.is_empty() {
        return false;
    }
    let aliases = package.type_aliases();
    pairs.iter().any(|(shown, code)| fills_in(shown, code, &aliases))
}

/// A signature as a function type, with the shown names of its fixed parameters.
fn from_signature(signature: &Signature, code_returns: Option<&str>) -> Result<(Type, Vec<String>), String> {
    let mut function = Function {
        generics: signature.generics.iter().map(|g| g.trim().to_owned()).collect(),
        ..Function::default()
    };
    let mut names = Vec::new();
    for param in &signature.params {
        let name = param.name.trim();
        if name == "self" {
            continue;
        }
        if function.variadic.is_some() {
            return Err(format!("`{name}` comes after the variadic parameter"));
        }
        let text = param.ty.as_deref().map(str::trim).filter(|t| !t.is_empty()).unwrap_or("any");
        if name.starts_with("...") {
            // `...: number`, or `...: T...` for a pack.
            let element = text.strip_prefix("...").unwrap_or(text).trim();
            function.variadic = Some(match pack_name(element) {
                Some(pack) => Tail::Generic(pack.to_owned()),
                None => Tail::Variadic(Box::new(parse_type(element)?)),
            });
            continue;
        }
        if name.is_empty()
            && let Some(tail) = tail(text)?
        {
            function.variadic = Some(tail);
            continue;
        }
        let (name, optional) = match name.strip_suffix('?') {
            Some(name) => (name.trim(), true),
            None => (name, false),
        };
        let mut ty = parse_type(text)?;
        if optional && !matches!(ty, Type::Optional(_)) {
            ty = Type::Optional(Box::new(ty));
        }
        names.push(name.to_owned());
        function.params.push(Param {
            name: (!name.is_empty()).then(|| name.to_owned()),
            ty,
        });
    }
    function.returns = returns(signature, code_returns)?;
    Ok((Type::Function(Box::new(function)), names))
}

/// The returns of a signature as a pack; `...any` when neither docs nor code give any.
fn returns(signature: &Signature, code_returns: Option<&str>) -> Result<Pack, String> {
    if signature.returns.is_empty() {
        return Ok(match code_returns {
            Some(_) => Pack::default(),
            None => Pack {
                types: Vec::new(),
                tail: Some(Tail::Variadic(Box::new(Type::name("any")))),
            },
        });
    }
    let mut pack = Pack::default();
    for ret in &signature.returns {
        let text = ret.ty.as_deref().map(str::trim).filter(|t| !t.is_empty()).unwrap_or("any");
        for value in values(text) {
            if pack.tail.is_some() {
                return Err(format!("`{value}` comes after a variadic return"));
            }
            match tail(value)? {
                Some(tail) => pack.tail = Some(tail),
                None => pack.types.push(parse_type(value)?),
            }
        }
    }
    Ok(pack)
}

/// The values of one documented return: `boolean, string?` is two, `ok: boolean` is `boolean`.
fn values(text: &str) -> Vec<&str> {
    let text = without_value_name(text);
    let values = split_tuple(text).unwrap_or_else(|| split_commas(text));
    values.into_iter().map(without_value_name).collect()
}

/// Splits on commas outside brackets and strings.
fn split_commas(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut depth, mut start) = (0i32, 0);
    let mut quote: Option<char> = None;
    let mut previous = '\0';
    for (at, c) in text.char_indices() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else {
            match c {
                '"' | '\'' => quote = Some(c),
                '(' | '{' | '[' | '<' => depth += 1,
                ')' | '}' | ']' => depth -= 1,
                '>' if previous != '-' => depth -= 1,
                ',' if depth == 0 => {
                    parts.push(text[start..at].trim());
                    start = at + 1;
                }
                _ => {}
            }
        }
        previous = c;
    }
    parts.push(text[start..].trim());
    parts.retain(|part| !part.is_empty());
    parts
}

/// A pack written where a value stands: `...T` or `T...`.
fn tail(text: &str) -> Result<Option<Tail>, String> {
    let text = text.trim();
    if let Some(element) = text.strip_prefix("...") {
        let element = element.trim();
        let element = if element.is_empty() { "any" } else { element };
        return Ok(Some(Tail::Variadic(Box::new(parse_type(element)?))));
    }
    Ok(pack_name(text).map(|name| Tail::Generic(name.to_owned())))
}

/// `T` for a generic pack `T...`.
fn pack_name(text: &str) -> Option<&str> {
    text.strip_suffix("...").map(str::trim).filter(|name| is_identifier(name))
}

fn parse_type(text: &str) -> Result<Type, String> {
    gloss_typetext::parse(text).map_err(|_| format!("`{text}` does not parse as a type"))
}

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A shown type ready to check on one variant.
#[derive(Debug, Clone)]
pub(crate) struct Prepared {
    pub block: CheckBlock,
    /// The shown names of the fixed parameters after `self`.
    params: Vec<String>,
    /// The checked type starts with `self`.
    with_self: bool,
    /// The checked type is a function with generics of its own.
    generic: bool,
    /// The checked type is a table with only an indexer: `{ [string]: GiftReason }`.
    map: bool,
    /// The docs fill in a type the code leaves open on purpose (see [`Shown`]).
    filled: bool,
}

/// The expression a member is reached from: `node.Coins` for `node.Coins.Increment`.
pub(crate) fn root_of(expr: &str) -> &str {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut last = None;
    for (at, c) in expr.char_indices() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            '.' if depth == 0 => last = Some(at),
            _ => {}
        }
    }
    match last {
        Some(at) if at > 0 && is_identifier(&expr[at + 1..]) => &expr[..at],
        _ => expr,
    }
}

/// The check block for `shown` on the variant reached through `expr`.
/// An error says why it cannot be checked.
pub(crate) fn prepare(
    names: &Names,
    target: &Target,
    container: Option<&str>,
    shown: &Shown,
    expr: &str,
) -> Result<Prepared, String> {
    let root = root_of(expr);
    let mut ty = shown.ty.clone();
    // `self` only lines the parameters up; its real type is often wider, so it is not compared.
    let self_ty = Type::name("any");
    if shown.has_self
        && let Type::Function(function) = &mut ty
        && let Some(first) = function.params.first_mut()
    {
        first.ty = self_ty.clone();
    }
    let mut cx = Cx {
        names,
        expr,
        member: &target.id,
        container,
        root,
        bound: Vec::new(),
        aliases: BTreeMap::new(),
    };
    cx.resolve(&mut ty)?;
    let with_self = match &mut ty {
        Type::Function(function) if shown.add_self => {
            function.params.insert(
                0,
                Param {
                    name: Some("self".to_owned()),
                    ty: self_ty,
                },
            );
            true
        }
        _ => shown.has_self,
    };
    let generic = ty.as_function().is_some_and(|f| !f.generics.is_empty());
    let map = matches!(&ty, Type::Table(entries) if matches!(entries.as_slice(), [Entry::Indexer { .. }]));
    let block = CheckBlock {
        aliases: cx.aliases.into_iter().collect(),
        shown: ty.to_string(),
        expr: expr.to_owned(),
    };
    block
        .validate()
        .map_err(|error| format!("the shown type `{}` is no Luau type gloss can check ({error})", block.shown))?;
    Ok(Prepared {
        block,
        params: shown.params.clone(),
        with_self,
        generic,
        map,
        filled: shown.filled,
    })
}

/// Name resolution for one check.
struct Cx<'a, 'b> {
    names: &'b Names<'a>,
    /// The expression the variant is probed through: `node.Settings.Has`.
    expr: &'b str,
    member: &'b str,
    container: Option<&'b str>,
    root: &'b str,
    /// Generics in scope.
    bound: Vec<String>,
    /// Placeholders used: name → type.
    aliases: BTreeMap<String, String>,
}

impl Cx<'_, '_> {
    fn resolve(&mut self, ty: &mut Type) -> Result<(), String> {
        match ty {
            Type::Name { name, args } => {
                for arg in args.iter_mut() {
                    self.resolve(arg)?;
                }
                let name = name.clone();
                if let Some(resolved) = self.name(&name, args)? {
                    *ty = resolved;
                }
            }
            Type::String(_) | Type::Boolean(_) | Type::Typeof(_) => {}
            Type::Table(entries) => {
                for entry in entries {
                    match entry {
                        Entry::Prop { ty, .. } => self.resolve(ty)?,
                        Entry::Indexer { key, value, .. } => {
                            self.resolve(key)?;
                            self.resolve(value)?;
                        }
                    }
                }
            }
            Type::Function(function) => {
                let depth = self.bound.len();
                self.bound.extend(function.generics.iter().map(|generic| {
                    let name = generic.split('=').next().unwrap_or(generic).trim();
                    name.trim_end_matches("...").trim().to_owned()
                }));
                for param in &mut function.params {
                    self.resolve(&mut param.ty)?;
                }
                if let Some(tail) = &mut function.variadic
                    && let Some(value) = self.tail(tail)?
                {
                    function.params.push(Param { name: None, ty: value });
                    function.variadic = None;
                }
                self.pack(&mut function.returns)?;
                self.bound.truncate(depth);
            }
            Type::Union(members) | Type::Intersection(members) => {
                for member in members {
                    self.resolve(member)?;
                }
            }
            Type::Optional(inner) | Type::Negation(inner) => self.resolve(inner)?,
            Type::Pack(pack) => self.pack(pack)?,
            Type::Placeholder(text) => return Err(format!("the shown type has `{text}` in it")),
            Type::Cycle { .. } | Type::Truncated(_) => {
                return Err("the shown type is not one Luau type".to_owned());
            }
        }
        Ok(())
    }

    fn pack(&mut self, pack: &mut Pack) -> Result<(), String> {
        for ty in &mut pack.types {
            self.resolve(ty)?;
        }
        if let Some(tail) = &mut pack.tail
            && let Some(value) = self.tail(tail)?
        {
            pack.types.push(value);
            pack.tail = None;
        }
        Ok(())
    }

    /// A pack's tail: `T...` with a placeholder `T` returns the one value `T` to put in its place.
    fn tail(&mut self, tail: &mut Tail) -> Result<Option<Type>, String> {
        match tail {
            Tail::Variadic(ty) => self.resolve(ty).map(|()| None),
            Tail::Generic(name) => {
                if self.bound.contains(name) {
                    return Ok(None);
                }
                let Some(value) = self.placeholder(name) else {
                    return Ok(None);
                };
                self.aliases.insert(name.clone(), value);
                Ok(Some(Type::name(name)))
            }
        }
    }

    /// What `name<args>` stands for; `None` to keep it as written.
    fn name(&mut self, name: &str, args: &[Type]) -> Result<Option<Type>, String> {
        let (qualifier, last) = match name.rsplit_once('.') {
            Some((qualifier, last)) => (Some(qualifier), last),
            None => (None, name),
        };
        match qualifier {
            None => {
                if self.bound.iter().any(|bound| bound == name) || BUILT_IN.contains(&name) {
                    return Ok(None);
                }
                if let Some(value) = self.placeholder(name) {
                    if !args.is_empty() {
                        return Err(format!("the placeholder `{name}` is given type arguments"));
                    }
                    self.aliases.insert(name.to_owned(), value);
                    return Ok(None);
                }
                if args.is_empty()
                    && let Some(luau) = moonwave(name)
                {
                    return Ok(Some(luau));
                }
            }
            // Roblox enums and paths from the package root are as Luau sees them.
            Some(qualifier) if qualifier == "Enum" || qualifier == self.names.root => return Ok(None),
            Some(_) => {}
        }
        if let Some(path) = self.names.exported.get(last) {
            return Ok(Some(Type::Name {
                name: (*path).to_owned(),
                args: args.to_vec(),
            }));
        }
        if let Some(&(class, roots)) = self.names.classes.get(last) {
            return match roots {
                [root] if args.is_empty() => Ok(Some(Type::Typeof(root.clone()))),
                [_] => Err(format!(
                    "`{name}` is given type arguments, and the probe root of the class `{class}` is one instance"
                )),
                _ => Err(format!(
                    "`{name}` is the class `{class}`, which has {} probe roots; a [probe.placeholders] entry can say which type it means here",
                    roots.len()
                )),
            };
        }
        if self.names.private.contains(last) {
            return Err(format!("`{name}` is not exported, so the probe module cannot name it"));
        }
        Ok(None)
    }

    /// The placeholder `name` for this member, from its most specific scope.
    fn placeholder(&self, name: &str) -> Option<String> {
        let placeholders = &self.names.config.placeholders;
        [Some(self.expr), Some(self.member), Some(self.root), self.container]
            .into_iter()
            .flatten()
            .find_map(|scope| placeholders.get(scope)?.get(name))
            .map(|value| value.replace(ROOT, self.root))
    }
}

/// Moonwave's loose type names as Luau types.
fn moonwave(name: &str) -> Option<Type> {
    let any = || Type::name("any");
    match name {
        // No Luau table type takes both records and arrays, so `table` can only be `any`.
        "table" => Some(any()),
        "function" => Some(Type::Function(Box::new(Function {
            variadic: Some(Tail::Variadic(Box::new(any()))),
            returns: Pack {
                types: Vec::new(),
                tail: Some(Tail::Variadic(Box::new(any()))),
            },
            ..Function::default()
        }))),
        "bool" => Some(Type::name("boolean")),
        "int" | "integer" | "float" | "double" => Some(Type::name("number")),
        _ => None,
    }
}

/// The type errors on one check block's lines.
#[derive(Debug, Clone, Default)]
pub(crate) struct CheckErrors {
    /// On `type T = ...` lines.
    pub placeholders: Vec<String>,
    /// On the line that gives the real value the shown type.
    pub fits: Vec<String>,
    /// On the line that gives a value of the shown type to the real one.
    pub back: Vec<String>,
}

/// The verdict for a prepared check from the errors on its lines and the `computed` type.
pub(crate) fn judge(prepared: &Prepared, errors: &CheckErrors, computed: &str) -> DocCheck {
    let mut check = DocCheck {
        checked: Some(prepared.block.shown.clone()),
        ..DocCheck::default()
    };
    let mut unchecked = |note: String| {
        check.verdict = Verdict::Unchecked;
        check.note = Some(note);
        check.clone()
    };
    if let Some(error) = errors.placeholders.first() {
        return unchecked(format!("a placeholder does not type-check: {}", parse::cut(error)));
    }
    if let Some(error) = errors.fits.iter().chain(&errors.back).find(|e| !parse::is_mismatch(e)) {
        return unchecked(parse::not_checked(error));
    }
    let (fits, back) = (errors.fits.first(), errors.back.first());
    if (fits.is_some() || back.is_some())
        && prepared.generic
        && !gloss_typetext::parse(computed).is_ok_and(|ty| ty.as_function().is_some_and(|f| !f.generics.is_empty()))
    {
        return unchecked("the docs give a generic signature, and the probe sees one instance of it".to_owned());
    }
    check.verdict = match (fits.is_none(), back.is_none()) {
        (true, true) => Verdict::Equivalent,
        (true, false) => Verdict::Imprecise,
        (false, true) => Verdict::DocsWrong,
        (false, false) => Verdict::Unrelated,
    };
    if check.verdict == Verdict::DocsWrong && prepared.filled {
        // The code leaves this type open on purpose, and the docs give the real one.
        check.verdict = Verdict::Imprecise;
        check.note = Some("the docs fill in a type the code leaves open on purpose".to_owned());
        return check;
    }
    if check.verdict == Verdict::DocsWrong && prepared.map && is_record(computed) {
        // A map documented for a frozen table: the values fit, only the keys are more precise.
        check.verdict = Verdict::Imprecise;
        check.note = Some("the docs give a map; the real type is a table with fixed keys".to_owned());
        return check;
    }
    let mut notes = Vec::new();
    let mut part = None;
    for (error, side) in [
        (fits, "the real type does not fit the shown one"),
        (back, "the shown type does not fit the real one"),
    ] {
        let Some(error) = error else {
            continue;
        };
        let explanation = parse::explanation(error);
        if part.is_none() {
            part = parse::part(&explanation).and_then(|found| prepared.part(found));
        }
        // The first reason: the rest are often the same mismatch seen through other parts.
        let mut reasons = explanation.split("; ");
        let first = parse::cut(reasons.next().unwrap_or_default());
        let more = match reasons.count() {
            0 => String::new(),
            n => format!(" (and {n} more)"),
        };
        notes.push(format!("{side}: {first}{more}"));
    }
    check.note = (!notes.is_empty()).then(|| notes.join("; "));
    check.part = part;
    check
}

impl Prepared {
    fn part(&self, part: parse::Part) -> Option<TypePart> {
        match part {
            parse::Part::Return => Some(TypePart::Return),
            parse::Part::Param(n) => {
                let index = n.checked_sub(1 + usize::from(self.with_self))?;
                self.params.get(index).cloned().map(TypePart::Param)
            }
        }
    }
}

/// Whether a computed type is a table with named fields only.
fn is_record(computed: &str) -> bool {
    matches!(
        gloss_typetext::parse(computed),
        Ok(Type::Table(entries)) if !entries.is_empty() && entries.iter().all(|e| matches!(e, Entry::Prop { .. }))
    )
}

/// Shown parameter names that differ from the computed type's, by position.
pub(crate) fn name_diffs(shown: &[String], computed: &str, drop_self: bool) -> Vec<NameDiff> {
    let Ok(ty) = gloss_typetext::parse(computed) else {
        return Vec::new();
    };
    let Some(function) = ty.as_function() else {
        return Vec::new();
    };
    let skip = usize::from(drop_self && !function.params.is_empty());
    let mut diffs = Vec::new();
    for (documented, real) in shown.iter().zip(function.params.iter().skip(skip)) {
        let documented = documented.trim();
        let documented = documented.strip_suffix('?').unwrap_or(documented).trim();
        let Some(real) = real.name.as_deref().map(str::trim) else {
            continue;
        };
        if documented.is_empty() || documented == "self" || documented.starts_with("...") || real.is_empty() || real == "self" {
            continue;
        }
        if documented != real {
            diffs.push(NameDiff {
                documented: documented.to_owned(),
                real: real.to_owned(),
                exprs: Vec::new(),
            });
        }
    }
    diffs
}

/// A member's check from its variants': the worst checked verdict, and every name that differs.
pub(crate) fn combine(variants: &[(&str, &DocCheck)]) -> Option<DocCheck> {
    let worst = variants
        .iter()
        .map(|(_, check)| check.verdict)
        .filter(|verdict| *verdict != Verdict::Unchecked)
        .max()
        .or_else(|| variants.first().map(|_| Verdict::Unchecked))?;
    let with: Vec<&(&str, &DocCheck)> = variants.iter().filter(|(_, check)| check.verdict == worst).collect();
    let first = with.first()?.1;
    let mut names: Vec<NameDiff> = Vec::new();
    for (expr, check) in variants {
        for diff in &check.names {
            match names
                .iter_mut()
                .find(|known| known.documented == diff.documented && known.real == diff.real)
            {
                Some(known) => known.exprs.push((*expr).to_owned()),
                None => names.push(NameDiff {
                    exprs: vec![(*expr).to_owned()],
                    ..diff.clone()
                }),
            }
        }
    }
    for diff in &mut names {
        if diff.exprs.len() == variants.len() {
            diff.exprs.clear();
        }
    }
    Some(DocCheck {
        verdict: worst,
        checked: first.checked.clone(),
        note: first.note.clone(),
        part: first.part.clone(),
        names,
        exprs: with.iter().map(|(expr, _)| (*expr).to_owned()).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::targets::Reason;
    use gloss_model::{Item, Return};

    fn item(id: &str, kind: Kind, public_path: Option<&str>) -> Item {
        let (parent, name) = match id.strip_prefix("type ").unwrap_or(id).rsplit_once(['.', ':']) {
            Some((parent, name)) => (Some(parent.to_owned()), name.to_owned()),
            None => (None, id.to_owned()),
        };
        let parent = if id.starts_with("type ") { None } else { parent };
        serde_json::from_value(serde_json::json!({
            "id": id, "name": name, "kind": kind, "parent": parent, "declared": "docs",
            "public_path": public_path, "summary": null, "description": null, "signature": null,
            "ty": null, "code": null, "doc": null, "summary_comment": null,
        }))
        .unwrap()
    }

    fn signature(params: &[(&str, Option<&str>)], returns: &[Option<&str>]) -> Signature {
        Signature {
            text: String::new(),
            generics: Vec::new(),
            params: params
                .iter()
                .map(|(name, ty)| gloss_model::Param {
                    name: (*name).to_owned(),
                    ty: ty.map(Into::into),
                    desc: None,
                })
                .collect(),
            returns: returns
                .iter()
                .map(|ty| Return {
                    ty: ty.map(Into::into),
                    desc: None,
                })
                .collect(),
        }
    }

    fn package() -> PackageModel {
        let mut items = vec![
            item("Value", Kind::Class, None),
            item("BigValue", Kind::Class, None),
            item("Server", Kind::Namespace, None),
            item("type Scribe.SaveInfo", Kind::Type, Some("Scribe.SaveInfo")),
            item("type Scribe.Bundle", Kind::Type, Some("Scribe.Bundle")),
            item("type Scribe.Big", Kind::Type, None),
            item("type Scribe.Hidden", Kind::Type, None),
        ];
        let mut add = item("BigValue:Add", Kind::Method, None);
        add.code = Some(gloss_model::CodeSource {
            params: vec![
                gloss_model::CodeParam {
                    name: "self".into(),
                    ty: Some("Big".into()),
                },
                gloss_model::CodeParam {
                    name: "other".into(),
                    ty: Some("Big | number".into()),
                },
            ],
            returns: Some("Big".into()),
            ..gloss_model::CodeSource::default()
        });
        add.signature = Some(signature(&[("other", Some("Big | number"))], &[Some("Big")]));
        items.push(add);
        let mut increment = item("Value.Increment", Kind::Function, None);
        increment.signature = Some(signature(
            &[("amount", Some("number")), ("meta?", Some("EconomyMeta")), ("...", Some("any"))],
            &[Some("(boolean, string?)")],
        ));
        items.push(increment);
        let mut get = item("Server.Get", Kind::Function, None);
        get.signature = Some(signature(&[("player", Some("Player"))], &[Some("Value"), Some("SaveInfo")]));
        items.push(get);
        let mut flush = item("Server.Flush", Kind::Function, None);
        flush.signature = Some(signature(
            &[("opts", Some("{ Force: bool?, Rows: { table } }?"))],
            &[],
        ));
        items.push(flush);
        let mut fire = item("Value.Fire", Kind::Function, None);
        fire.signature = Some(signature(&[("", Some("T..."))], &[]));
        fire.code = Some(gloss_model::CodeSource {
            returns: Some("()".into()),
            ..gloss_model::CodeSource::default()
        });
        items.push(fire);
        let mut reasons = item("Scribe.Reasons", Kind::Property, Some("Scribe.Reasons"));
        reasons.ty = Some("{ [string]: Hidden }".into());
        items.push(reasons);
        PackageModel {
            name: "ericplane/scribe".into(),
            root: "Scribe".into(),
            items: items.into_iter().map(|item| (item.id.clone(), item)).collect(),
            ..PackageModel::default()
        }
    }

    fn config() -> ProbeConfig {
        let mut config = ProbeConfig::new("f.luau");
        config.roots.insert("Value".into(), vec!["node.Coins".into(), "node.Music".into()]);
        config.roots.insert("BigValue".into(), vec!["node.Essence.Get()".into()]);
        let mut value = BTreeMap::new();
        value.insert("T".to_owned(), "typeof($root.Get())".to_owned());
        config.placeholders.insert("Value".into(), value);
        let mut server = BTreeMap::new();
        server.insert("Value".to_owned(), "typeof(node)".to_owned());
        config.placeholders.insert("Server".into(), server);
        // One variant's own: the probe expression is the most specific scope.
        let mut coins_fire = BTreeMap::new();
        coins_fire.insert("T".to_owned(), "string".to_owned());
        config.placeholders.insert("node.Coins.Fire".into(), coins_fire);
        config
    }

    fn target(package: &PackageModel, id: &str) -> Target {
        let item = &package.items[id];
        Target {
            slot: Slot::Item(id.into()),
            id: id.into(),
            display: id.into(),
            drop_self: item.kind == Kind::Method,
            function: item.kind.is_callable(),
            reasons: vec![Reason::HandDeclared],
            exprs: Vec::new(),
        }
    }

    /// The checked type and placeholders for `id` on `expr`, or why it cannot be checked.
    fn check(id: &str, expr: &str) -> Result<(String, Vec<(String, String)>), String> {
        let package = package();
        let config = config();
        let names = Names::new(&package, &config);
        let target = target(&package, id);
        let shown = shown(&package, &target).unwrap()?;
        let container = package.items[id].parent.clone();
        let prepared = prepare(&names, &target, container.as_deref(), &shown, expr)?;
        Ok((prepared.block.shown, prepared.block.aliases))
    }

    #[test]
    fn shown_types_as_luau() {
        assert_eq!(
            check("Value.Increment", "node.Coins.Increment").unwrap().0,
            "(amount: number, meta: EconomyMeta?, ...any) -> (boolean, string?)"
        );
        // A method gets `self: any`; its class's `self` type (`Big`) names the class's root.
        assert_eq!(
            check("BigValue:Add", "node.Essence.Get().Add").unwrap().0,
            "(self: any, other: typeof(node.Essence.Get()) | number) -> typeof(node.Essence.Get())"
        );
        let (shown, aliases) = check("Server.Get", "Data.Server.Get").unwrap();
        assert_eq!(shown, "(player: Player) -> (Value, Scribe.SaveInfo)");
        assert_eq!(aliases, [("Value".to_owned(), "typeof(node)".to_owned())]);
        assert_eq!(
            check("Server.Flush", "Data.Server.Flush").unwrap().0,
            "(opts: { Force: boolean?, Rows: {any} }?) -> (...any)"
        );
        let (shown, aliases) = check("Value.Fire", "node.Music.Fire").unwrap();
        assert_eq!(shown, "(T) -> ()");
        assert_eq!(aliases, [("T".to_owned(), "typeof(node.Music.Get())".to_owned())]);
        let (_, aliases) = check("Value.Fire", "node.Coins.Fire").unwrap();
        assert_eq!(aliases, [("T".to_owned(), "string".to_owned())]);
        assert!(check("Scribe.Reasons", "Scribe.Reasons").unwrap_err().contains("`Hidden` is not exported"));
    }

    #[test]
    fn roots_of_expressions() {
        assert_eq!(root_of("node.Coins.Increment"), "node.Coins");
        assert_eq!(root_of("Scribe.new"), "Scribe");
        assert_eq!(root_of("Scribe.OnIssue:Connect(function() end).Connected"), "Scribe.OnIssue:Connect(function() end)");
        assert_eq!(root_of("node.Essence.Get().Add"), "node.Essence.Get()");
        assert_eq!(root_of("Data"), "Data");
        assert_eq!(root_of("Net.Group(\"a.b\")"), "Net.Group(\"a.b\")");
        assert_eq!(values("(onCooldown: boolean, remaining: number)"), ["boolean", "number"]);
        assert_eq!(values("boolean, string?"), ["boolean", "string?"]);
        assert_eq!(values("(Player) -> ()"), ["(Player) -> ()"]);
        assert_eq!(values("Map<string, number>"), ["Map<string, number>"]);
    }

    fn prepared(shown: &str, params: &[&str], with_self: bool, generic: bool, map: bool) -> Prepared {
        Prepared {
            block: CheckBlock {
                aliases: Vec::new(),
                shown: shown.into(),
                expr: "x".into(),
            },
            params: params.iter().map(|p| (*p).to_owned()).collect(),
            with_self,
            generic,
            map,
            filled: false,
        }
    }

    fn errors(fits: &[&str], back: &[&str]) -> CheckErrors {
        CheckErrors {
            placeholders: Vec::new(),
            fits: fits.iter().map(|e| (*e).to_owned()).collect(),
            back: back.iter().map(|e| (*e).to_owned()).collect(),
        }
    }

    #[test]
    fn docs_that_fill_in_open_code_are_imprecise_not_wrong() {
        // Scribe's `Server.GetProductState`: docs say `ProductState`, the code `string`.
        let mut state = prepared("(player: Player, name: string) -> Scribe.ProductState", &["player", "name"], false, false, false);
        state.filled = true;
        let fits = "Expected this to be '(Player, string) -> ProductState' but got '(Player, string) -> string';                     Expected the return type to be `ProductState`, but got `string`";
        let real = "(player: Player, name: string) -> string";
        let check = judge(&state, &errors(&[fits], &[]), real);
        assert_eq!(check.verdict, Verdict::Imprecise);
        assert_eq!(check.note.as_deref(), Some("the docs fill in a type the code leaves open on purpose"));
        state.filled = false;
        assert_eq!(judge(&state, &errors(&[fits], &[]), real).verdict, Verdict::DocsWrong);
    }

    #[test]
    fn verdicts_from_the_two_lines() {
        let plain = prepared("(amount: number, meta: Scribe.EconomyMeta?) -> number", &["amount", "meta"], false, false, false);
        let real = "(amount: number, meta: (boolean | EconomyMeta)?) -> number";
        assert_eq!(judge(&plain, &errors(&[], &[]), real).verdict, Verdict::Equivalent);

        // Real luau-lsp 1.70.1 text for `Value.Increment` on a number node.
        let back = "Expected this to be '(number, boolean | EconomyMeta?) -> number' but got '(number, EconomyMeta?) -> number'; \
                    this is because * Expected the 2nd parameter to be a supertype of `boolean`, but got `EconomyMeta?`";
        let imprecise = judge(&plain, &errors(&[], &[back]), real);
        assert_eq!(imprecise.verdict, Verdict::Imprecise);
        assert_eq!(imprecise.part, Some(TypePart::Param("meta".into())));
        assert_eq!(
            imprecise.note.as_deref(),
            Some("the shown type does not fit the real one: Expected the 2nd parameter to be a supertype of `boolean`, but got `EconomyMeta?`")
        );

        let max = prepared("(self: typeof(node.Essence), x: number) -> number?", &["x"], true, false, false);
        let fits = "Expected this to be '() -> number?' but got '() -> string'; Expected the return type to be `number?`, but got `string`";
        let wrong = judge(&max, &errors(&[fits], &[]), "() -> string");
        assert_eq!(wrong.verdict, Verdict::DocsWrong);
        assert_eq!(wrong.part, Some(TypePart::Return));
        let first = "Expected this to be 'a' but got 'b'; this is because * Expected the 2nd parameter to be a supertype of `string`, but got `number`";
        let unrelated = judge(&max, &errors(&[first], &[fits]), "() -> string");
        assert_eq!(unrelated.verdict, Verdict::Unrelated);
        assert_eq!(unrelated.part, Some(TypePart::Param("x".into())));
        let several = "Expected this to be 'a' but got 'b'; this is because * Expected the 2nd parameter to be a supertype of `string`, \
                       but got `number` * Expected the return type to be `number?`, but got `string`";
        assert_eq!(
            judge(&max, &errors(&[several], &[]), "() -> string").note.as_deref(),
            Some(
                "the real type does not fit the shown one: Expected the 2nd parameter to be a supertype of `string`, \
                 but got `number` (and 1 more)"
            )
        );

        let unknown = judge(&plain, &errors(&["Unknown type 'Scribe.Signal'"], &["Unknown type 'Scribe.Signal'"]), real);
        assert_eq!(unknown.verdict, Verdict::Unchecked);
        assert_eq!(unknown.note.as_deref(), Some("Unknown type 'Scribe.Signal'"));
        let reduced = "Expected this to be 'a' but got 'b'; Expected the reduced form of the return type to be `never`, but got `x`";
        assert_eq!(judge(&plain, &errors(&[reduced], &[]), real).verdict, Verdict::Unchecked);
        let generic = prepared("<T>(x: T) -> T", &["x"], false, true, false);
        assert_eq!(judge(&generic, &errors(&[fits], &[]), "(number) -> number").verdict, Verdict::Unchecked);
        assert_eq!(judge(&generic, &errors(&[fits], &[]), "<T>(T) -> T").verdict, Verdict::DocsWrong);
        let mut placeholder = errors(&[], &[]);
        placeholder.placeholders.push("Type 'number' does not have key 'x'".into());
        assert_eq!(judge(&plain, &placeholder, real).verdict, Verdict::Unchecked);

        let map = prepared("{ [string]: Scribe.GiftReason }", &[], false, false, true);
        let fits = "Expected this to be '{ [string]: GiftReason }' but got '{ read Busy: GiftReason }'";
        let reasons = judge(&map, &errors(&[fits], &[]), "{ read Busy: GiftReason, read Gone: GiftReason }");
        assert_eq!(reasons.verdict, Verdict::Imprecise);
        assert_eq!(judge(&map, &errors(&[fits], &[]), "{ [string]: number }").verdict, Verdict::DocsWrong);
    }

    #[test]
    fn names_by_position() {
        let shown: Vec<String> = ["player", "opts?", "...", ""].iter().map(|s| (*s).to_owned()).collect();
        let diffs = name_diffs(&shown, "(player: Player, options: {}?, ...any) -> boolean", false);
        assert_eq!(
            diffs,
            [NameDiff {
                documented: "opts".into(),
                real: "options".into(),
                exprs: Vec::new()
            }]
        );
        // `self` first in the real type of a method; no names in it at all.
        let shown = vec!["value".to_owned()];
        assert_eq!(name_diffs(&shown, "(self: Node, name: string) -> ()", true)[0].real, "name");
        assert!(name_diffs(&shown, "(Node, string) -> ()", true).is_empty());
        assert!(name_diffs(&shown, "number", false).is_empty());
    }

    #[test]
    fn worst_verdict_of_the_variants() {
        let check = |verdict, names: &[(&str, &str)]| DocCheck {
            verdict,
            note: Some(format!("{verdict:?}")),
            names: names
                .iter()
                .map(|(documented, real)| NameDiff {
                    documented: (*documented).into(),
                    real: (*real).into(),
                    exprs: Vec::new(),
                })
                .collect(),
            ..DocCheck::default()
        };
        let coins = check(Verdict::Imprecise, &[("value", "item")]);
        let essence = check(Verdict::Unrelated, &[("value", "item")]);
        let settings = check(Verdict::Unchecked, &[("value", "name")]);
        let combined = combine(&[("node.Coins.Add", &coins), ("node.Essence.Add", &essence), ("node.Settings.Add", &settings)]).unwrap();
        assert_eq!(combined.verdict, Verdict::Unrelated);
        assert_eq!(combined.exprs, ["node.Essence.Add"]);
        assert_eq!(combined.note.as_deref(), Some("Unrelated"));
        assert_eq!(combined.names.len(), 2);
        assert_eq!(combined.names[0].exprs, ["node.Coins.Add", "node.Essence.Add"]);
        assert_eq!(combined.names[1].exprs, ["node.Settings.Add"]);

        let all = combine(&[("a.X", &coins), ("b.X", &coins)]).unwrap();
        assert!(all.names[0].exprs.is_empty());
        assert_eq!(combine(&[("a.X", &settings)]).unwrap().verdict, Verdict::Unchecked);
        assert!(combine(&[]).is_none());
    }
}
