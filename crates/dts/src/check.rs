//! Matching Luau items to declarations, and the findings and comment edits that follow.

use std::collections::{BTreeMap, HashMap, HashSet};

use gloss_check::rules::is_public_api;
use gloss_check::{Diagnostic, Rule};
use gloss_edit::TextEdit;
use gloss_model::{Item, Kind, PackageModel};

use crate::doc::{self, JsDoc};
use crate::layout::{self, Comment};
use crate::parse::{Decl, DeclId, DeclKind, DtsFile, Ty};
use crate::{DocsMode, PackageConfig};

/// One package's declarations and what to check them against.
pub struct Input<'a> {
    pub model: &'a PackageModel,
    pub config: &'a PackageConfig,
    pub mode: DocsMode,
    pub files: &'a [DtsFile],
    /// Docs text from the item with this ID, as a comment shows it: on one line, links resolved.
    pub summary: &'a dyn Fn(Option<&str>, &str) -> String,
    /// Members whose parameters sum up several declarations (`[probe] summaries`): their names
    /// are not compared.
    pub loose: &'a [String],
}

/// The findings and comment edits for one package.
#[derive(Debug, Default)]
pub struct Outcome {
    pub diagnostics: Vec<Diagnostic>,
    /// Comment edits by file path; laying out an object type writes all its comments in one.
    pub edits: Vec<(String, TextEdit)>,
    /// How many comments the edits write.
    pub comments: usize,
    /// Comments not written because code comes before the declaration on its line and no body
    /// holds it: path, line and declaration.
    pub skipped: Vec<(String, u32, String)>,
}

/// A declaration: its file and its index there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct At {
    file: usize,
    decl: DeclId,
}

/// Where a path leads: a declaration, or a type, such as what a function returns.
#[derive(Debug, Clone, Copy)]
enum Target<'f> {
    Decl(At),
    Ty(usize, &'f Ty),
}

/// A member of a declaration's value or type.
#[derive(Debug, Clone, Copy)]
struct Member<'f> {
    at: At,
    /// `()` for a call signature or a function itself.
    name: &'f str,
    /// Written in the declaration itself rather than reached through a named type.
    own: bool,
}

/// Utility types whose type arguments give their members.
const UTILITY: [&str; 5] = ["Omit", "Pick", "Partial", "Required", "Readonly"];

/// Words TypeScript rejects as parameter names, so a Luau parameter with one of them can't match.
const RESERVED: [&str; 36] = [
    "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete", "do", "else", "enum",
    "export", "extends", "false", "finally", "for", "function", "if", "import", "in", "instanceof", "new", "null",
    "return", "super", "switch", "this", "throw", "true", "try", "typeof", "var", "void", "while", "with",
];

/// The declarations of one package's files, indexed by name.
struct Env<'f> {
    files: &'f [DtsFile],
    types: HashMap<&'f str, Vec<At>>,
    values: HashMap<&'f str, Vec<At>>,
    /// Dotted paths for messages, such as `Scribe.ScribeModule.new`.
    paths: HashMap<At, String>,
    /// Which type parameters of each generic alias give it members: `T` in `type A<T> = T & B`,
    /// but not in `type C<T> = { f: (value: T) => void }`.
    flows: HashMap<At, Vec<bool>>,
}

impl<'f> Env<'f> {
    fn new(files: &'f [DtsFile]) -> Self {
        let mut env =
            Env { files, types: HashMap::new(), values: HashMap::new(), paths: HashMap::new(), flows: HashMap::new() };
        for (file, dts) in files.iter().enumerate() {
            env.index(file, &dts.top, "");
        }
        env.find_flows();
        env
    }

    /// Fills [`Env::flows`], repeating until nothing changes, since aliases pass parameters on to others.
    fn find_flows(&mut self) {
        let generic = |at: &At| !self.decl(*at).type_params.is_empty();
        let aliases: Vec<At> = self.types.values().flatten().copied().filter(generic).collect();
        for &at in &aliases {
            self.flows.insert(at, vec![false; self.decl(at).type_params.len()]);
        }
        loop {
            let mut found = Vec::new();
            for &at in &aliases {
                let decl = self.decl(at);
                for (index, param) in decl.type_params.iter().enumerate() {
                    if !self.flows[&at][index] && self.reaches(&decl.ty, param) {
                        found.push((at, index));
                    }
                }
            }
            if found.is_empty() {
                return;
            }
            for (at, index) in found {
                if let Some(flows) = self.flows.get_mut(&at) {
                    flows[index] = true;
                }
            }
        }
    }

    /// Whether `ty` gives the members of type parameter `param`.
    fn reaches(&self, ty: &Ty, param: &str) -> bool {
        match ty {
            Ty::Ref { name, .. } if name == param => true,
            Ty::Ref { name, args } => {
                let targets = self.types_named(name);
                let gives = |&(index, arg): &(usize, &Ty)| self.gives_members(name, targets, index, arg);
                let mut given = args.iter().enumerate().filter(gives);
                given.any(|(_, arg)| self.reaches(arg, param))
            }
            Ty::Union(tys) | Ty::Intersection(tys) => tys.iter().any(|ty| self.reaches(ty, param)),
            Ty::Conditional(yes, no) => self.reaches(yes, param) || self.reaches(no, param),
            Ty::Object(_) | Ty::Function { .. } | Ty::Other => false,
        }
    }

    /// Whether type argument `arg`, at `index` in a reference to `name`, gives the reference members: it
    /// does through utility types and aliases that use the parameter as members, and an object type
    /// also does through a type declared elsewhere.
    fn gives_members(&self, name: &str, targets: &[At], index: usize, arg: &Ty) -> bool {
        if targets.is_empty() {
            return matches!(arg, Ty::Object(_)) || UTILITY.contains(&last(name));
        }
        targets.iter().any(|at| self.flows.get(at).and_then(|flows| flows.get(index)) == Some(&true))
    }

    fn index(&mut self, file: usize, ids: &'f [DeclId], prefix: &str) {
        for &id in ids {
            let at = At { file, decl: id };
            let decl = self.decl(at);
            if decl.kind.is_type() {
                self.types.entry(decl.name.as_str()).or_default().push(at);
            }
            if decl.kind.is_value() {
                self.values.entry(decl.name.as_str()).or_default().push(at);
            }
            let path = join(prefix, &decl.name);
            self.paths.insert(at, path.clone());
            if decl.kind == DeclKind::Namespace {
                self.index(file, &decl.children, &path);
            } else {
                self.member_paths(file, decl, &path);
            }
        }
    }

    /// Paths for members, including those of object types inside a declaration.
    fn member_paths(&mut self, file: usize, decl: &'f Decl, path: &str) {
        for &child in &decl.children {
            self.member_path(file, child, path);
        }
        for ty in [&decl.ty, &decl.returns].into_iter().chain(&decl.extends) {
            self.ty_paths(file, ty, path);
        }
    }

    fn member_path(&mut self, file: usize, id: DeclId, prefix: &str) {
        let at = At { file, decl: id };
        let decl = self.decl(at);
        let path = join(prefix, &decl.name);
        self.paths.insert(at, path.clone());
        self.member_paths(file, decl, &path);
    }

    fn ty_paths(&mut self, file: usize, ty: &'f Ty, prefix: &str) {
        match ty {
            Ty::Object(ids) => {
                for &id in ids {
                    self.member_path(file, id, prefix);
                }
            }
            Ty::Ref { args, .. } => args.iter().for_each(|arg| self.ty_paths(file, arg, prefix)),
            Ty::Union(tys) | Ty::Intersection(tys) => tys.iter().for_each(|ty| self.ty_paths(file, ty, prefix)),
            Ty::Conditional(yes, no) => {
                self.ty_paths(file, yes, prefix);
                self.ty_paths(file, no, prefix);
            }
            Ty::Function { returns, .. } => self.ty_paths(file, returns, prefix),
            Ty::Other => {}
        }
    }

    fn decl(&self, at: At) -> &'f Decl {
        &self.files[at.file].decls[at.decl]
    }

    fn path(&self, at: At) -> &str {
        self.paths.get(&at).map_or(self.decl(at).name.as_str(), String::as_str)
    }

    /// Type declarations named like the last part of `name`.
    fn types_named(&self, name: &str) -> &[At] {
        self.types.get(last(name)).map_or(&[], Vec::as_slice)
    }

    /// `type X<T> = Other.X<T>`: a name passed on from another file.
    fn is_reexport(&self, at: At) -> bool {
        let decl = self.decl(at);
        decl.kind == DeclKind::TypeAlias && matches!(&decl.ty, Ty::Ref { name, .. } if last(name) == decl.name)
    }

    /// The members of every target, own ones first where both are found.
    fn members(&self, targets: &[Target<'f>]) -> Vec<Member<'f>> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for target in targets {
            match *target {
                Target::Decl(at) => self.collect_decl(at, true, &mut out, &mut seen),
                Target::Ty(file, ty) => self.collect_ty(file, ty, true, &mut out, &mut seen),
            }
        }
        let mut merged: Vec<Member<'f>> = Vec::new();
        let mut index: HashMap<At, usize> = HashMap::new();
        for member in out {
            match index.get(&member.at) {
                Some(&at) => merged[at].own |= member.own,
                None => {
                    index.insert(member.at, merged.len());
                    merged.push(member);
                }
            }
        }
        merged
    }

    fn collect_decl(&self, at: At, own: bool, out: &mut Vec<Member<'f>>, seen: &mut HashSet<At>) {
        if !seen.insert(at) {
            return;
        }
        let decl = self.decl(at);
        let child = |id: DeclId| {
            let at = At { file: at.file, decl: id };
            Member { at, name: self.decl(at).name.as_str(), own }
        };
        match decl.kind {
            DeclKind::Namespace => {
                let values = decl.children.iter().filter(|&&id| self.decl(At { file: at.file, decl: id }).kind.is_value());
                out.extend(values.map(|&id| child(id)));
            }
            DeclKind::Interface => {
                out.extend(decl.children.iter().map(|&id| child(id)));
                for parent in &decl.extends {
                    self.collect_ty(at.file, parent, false, out, seen);
                }
            }
            DeclKind::Class | DeclKind::Enum => out.extend(decl.children.iter().map(|&id| child(id))),
            DeclKind::TypeAlias | DeclKind::Variable | DeclKind::Property => {
                self.collect_ty(at.file, &decl.ty, own, out, seen);
            }
            DeclKind::Function => out.push(Member { at, name: "()", own }),
            DeclKind::Method | DeclKind::Call => {}
        }
    }

    fn collect_ty(&self, file: usize, ty: &'f Ty, own: bool, out: &mut Vec<Member<'f>>, seen: &mut HashSet<At>) {
        match ty {
            Ty::Object(ids) => {
                for &id in ids {
                    let at = At { file, decl: id };
                    out.push(Member { at, name: self.decl(at).name.as_str(), own });
                }
            }
            Ty::Ref { name, args } => {
                let targets = self.types_named(name);
                for &target in targets {
                    self.collect_decl(target, false, out, seen);
                }
                for (index, arg) in args.iter().enumerate() {
                    if self.gives_members(name, targets, index, arg) {
                        let own = own && matches!(arg, Ty::Object(_));
                        self.collect_ty(file, arg, own, out, seen);
                    }
                }
            }
            Ty::Union(tys) | Ty::Intersection(tys) => {
                for ty in tys {
                    self.collect_ty(file, ty, own, out, seen);
                }
            }
            Ty::Conditional(yes, no) => {
                self.collect_ty(file, yes, own, out, seen);
                self.collect_ty(file, no, own, out, seen);
            }
            Ty::Function { .. } | Ty::Other => {}
        }
    }

    /// The declarations a dotted path names, such as `Scribe.new().Server`, starting from `start`.
    fn follow(&self, start: Vec<Target<'f>>, segments: &[&str]) -> Vec<Target<'f>> {
        let mut current = start;
        for segment in segments {
            let (name, call) = match segment.strip_suffix("()") {
                Some(name) => (name, true),
                None => (*segment, false),
            };
            let mut next: Vec<At> = Vec::new();
            for target in &current {
                if let Target::Decl(at) = *target
                    && self.decl(at).kind == DeclKind::Namespace
                {
                    let children = self.decl(at).children.iter().map(|&id| At { file: at.file, decl: id });
                    next.extend(children.filter(|&child| self.decl(child).name == name));
                }
            }
            next.extend(self.members(&current).iter().filter(|member| member.name == name).map(|member| member.at));
            let mut seen = HashSet::new();
            next.retain(|at| seen.insert(*at));
            current = if call { self.returns(&next) } else { next.into_iter().map(Target::Decl).collect() };
            if current.is_empty() {
                break;
            }
        }
        current
    }

    /// What callable declarations return.
    fn returns(&self, ats: &[At]) -> Vec<Target<'f>> {
        let returns = ats.iter().map(|&at| (at.file, &self.decl(at).returns));
        returns.filter(|(_, ty)| **ty != Ty::Other).map(|(file, ty)| Target::Ty(file, ty)).collect()
    }

    /// Declarations by name, any kind, and not re-exports when there is more.
    fn named(&self, name: &str) -> Vec<At> {
        let mut found: Vec<At> = self.values.get(name).into_iter().flatten().copied().collect();
        for &at in self.types_named(name) {
            if !found.contains(&at) {
                found.push(at);
            }
        }
        without_reexports(self, found)
    }
}

/// Drops re-exports unless they are all there is.
fn without_reexports(env: &Env, found: Vec<At>) -> Vec<At> {
    if found.iter().all(|&at| env.is_reexport(at)) {
        return found;
    }
    found.into_iter().filter(|&at| !env.is_reexport(at)).collect()
}

fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() { name.to_owned() } else { format!("{prefix}.{name}") }
}

fn last(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

/// What a declaration's comment should hold, and where it comes from.
struct Want {
    /// Lower wins: a container's own member, then an inherited one, then a type field.
    rank: u8,
    text: String,
    /// For items: the `@deprecated` tag text, or `None` when not deprecated. Fields leave the tag alone.
    deprecated: Option<Option<String>>,
    /// The Luau item or field, for messages.
    from: String,
}

/// Checks one package's declarations against its model.
pub fn check(input: &Input) -> Outcome {
    let env = Env::new(input.files);
    let mut run = Run {
        input,
        env,
        used: HashSet::new(),
        scopes: Vec::new(),
        wants: BTreeMap::new(),
        params_seen: HashSet::new(),
        out: Outcome::default(),
    };
    run.containers();
    run.types();
    run.unknown();
    run.docs();
    run.out
}

struct Run<'a, 'f> {
    input: &'a Input<'f>,
    env: Env<'f>,
    /// Members that some Luau item or field matched.
    used: HashSet<At>,
    /// Members of mapped declarations, with the Luau item they were checked against.
    scopes: Vec<(Vec<Member<'f>>, String)>,
    wants: BTreeMap<At, Want>,
    params_seen: HashSet<(At, usize)>,
    out: Outcome,
}

impl<'f> Run<'_, 'f> {
    fn model(&self) -> &'f PackageModel {
        self.input.model
    }

    fn containers(&mut self) {
        let model = self.model();
        for id in &model.containers {
            let Some(container) = model.get(id) else { continue };
            if self.skipped(container) {
                continue;
            }
            let targets = self.container_targets(container);
            if targets.is_empty() {
                if is_public_api(model, container) {
                    self.missing(container, None);
                }
                continue;
            }
            let first = targets.iter().find_map(|target| match *target {
                Target::Decl(at) if self.env.decl(at).kind != DeclKind::Function => Some(at),
                _ => None,
            });
            // A callable module's function declaration carries the docs; its namespace needs none.
            let callable = targets.iter().any(|target| {
                matches!(*target, Target::Decl(at) if self.env.decl(at).kind == DeclKind::Function)
            });
            if let Some(at) = first.filter(|_| !callable) {
                self.want_item(at, container, 0);
            }
            let members = self.env.members(&targets);
            for member in model.members(container) {
                if member.kind.is_type() {
                    continue;
                }
                let name = if member.kind == Kind::Callable || member.name == "__call" { "()" } else { member.name.as_str() };
                let matches: Vec<Member<'f>> = members.iter().filter(|found| found.name == name).copied().collect();
                if matches.is_empty() {
                    let holds_container = model.held_container(member).is_some();
                    if is_public_api(model, member) && !holds_container && !self.skipped(member) {
                        let at = first.map(|at| self.env.path(at).to_owned());
                        self.missing(member, at);
                    }
                    continue;
                }
                self.used.extend(matches.iter().map(|found| found.at));
                if self.skipped(member) || hidden(member) {
                    continue;
                }
                for found in &matches {
                    self.want_item(found.at, member, if found.own { 0 } else { 1 });
                }
                let loose = item_keys(model, member).iter().any(|key| self.input.loose.contains(key));
                if member.kind.is_callable() && !loose {
                    self.params(member, &matches);
                }
            }
            self.scopes.push((members, symbol(model, container)));
        }
    }

    /// The declarations a container maps to: by `names`, as the root, by public path, then by name.
    fn container_targets(&self, container: &Item) -> Vec<Target<'f>> {
        if let Some(paths) = self.mapped(container) {
            return paths.iter().flat_map(|path| self.resolve(path)).collect();
        }
        let model = self.model();
        if container.id == model.root {
            return self.roots().into_iter().map(Target::Decl).collect();
        }
        if let Some(path) = &container.public_path {
            let found = self.resolve(path);
            if !found.is_empty() {
                return found;
            }
        }
        let by_name = self.env.named(&container.name);
        if !by_name.is_empty() {
            let (types, values): (Vec<At>, Vec<At>) =
                by_name.iter().partition(|&&at| self.env.decl(at).kind.is_type());
            let preferred = if container.kind == Kind::Class { (types, values) } else { (values, types) };
            let chosen = if preferred.0.is_empty() { preferred.1 } else { preferred.0 };
            return chosen.into_iter().map(Target::Decl).collect();
        }
        let tail = container.public_path.as_deref().map(last).filter(|tail| *tail != container.name);
        tail.map(|tail| self.env.named(tail).into_iter().map(Target::Decl).collect()).unwrap_or_default()
    }

    /// What `export =` names in the package's files.
    fn roots(&self) -> Vec<At> {
        let mut found = Vec::new();
        for file in self.input.files {
            if let Some(name) = &file.export_assign {
                found.extend(self.env.values.get(name.as_str()).into_iter().flatten().copied());
            }
        }
        found
    }

    /// A dotted path; its first part may be the package root's Luau name.
    fn resolve(&self, path: &str) -> Vec<Target<'f>> {
        let segments: Vec<&str> = path.split(['.', ':']).collect();
        let (first, rest) = segments.split_first().expect("split gives one part");
        let start: Vec<At> = if *first == self.model().root { self.roots() } else { self.env.named(first) };
        let start = start.into_iter().map(Target::Decl).collect();
        self.env.follow(start, rest)
    }

    fn types(&mut self) {
        let model = self.model();
        for item in model.items.values() {
            if item.kind != Kind::Type || !is_public_api(model, item) || self.skipped(item) {
                continue;
            }
            let targets: Vec<At> = match self.mapped(item) {
                Some(paths) => paths
                    .iter()
                    .flat_map(|path| self.resolve(path))
                    .filter_map(|target| match target {
                        Target::Decl(at) => Some(at),
                        Target::Ty(..) => None,
                    })
                    .collect(),
                None => {
                    let found = self.env.types_named(&item.name).to_vec();
                    if !found.is_empty() && found.iter().all(|&at| self.env.is_reexport(at)) {
                        continue;
                    }
                    found.into_iter().filter(|&at| !self.env.is_reexport(at)).collect()
                }
            };
            let Some(&first) = targets.first() else {
                self.missing(item, None);
                continue;
            };
            self.want_item(first, item, 0);
            if item.fields.is_empty() {
                continue;
            }
            let targets: Vec<Target<'f>> = targets.into_iter().map(Target::Decl).collect();
            let members = self.env.members(&targets);
            let owner = self.env.path(first).to_owned();
            for field in &item.fields {
                let matches: Vec<Member<'f>> = members.iter().filter(|found| found.name == field.name).copied().collect();
                if matches.is_empty() {
                    let skipped = self.skip_names().any(|skip| skip == format!("{}.{}", item.name, field.name));
                    if !field.name.starts_with('_') && !skipped {
                        self.missing_field(item, &field.name, field.line, &owner);
                    }
                    continue;
                }
                self.used.extend(matches.iter().map(|found| found.at));
                let Some(desc) = field.desc.as_deref().filter(|desc| !desc.trim().is_empty()) else { continue };
                let text = (self.input.summary)(Some(&item.id), desc);
                for found in &matches {
                    let from = format!("{}.{}", symbol(model, item), field.name);
                    self.want(found.at, Want { rank: 2, text: text.clone(), deprecated: None, from });
                }
            }
            self.scopes.push((members, symbol(model, item)));
        }
    }

    /// Members of mapped declarations that no Luau item or field matched.
    fn unknown(&mut self) {
        let mut reported = HashSet::new();
        let scopes = std::mem::take(&mut self.scopes);
        for (members, luau) in &scopes {
            for member in members {
                if member.name == "()" || self.used.contains(&member.at) || !reported.insert(member.at) {
                    continue;
                }
                let decl = self.env.decl(member.at);
                if is_phantom(decl) || self.ts_skipped(member.at) {
                    continue;
                }
                let path = self.env.path(member.at).to_owned();
                let file = &self.input.files[member.at.file];
                let message = format!("`{path}` is declared, but `{luau}` has no `{}` in Luau", member.name);
                let help = format!(
                    "remove the declaration, or list `{path}` in `skip` under [dts] if it is meant for TypeScript only"
                );
                let diagnostic = Diagnostic::new(Rule::DtsUnknown, &file.path, decl.line, message);
                self.out.diagnostics.push(diagnostic.with_symbol(path).with_help(help));
            }
        }
    }

    fn params(&mut self, item: &Item, matches: &[Member<'f>]) {
        let luau = luau_params(item);
        let callables: Vec<(At, &'f [crate::parse::Param])> = matches
            .iter()
            .filter_map(|found| self.env.decl(found.at).params.as_deref().map(|params| (found.at, params)))
            .collect();
        for (index, name) in luau.iter().enumerate() {
            let agrees = callables.iter().any(|(_, params)| {
                params.get(index).is_some_and(|param| param.name.as_deref() == Some(name.as_str()))
            });
            if agrees || RESERVED.contains(&name.as_str()) {
                continue;
            }
            for &(at, params) in &callables {
                let Some(param) = params.get(index) else { continue };
                let Some(ts_name) = param.name.as_deref().filter(|_| !param.rest) else { continue };
                if !self.params_seen.insert((at, index)) {
                    continue;
                }
                let path = self.env.path(at).to_owned();
                let file = &self.input.files[at.file];
                let message = format!(
                    "parameter {} of `{path}` is `{ts_name}` here but `{name}` in Luau",
                    index + 1
                );
                let diagnostic = Diagnostic::new(Rule::DtsParamName, &file.path, param.line, message)
                    .with_symbol(symbol(self.model(), item))
                    .with_help(format!("rename it to `{name}`"));
                self.out.diagnostics.push(diagnostic);
            }
        }
    }

    /// Records what an item's docs give the comment on `at`.
    fn want_item(&mut self, at: At, item: &Item, rank: u8) {
        if hidden(item) {
            return;
        }
        let model = self.model();
        let docs = model.docs_of(item);
        let text = docs.summary.as_deref().unwrap_or_default();
        let text = if text.trim().is_empty() { String::new() } else { (self.input.summary)(Some(&docs.id), text) };
        let deprecated = item.attrs.deprecated.as_ref().map(|deprecated| {
            let since = deprecated.version.as_deref().map(|version| format!("Since {version}."));
            let desc = deprecated.desc.as_deref().filter(|desc| !desc.trim().is_empty());
            let desc = desc.map(|desc| (self.input.summary)(Some(&item.id), desc));
            let note: Vec<String> = since.into_iter().chain(desc).collect();
            note.join(" ")
        });
        self.want(at, Want { rank, text, deprecated: Some(deprecated), from: symbol(model, item) });
    }

    fn want(&mut self, at: At, want: Want) {
        if self.env.decl(at).picked {
            return;
        }
        match self.wants.get(&at) {
            Some(old) if old.rank <= want.rank => {}
            _ => {
                self.wants.insert(at, want);
            }
        }
    }

    /// `dts-docs` findings, and the edits that fix them.
    fn docs(&mut self) {
        let wants = std::mem::take(&mut self.wants);
        let mut by_file: BTreeMap<usize, (Vec<At>, Vec<Comment<'f>>)> = BTreeMap::new();
        for (at, want) in &wants {
            if want.text.is_empty() {
                continue;
            }
            let decl = self.env.decl(*at);
            let existing = decl.doc.as_ref().map(|doc| JsDoc::parse(&doc.text));
            let has_text = existing.as_ref().is_some_and(|doc| !doc.description.is_empty());
            let mode = self.input.config.docs.unwrap_or(self.input.mode);
            if mode == DocsMode::Fill && has_text {
                continue;
            }
            if mode == DocsMode::Sync && has_text && self.agrees(existing.as_ref().expect("has text"), want) {
                continue;
            }
            let path = self.env.path(*at).to_owned();
            let file = &self.input.files[at.file];
            let (message, help) = if has_text {
                (
                    format!("the doc comment of `{path}` differs from the Luau docs of `{}`", want.from),
                    "run `gloss dts --write` to update it",
                )
            } else {
                (
                    format!("`{path}` has no doc comment, but the Luau docs of `{}` give one", want.from),
                    "run `gloss dts --write` to add it",
                )
            };
            let diagnostic = Diagnostic::new(Rule::DtsDocs, &file.path, decl.line, message);
            self.out.diagnostics.push(diagnostic.with_symbol(path).with_help(help));
            let (ats, comments) = by_file.entry(at.file).or_default();
            ats.push(*at);
            comments.push(comment(decl, existing.as_ref(), want));
        }
        for (file, (ats, comments)) in by_file {
            let file = &self.input.files[file];
            let (edits, skipped) = layout::place(file, &comments);
            self.out.comments += comments.len() - skipped.len();
            self.out.edits.extend(edits.into_iter().map(|edit| (file.path.clone(), edit)));
            for index in skipped {
                let at = ats[index];
                self.out.skipped.push((file.path.clone(), self.env.decl(at).line, self.env.path(at).to_owned()));
            }
        }
    }

    fn agrees(&self, existing: &JsDoc, want: &Want) -> bool {
        if existing.text() != doc::one_line(&want.text) {
            return false;
        }
        match &want.deprecated {
            None => true,
            Some(note) => existing.tag_texts("@deprecated") == deprecated_tag(note.as_deref()).into_iter().collect::<Vec<_>>(),
        }
    }

    /// The `names` entry for an item, by name, ID or public path.
    fn mapped(&self, item: &Item) -> Option<Vec<String>> {
        let names = &self.input.config.names;
        let keys = item_keys(self.model(), item);
        keys.iter().find_map(|key| names.get(key.as_str())).map(|names| names.paths())
    }

    fn skip_names(&self) -> impl Iterator<Item = &str> {
        self.input.config.skip.iter().map(String::as_str)
    }

    fn skipped(&self, item: &Item) -> bool {
        let keys = item_keys(self.model(), item);
        self.skip_names().any(|skip| keys.iter().any(|key| key == skip))
    }

    /// A declaration listed in `skip` by its path or a dotted tail of it.
    fn ts_skipped(&self, at: At) -> bool {
        let path = self.env.path(at);
        self.skip_names().any(|skip| path == skip || path.ends_with(&format!(".{skip}")))
    }

    fn missing(&mut self, item: &Item, container: Option<String>) {
        let model = self.model();
        let Some((file, line)) = site(item) else { return };
        let what = if item.kind.is_type() { "type " } else { "" };
        let shown = symbol(model, item);
        let message = format!("{what}`{shown}` has no TypeScript declaration");
        let help = match container {
            Some(container) => format!("declare it in `{container}`, or list `{shown}` in `skip` under [dts]"),
            None => format!("declare it, map it to a declaration in `names` under [dts], or list `{shown}` in `skip`"),
        };
        let diagnostic = Diagnostic::new(Rule::DtsMissing, file, line, message).with_symbol(shown).with_help(help);
        self.out.diagnostics.push(diagnostic);
    }

    fn missing_field(&mut self, item: &Item, field: &str, line: Option<u32>, owner: &str) {
        let Some((file, item_line)) = site(item) else { return };
        let shown = format!("{}.{field}", symbol(self.model(), item));
        let message = format!("field `{shown}` has no TypeScript declaration");
        let help = format!("declare it in `{owner}`, or list `{}.{field}` in `skip` under [dts]", item.name);
        let diagnostic = Diagnostic::new(Rule::DtsMissing, file, line.unwrap_or(item_line), message);
        self.out.diagnostics.push(diagnostic.with_symbol(shown).with_help(help));
    }
}

/// The names `names` and `skip` may give an item: its name, ID, public path and symbol.
fn item_keys(model: &PackageModel, item: &Item) -> Vec<String> {
    let mut keys = vec![item.name.clone(), item.id.clone(), symbol(model, item)];
    keys.extend(item.public_path.clone());
    if item.id.contains(':') {
        keys.push(item.id.replace(':', "."));
    }
    if let Some(id) = item.id.strip_prefix("type ") {
        keys.push(id.to_owned());
    }
    keys
}

/// The item as messages name it: a type without `type ` and the package root.
fn symbol(model: &PackageModel, item: &Item) -> String {
    let Some(ty) = item.id.strip_prefix("type ") else {
        return item.id.clone();
    };
    let root = format!("{}.", model.root);
    match ty.strip_prefix(root.as_str()) {
        Some(name) if !model.root.is_empty() && !name.is_empty() => name.to_owned(),
        _ => ty.to_owned(),
    }
}

fn site(item: &Item) -> Option<(&str, u32)> {
    if let Some(code) = &item.code {
        return Some((&code.file, code.line));
    }
    item.doc.as_ref().or(item.summary_comment.as_ref()).map(|doc| (doc.file.as_str(), doc.line))
}

/// Private items: their docs stay out of declarations.
fn hidden(item: &Item) -> bool {
    item.attrs.private || (item.name.starts_with('_') && !item.name.starts_with("__"))
}

/// TypeScript-only members: `__`-prefixed, or tagged `@hidden` or `@internal`.
fn is_phantom(decl: &Decl) -> bool {
    if decl.name.starts_with("__") {
        return true;
    }
    let doc = decl.doc.as_ref().map(|doc| JsDoc::parse(&doc.text));
    doc.is_some_and(|doc| doc.tags.iter().any(|tag| matches!(doc::tag_name(tag), "@hidden" | "@internal")))
}

/// Luau parameter names in order, up to varargs, without `self` or a `?`.
fn luau_params(item: &Item) -> Vec<String> {
    let names: Vec<&str> = match &item.signature {
        Some(signature) => signature.params.iter().map(|param| param.name.as_str()).collect(),
        None => {
            let Some(code) = &item.code else { return Vec::new() };
            let mut names: Vec<&str> = code.params.iter().map(|param| param.name.as_str()).collect();
            if names.first().is_some_and(|name| matches!(*name, "self" | "_self")) {
                names.remove(0);
            }
            names
        }
    };
    names
        .into_iter()
        .take_while(|name| !name.starts_with("..."))
        .map(|name| name.trim_end_matches('?').to_owned())
        .collect()
}

fn deprecated_tag(note: Option<&str>) -> Option<String> {
    note.map(|note| doc::one_line(&format!("@deprecated {note}")))
}

/// The comment `decl` should have: the wanted text, its own tags kept and `@deprecated` as wanted.
fn comment<'f>(decl: &'f Decl, existing: Option<&JsDoc>, want: &Want) -> Comment<'f> {
    let mut tags: Vec<Vec<String>> = existing.map(|doc| doc.tags.clone()).unwrap_or_default();
    if let Some(note) = &want.deprecated {
        let at = tags.iter().position(|tag| doc::tag_name(tag) == "@deprecated");
        tags.retain(|tag| doc::tag_name(tag) != "@deprecated");
        if let Some(tag) = deprecated_tag(note.as_deref()) {
            tags.insert(at.unwrap_or(tags.len()).min(tags.len()), vec![tag]);
        }
    }
    let gap = existing.is_some_and(|doc| doc.gap);
    Comment { decl, text: want.text.clone(), tags, gap }
}
