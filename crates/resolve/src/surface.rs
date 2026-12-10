//! The public surface of a package: what a consumer reaches from the entry's `return`, plus
//! its exported types. A small abstract interpreter follows values over the lowered syntax; a
//! table built by a call is an object, walked only on call-result paths (`Scribe.new().Server`).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gloss_syntax::{
    Binding, CallValue, CallbackType, Comment, Decl, DeclId, DeclKind, FieldKey, FileSyntax,
    FunctionSig, Leading, NamePath, ScopeId, TableField, TypeFieldKey, Value, render_generics,
};
use serde::Serialize;

use crate::modules::{Inst, Modules, Target};
use crate::project::{Package, normalize};

/// The public surface of one package.
#[derive(Debug, Clone, Serialize)]
pub struct Surface {
    /// The package name.
    pub package: String,
    /// The entry module.
    pub entry: PathBuf,
    /// The local the entry returns (`Net`), else the package's short name.
    pub root: String,
    /// Public items in walk order (source order, depth first), then the exported types.
    pub items: Vec<PublicItem>,
    /// What could not be followed, and why.
    pub unresolved: Vec<Unresolved>,
    /// Every file read, for [`DeclRef`] lookups: the package tree and anything required.
    #[serde(skip)]
    pub files: BTreeMap<PathBuf, FileSyntax>,
    /// Per file, the top-level locals holding a `require` of another file read.
    #[serde(skip)]
    pub requires: BTreeMap<PathBuf, BTreeMap<String, PathBuf>>,
}

impl Surface {
    /// The declaration a type name in `file` stands for (`Types.Connection` or a bare name),
    /// following re-exports but not into type functions. `None` when it cannot be followed.
    pub fn type_decl(&self, file: &Path, module: Option<&str>, name: &str) -> Option<(PathBuf, DeclId)> {
        let mut file = file.to_path_buf();
        let mut module = module.map(str::to_string);
        let mut name = name.to_string();
        let mut found: Option<(PathBuf, DeclId)> = None;
        for _ in 0..MAX_TYPE_HOPS {
            let target = match &module {
                None => file.clone(),
                Some(module) => match self.requires.get(&file).and_then(|locals| locals.get(module)) {
                    Some(target) => target.clone(),
                    None => break,
                },
            };
            let Some(syntax) = self.files.get(&target) else { break };
            let Some(decl) = syntax
                .type_alias(&name)
                .map(|(decl, _)| decl)
                .or_else(|| syntax.type_function(&name).map(|(decl, _)| decl))
            else {
                break;
            };
            let is_function = matches!(syntax.decls.get(decl).map(|d| &d.kind), Some(DeclKind::TypeFunction(_)));
            // An alias that applies a type function is a type of its own.
            if (found.is_some() && is_function) || found.as_ref() == Some(&(target.clone(), decl)) {
                break;
            }
            found = Some((target.clone(), decl));
            let Some(DeclKind::TypeAlias(alias)) = syntax.decls.get(decl).map(|d| &d.kind) else { break };
            let Some(reference) = alias.reference.as_ref().filter(|_| alias.is_forwarding()) else { break };
            if reference.module.is_none() && reference.name == alias.name {
                break;
            }
            file = target;
            module = reference.module.clone();
            name = reference.name.clone();
        }
        found
    }

    pub fn file(&self, path: &Path) -> Option<&FileSyntax> {
        self.files.get(path)
    }

    /// The statement a reference points at.
    pub fn decl(&self, r: &DeclRef) -> Option<&Decl> {
        self.files.get(&r.file)?.decls.get(r.decl?)
    }

    /// The comment run directly above the referenced declaration or field.
    pub fn comments(&self, r: &DeclRef) -> &[Comment] {
        match self.files.get(&r.file) {
            Some(file) => file.comments.get(r.comments.start..r.comments.end).unwrap_or(&[]),
            None => &[],
        }
    }

    /// The first item with this path (values before types).
    pub fn item(&self, path: &str) -> Option<&PublicItem> {
        self.items.iter().find(|item| item.path == path)
    }
}

/// One public item. Paths use `.`, `:` before a method and `()` after a call; an exported
/// type's fields go under the type's name. `(path, kind.is_type())` is unique.
#[derive(Debug, Clone, Serialize)]
pub struct PublicItem {
    pub path: String,
    pub kind: ItemKind,
    pub via: Via,
    /// Where the member is declared: a statement, a table-constructor field or a type field.
    pub decl: Option<DeclRef>,
    /// Where the value is defined, when elsewhere: `local Server = {}` for `Net.Server = Server`.
    pub definition: Option<DeclRef>,
    /// The type declaration behind the item: a re-export's original, a cast's alias, or the
    /// container type's field.
    pub type_origin: Option<DeclRef>,
    /// One-line signature named by `path`: `Net.Define<D>(name: string, defs: D): Bundle<D>`.
    pub signature: Option<String>,
    /// The declared type: a cast or annotation, a type field's type, or an exported type's body.
    pub type_text: Option<String>,
    /// The file `type_text` is written in, where its type names resolve.
    pub type_file: Option<PathBuf>,
    /// The local or function name the value has where it is defined.
    pub binding: Option<String>,
    /// The path the same table or function is listed under with its members.
    pub alias_of: Option<String>,
    /// A path segment starts with `_`; such members are listed but not walked into.
    pub private: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub enum ItemKind {
    /// A table whose members include functions or other namespaces.
    Namespace,
    /// A namespace used as a metatable or holding methods.
    Class,
    /// A table holding only data (constants, enums).
    Table,
    Function,
    /// A function taking `self`.
    Method,
    /// The `__call` metamethod of a table's metatable: the table is callable.
    Callable,
    /// A non-table value: constant, object built by a call, cast value.
    Property,
    /// A member whose value could not be determined (see `unresolved`).
    Value,
    /// An exported type alias.
    Type,
    /// An exported type function.
    TypeFunction,
}

impl ItemKind {
    /// True for items in the type namespace.
    pub fn is_type(self) -> bool {
        matches!(self, ItemKind::Type | ItemKind::TypeFunction)
    }

    pub fn label(self) -> &'static str {
        match self {
            ItemKind::Namespace => "namespace",
            ItemKind::Class => "class",
            ItemKind::Table => "table",
            ItemKind::Function => "function",
            ItemKind::Method => "method",
            ItemKind::Callable => "callable",
            ItemKind::Property => "property",
            ItemKind::Value => "value",
            ItemKind::Type => "type",
            ItemKind::TypeFunction => "type-function",
        }
    }
}

/// How an item was reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub enum Via {
    /// The value the entry module returns.
    Root,
    /// Field access from the root.
    Member,
    /// The `__call` metamethod of a public table's metatable.
    Metatable,
    /// Inside the value a public function returns (the path holds `()`).
    CallResult,
    /// A field of the type a public table is cast to, with no code member of that name.
    TypeField,
    /// An exported type alias or type function of the entry module.
    ExportedType,
    /// A field of an exported table type.
    ExportedTypeField,
    /// A type a public signature, field or exported type names but the entry does not export.
    /// Its path is the bare name, or `Module.Name` when two share a name.
    ReferencedType,
    /// A field of a referenced table type.
    ReferencedTypeField,
}

impl Via {
    pub fn label(self) -> &'static str {
        match self {
            Via::Root => "root",
            Via::Member => "member",
            Via::Metatable => "metatable",
            Via::CallResult => "call-result",
            Via::TypeField => "type-field",
            Via::ExportedType => "exported-type",
            Via::ExportedTypeField => "exported-type-field",
            Via::ReferencedType => "referenced-type",
            Via::ReferencedTypeField => "referenced-type-field",
        }
    }
}

/// A pointer into a [`FileSyntax`] held by [`Surface::files`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeclRef {
    pub file: PathBuf,
    /// Line of the declaration or field.
    pub line: u32,
    /// The statement; `None` for a table constructor written directly in a `return`.
    pub decl: Option<DeclId>,
    /// Set when the item is a field inside the statement.
    pub field: Option<FieldRef>,
    /// The comment run directly above (indices into `FileSyntax::comments`).
    pub comments: CommentRun,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub enum FieldRef {
    /// Indices into nested table constructors, outermost first, from the statement's value.
    Table(Vec<usize>),
    /// Index into the type alias's `fields`.
    Type(usize),
}

/// The leading comments of a declaration: `FileSyntax::comments[start..end]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CommentRun {
    pub start: usize,
    pub end: usize,
    /// A blank line separates the run from the declaration.
    pub blank_line_after: bool,
}

impl CommentRun {
    fn of(leading: &Leading) -> Self {
        CommentRun {
            start: leading.comments.start,
            end: leading.comments.end,
            blank_line_after: leading.blank_line_after,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.start >= self.end
    }
}

/// Something that could not be followed statically.
#[derive(Debug, Clone, Serialize)]
pub struct Unresolved {
    pub reason: Reason,
    pub detail: String,
    /// The public item it leaves incomplete, if any.
    pub path: Option<String>,
    /// Where following stopped.
    pub location: Location,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Location {
    pub file: PathBuf,
    pub line: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub enum Reason {
    /// Another package or the engine, such as `game:GetService(...)` or a `Packages` folder.
    External,
    /// A require inside the package that does not lead to a module.
    RequireFailed,
    /// A require whose argument is not a static path.
    DynamicRequire,
    /// The value is the result of a call that could not be followed.
    CallResult,
    /// The value comes from a function parameter.
    Parameter,
    /// An undeclared global.
    Global,
    /// A field that the table does not define statically.
    MissingMember,
    /// A module or function with no value to return.
    NoReturn,
    /// The file did not parse; its declarations are a best-effort recovery.
    ParseError,
    /// A type a re-export or cast names could not be found.
    TypeNotFound,
    /// A value defined in terms of itself.
    Recursion,
    /// A depth or work limit was hit.
    Limit,
}

impl Reason {
    pub fn label(self) -> &'static str {
        match self {
            Reason::External => "external",
            Reason::RequireFailed => "require-failed",
            Reason::DynamicRequire => "dynamic-require",
            Reason::CallResult => "call-result",
            Reason::Parameter => "parameter",
            Reason::Global => "global",
            Reason::MissingMember => "missing-member",
            Reason::NoReturn => "no-return",
            Reason::ParseError => "parse-error",
            Reason::TypeNotFound => "type-not-found",
            Reason::Recursion => "recursion",
            Reason::Limit => "limit",
        }
    }
}

/// The public surface of `package`. Never panics; problems go to [`Surface::unresolved`].
pub fn surface(package: &Package) -> Surface {
    surface_with(package, &Overlay::new())
}

/// File texts to read instead of the disk, by path; `None` stands for a deleted file.
pub type Overlay = BTreeMap<PathBuf, Option<String>>;

/// [`surface`], reading the source files in `overlay` from it. Keys are absolute paths, and
/// are normalized. Manifests, `.luaurc` files and folder listings are still read from disk.
pub fn surface_with(package: &Package, overlay: &Overlay) -> Surface {
    let owned = package.clone();
    let overlay: Overlay =
        overlay.iter().map(|(path, text)| (normalize(path), text.clone())).collect();
    let result = gloss_syntax::with_large_stack(move || {
        let mut ctx = Ctx::new(owned);
        ctx.overlay = overlay;
        ctx.run()
    });
    result.unwrap_or_else(|| Surface {
        package: package.name.clone(),
        entry: package.entry.clone(),
        root: package.short_name().to_string(),
        items: Vec::new(),
        unresolved: vec![Unresolved {
            reason: Reason::Limit,
            detail: "the surface walk panicked".to_string(),
            path: None,
            location: Location { file: package.entry.clone(), line: 1 },
        }],
        files: BTreeMap::new(),
        requires: BTreeMap::new(),
    })
}

type FileId = usize;
/// Where a table's members are written: a root in a file, and the field path below it.
type MemberRoot = (FileId, RootKey, Vec<String>);

/// Nested evaluation depth (value inside value, call inside call).
const MAX_EVAL_DEPTH: u32 = 48;
/// Table nesting the walk descends into.
const MAX_WALK_DEPTH: u32 = 10;
/// Total evaluation steps per package.
const BUDGET: usize = 4_000_000;
/// Re-export hops followed for a type.
const MAX_TYPE_HOPS: usize = 8;
/// Tables the planning pass visits per package.
const MAX_FRAMES: usize = 20_000;
/// Type-name lookups the referenced-types pass may make.
const MAX_TYPE_LOOKUPS: usize = 200_000;
/// A referenced table type with more fields than this is listed without them.
const MAX_REFERENCED_FIELDS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Root {
    /// A `local`: its value, reassignments, and every `l.x = ...` or `function l.x()`.
    Local { file: FileId, decl: DeclId },
    /// An undeclared global assigned in the file.
    Global { file: FileId, name: String },
    /// A table constructor in a `return`: `scopes[scope].returns[ret].values[value]`.
    Return { file: FileId, scope: ScopeId, ret: usize, value: usize },
}

/// A table location: a root and a field path below it. One table can have several.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Place {
    root: Root,
    path: Vec<String>,
}

impl Place {
    fn root(root: Root) -> Self {
        Place { root, path: Vec::new() }
    }

    fn child(&self, name: &str) -> Self {
        let mut path = self.path.clone();
        path.push(name.to_string());
        Place { root: self.root.clone(), path }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum RootKey {
    Local(DeclId),
    Global(String),
}

/// Where a value is evaluated: names resolve in `scope` at `byte`; `line` is for messages.
#[derive(Debug, Clone, Copy)]
struct At {
    file: FileId,
    scope: ScopeId,
    byte: usize,
    line: u32,
}

impl At {
    fn decl(file: FileId, decl: &Decl) -> Self {
        At { file, scope: decl.scope, byte: decl.span.start_byte, line: decl.span.start_line }
    }

    fn with_line(self, line: u32) -> Self {
        At { line, ..self }
    }
}

#[derive(Debug, Clone)]
struct Problem {
    reason: Reason,
    detail: String,
    file: FileId,
    line: u32,
}

impl Problem {
    fn new(reason: Reason, detail: impl Into<String>, at: &At) -> Self {
        Problem { reason, detail: detail.into(), file: at.file, line: at.line }
    }
}

#[derive(Debug, Clone)]
struct FuncRef {
    file: FileId,
    sig: FunctionSig,
    /// Declared with `:`.
    is_method: bool,
    /// The `function`/`local function` declaration, if it is one.
    decl: Option<DeclId>,
    /// The display name (`Server.build`, `buildBundle`), when declared.
    name: Option<String>,
}

impl FuncRef {
    fn takes_self(&self) -> bool {
        self.is_method || self.sig.takes_self()
    }
}

#[derive(Debug, Clone)]
enum Shape {
    Table(Vec<Place>),
    Function(FuncRef),
    Opaque(String),
    Unknown(Problem),
}

/// A resolved type alias or type function.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TypeRef {
    file: FileId,
    decl: DeclId,
}

#[derive(Debug, Clone)]
struct Abs {
    shape: Shape,
    /// The alias the value is cast or annotated to, when it resolves.
    ty: Option<TypeRef>,
    /// The cast or annotation text (outermost wins; `any` is ignored).
    type_text: Option<String>,
    /// The file `type_text` is written in.
    type_file: Option<FileId>,
    /// Produced by a function call: an object, not a namespace.
    from_call: bool,
}

impl Abs {
    fn new(shape: Shape) -> Self {
        Abs { shape, ty: None, type_text: None, type_file: None, from_call: false }
    }

    /// Records the cast or annotation the value is typed by, written in `file`.
    fn set_type_text(&mut self, text: &str, file: FileId) {
        self.type_text = Some(text.to_string());
        self.type_file = Some(file);
    }

    fn table(places: Vec<Place>) -> Self {
        Abs::new(Shape::Table(places))
    }

    fn opaque(what: impl Into<String>) -> Self {
        Abs::new(Shape::Opaque(what.into()))
    }

    fn unknown(problem: Problem) -> Self {
        Abs::new(Shape::Unknown(problem))
    }

    fn rank(&self) -> u8 {
        match &self.shape {
            Shape::Table(_) => 4,
            Shape::Function(_) => 3,
            Shape::Opaque(what) if what != "nil" => 2,
            Shape::Opaque(_) => 1,
            Shape::Unknown(_) => 0,
        }
    }

    fn is_table(&self) -> bool {
        matches!(self.shape, Shape::Table(_))
    }
}

/// Merges two possible values of an expression: tables unite places; else the richer one wins.
fn join(a: Abs, b: Abs) -> Abs {
    let ty = a.ty.clone().or_else(|| b.ty.clone());
    let (type_text, type_file) = match &a.type_text {
        Some(text) => (Some(text.clone()), a.type_file),
        None => (b.type_text.clone(), b.type_file),
    };
    let from_call = a.from_call && b.from_call;
    let shape = match (a.shape, b.shape) {
        (Shape::Table(mut x), Shape::Table(y)) => {
            for place in y {
                if !x.contains(&place) {
                    x.push(place);
                }
            }
            Shape::Table(x)
        }
        (sa, sb) => {
            let ra = Abs::new(sa.clone()).rank();
            let rb = Abs::new(sb.clone()).rank();
            if rb > ra { sb } else { sa }
        }
    };
    Abs { shape, ty, type_text, type_file, from_call }
}

fn join_opt(a: Option<Abs>, b: Abs) -> Abs {
    match a {
        Some(a) => join(a, b),
        None => b,
    }
}

#[derive(Debug, Clone)]
enum DefKind {
    /// `function X.y()` / `function X:y()`.
    Function { decl: DeclId },
    /// `X.y = value` or a constructor field `y = value`.
    Value { value: Value, at: At, result_index: u32 },
}

/// One definition of a member of a place.
#[derive(Debug, Clone)]
struct Def {
    name: String,
    file: FileId,
    owner: Place,
    kind: DefKind,
    decl_ref: DeclRef,
    line: u32,
}

impl Def {
    fn has_doc(&self) -> bool {
        !self.decl_ref.comments.is_empty()
    }

    fn at(&self, files: &[Arc<FileSyntax>]) -> At {
        match &self.kind {
            DefKind::Value { at, .. } => *at,
            DefKind::Function { decl } => match files[self.file].decls.get(*decl) {
                Some(d) => At::decl(self.file, d),
                None => At { file: self.file, scope: 0, byte: 0, line: self.line },
            },
        }
    }

    fn is_method_decl(&self, files: &[Arc<FileSyntax>]) -> bool {
        match &self.kind {
            DefKind::Function { decl } => match files[self.file].decls.get(*decl).map(|d| &d.kind) {
                Some(DeclKind::Function(f)) => f.is_method || f.sig.takes_self(),
                _ => false,
            },
            DefKind::Value { value, .. } => {
                matches!(value.unwrapped(), Value::Function(sig) if sig.takes_self())
            }
        }
    }
}

/// A table constructor that contributes fields to a place.
struct Ctor {
    file: FileId,
    fields: Vec<TableField>,
    at: At,
    /// The statement (or return) holding it, with the field path to it.
    decl_ref: DeclRef,
    field_path: Vec<usize>,
}

#[derive(Default)]
struct FileIndex {
    /// `function R.a.b` and `R.a.b = v`, by the binding of `R`, with the fields after it.
    members: HashMap<RootKey, Vec<(Vec<String>, DeclId)>>,
    /// `x = v` assignments to a local, by the local's declaration.
    local_assigns: HashMap<DeclId, Vec<DeclId>>,
    /// `X = v` and `function X()` for undeclared globals.
    global_assigns: HashMap<String, Vec<DeclId>>,
}

fn index_file(file: &FileSyntax) -> FileIndex {
    let mut index = FileIndex::default();
    for (id, decl) in file.decls.iter().enumerate() {
        let path = match &decl.kind {
            DeclKind::Function(f) if !f.is_local => &f.path,
            DeclKind::Assign(a) => &a.target,
            _ => continue,
        };
        let key = match file.resolve_name(decl.scope, &path.root, decl.span.start_byte) {
            Binding::Local(d) => RootKey::Local(d),
            Binding::Global => RootKey::Global(path.root.clone()),
            Binding::Param(_) => continue,
        };
        if path.fields.is_empty() {
            match key {
                RootKey::Local(d) => index.local_assigns.entry(d).or_default().push(id),
                RootKey::Global(name) => index.global_assigns.entry(name).or_default().push(id),
            }
        } else {
            index.members.entry(key).or_default().push((path.fields.clone(), id));
        }
    }
    index
}

/// A table whose members are listed under `path`.
#[derive(Debug, Clone)]
struct Frame {
    path: String,
    abs: Abs,
    /// How its members are reached (`Member`, or `CallResult` below a `()`).
    via: Via,
    depth: u32,
    /// Calls followed on the way (call results are followed once).
    hops: u32,
}

/// One member of a frame.
struct Child {
    item: PublicItem,
    abs: Abs,
    /// Walk into it: a static table, or an API object in a call-result walk.
    walk: bool,
    /// The API table it returns, for a public function.
    call: Option<Frame>,
}

/// The identity of a table (one of its root places) or a function.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Table(Place),
    Function(FileId, ScopeId),
}

fn identity(abs: &Abs) -> Vec<Key> {
    match &abs.shape {
        Shape::Table(places) => {
            let roots: Vec<&Place> = places.iter().filter(|p| p.path.is_empty()).collect();
            let chosen = if roots.is_empty() { places.iter().collect() } else { roots };
            chosen.into_iter().map(|p| Key::Table(p.clone())).collect()
        }
        Shape::Function(func) => vec![Key::Function(func.file, func.sig.body_scope)],
        _ => Vec::new(),
    }
}

/// A `setmetatable(target, metatable)` seen somewhere.
#[derive(Debug, Clone)]
struct MetaSite {
    metatable: Value,
    at: At,
}

struct Ctx {
    package: Package,
    modules: Modules,
    files: Vec<Arc<FileSyntax>>,
    paths: Vec<PathBuf>,
    ids: HashMap<PathBuf, FileId>,
    index: Vec<FileIndex>,
    /// Locals that stand for another table, and where that table's members are written.
    aliases: HashMap<Root, Vec<MemberRoot>>,
    metatables: HashMap<Place, Vec<MetaSite>>,
    used_as_metatable: HashSet<Place>,
    /// Memos are trusted only once the alias and metatable tables are built.
    ready: bool,
    local_memo: HashMap<(FileId, DeclId), Abs>,
    call_memo: HashMap<(FileId, ScopeId, u32), Abs>,
    module_memo: HashMap<FileId, Abs>,
    member_memo: HashMap<Place, Rc<Vec<Def>>>,
    budget: usize,
    items: Vec<PublicItem>,
    unresolved: Vec<Unresolved>,
    /// The shortest public path of each table and function (see `plan`).
    canonical: HashMap<Key, String>,
    /// Source texts read instead of the disk (see [`surface_with`]).
    overlay: Overlay,
}

impl Ctx {
    fn new(package: Package) -> Self {
        let modules = Modules::new(&package.tree, &package.root);
        Ctx {
            package,
            modules,
            files: Vec::new(),
            paths: Vec::new(),
            ids: HashMap::new(),
            index: Vec::new(),
            aliases: HashMap::new(),
            metatables: HashMap::new(),
            used_as_metatable: HashSet::new(),
            ready: false,
            local_memo: HashMap::new(),
            call_memo: HashMap::new(),
            module_memo: HashMap::new(),
            member_memo: HashMap::new(),
            budget: BUDGET,
            items: Vec::new(),
            unresolved: Vec::new(),
            canonical: HashMap::new(),
            overlay: Overlay::new(),
        }
    }

    fn run(mut self) -> Surface {
        let entry_path = normalize(&self.package.entry);
        let entry = self.load(&entry_path);
        for path in self.package.files() {
            self.load(&path);
        }
        for id in 0..self.files.len() {
            if let Some(error) = self.files[id].errors.first() {
                self.unresolved.push(Unresolved {
                    reason: Reason::ParseError,
                    detail: error.message.clone(),
                    path: None,
                    location: Location { file: self.paths[id].clone(), line: error.line as u32 },
                });
            }
        }

        let root_name = match entry {
            Some(entry) => {
                let root = self.walk_entry(entry);
                self.referenced_types();
                root
            }
            None => {
                self.unresolved.push(Unresolved {
                    reason: Reason::RequireFailed,
                    detail: "the entry module could not be read".to_string(),
                    path: None,
                    location: Location { file: entry_path.clone(), line: 1 },
                });
                self.package.short_name().to_string()
            }
        };

        let requires = self.module_locals();
        let files = std::mem::take(&mut self.files);
        let paths = std::mem::take(&mut self.paths);
        let files = paths
            .into_iter()
            .zip(files)
            .map(|(path, file)| (path, Arc::try_unwrap(file).unwrap_or_else(|arc| (*arc).clone())))
            .collect();
        Surface {
            package: self.package.name.clone(),
            entry: entry_path,
            root: root_name,
            items: self.items,
            unresolved: self.unresolved,
            files,
            requires,
        }
    }

    /// [`Surface::requires`], from each name's last top-level binding. Reads no new files.
    fn module_locals(&mut self) -> BTreeMap<PathBuf, BTreeMap<String, PathBuf>> {
        let mut out = BTreeMap::new();
        for file in 0..self.files.len() {
            let syntax = self.files[file].clone();
            let mut locals = BTreeMap::new();
            for (id, decl) in syntax.decls.iter().enumerate() {
                let DeclKind::Local(local) = &decl.kind else { continue };
                if decl.depth != 0 || syntax.resolve_name(0, &local.name, usize::MAX) != Binding::Local(id) {
                    continue;
                }
                let Some(Value::Require(arg)) = local.value.as_ref().map(Value::uncast) else { continue };
                if let Ok(Target::File(path)) = self.require_target(&At::decl(file, decl), arg, 0)
                    && let Some(&target) = self.ids.get(&normalize(&path))
                {
                    locals.insert(local.name.clone(), self.paths[target].clone());
                }
            }
            if !locals.is_empty() {
                out.insert(self.paths[file].clone(), locals);
            }
        }
        out
    }

    fn load(&mut self, path: &Path) -> Option<FileId> {
        let path = normalize(path);
        if let Some(&id) = self.ids.get(&path) {
            return Some(id);
        }
        let mut source = match self.overlay.get(&path) {
            Some(text) => text.clone()?,
            None => std::fs::read_to_string(&path).ok()?,
        };
        if source.starts_with('\u{feff}') {
            source.remove(0);
        }
        let syntax = gloss_syntax::parse_and_lower(path.clone(), source);
        let id = self.files.len();
        self.index.push(index_file(&syntax));
        self.files.push(Arc::new(syntax));
        self.paths.push(path.clone());
        self.ids.insert(path, id);
        Some(id)
    }

    fn location(&self, file: FileId, line: u32) -> Location {
        Location { file: self.paths[file].clone(), line }
    }

    fn decl_ref(&self, file: FileId, decl: DeclId) -> DeclRef {
        let syntax = &self.files[file];
        let (line, comments) = match syntax.decls.get(decl) {
            Some(d) => (d.span.start_line, CommentRun::of(&d.leading)),
            None => (1, CommentRun::default()),
        };
        DeclRef { file: self.paths[file].clone(), line, decl: Some(decl), field: None, comments }
    }

    fn ready_up(&mut self) {
        self.build_aliases();
        self.build_metatables();
        self.local_memo.clear();
        self.call_memo.clear();
        self.module_memo.clear();
        self.member_memo.clear();
        self.ready = true;
    }

    /// Records locals that alias another table, so members set through them count for it.
    fn build_aliases(&mut self) {
        let mut found: Vec<(Root, MemberRoot)> = Vec::new();
        let mut file_id = 0;
        while file_id < self.files.len() {
            let file = self.files[file_id].clone();
            let mut roots: Vec<DeclId> = self.index[file_id]
                .members
                .keys()
                .filter_map(|key| match key {
                    RootKey::Local(d) => Some(*d),
                    RootKey::Global(_) => None,
                })
                .collect();
            roots.sort_unstable();
            for d in roots {
                let Some(DeclKind::Local(local)) = file.decls.get(d).map(|decl| &decl.kind) else {
                    continue;
                };
                let Some(value) = &local.value else { continue };
                if value.table_fields().is_some() {
                    continue; // its own table
                }
                let own = Root::Local { file: file_id, decl: d };
                let abs = self.eval_local(file_id, d, 0);
                if let Shape::Table(places) = &abs.shape {
                    for place in places {
                        if place.root != own {
                            found.push((place.root.clone(), (file_id, RootKey::Local(d), place.path.clone())));
                        }
                    }
                }
            }
            file_id += 1;
        }
        for (root, alias) in found {
            let list = self.aliases.entry(root).or_default();
            if !list.contains(&alias) {
                list.push(alias);
            }
        }
    }

    /// Records `setmetatable` calls on known tables, and the tables used as metatables.
    fn build_metatables(&mut self) {
        let mut file_id = 0;
        while file_id < self.files.len() {
            let file = self.files[file_id].clone();
            let mut sites: Vec<(Value, Value, At, Option<Place>)> = Vec::new();
            for (d, decl) in file.decls.iter().enumerate() {
                let at = At::decl(file_id, decl);
                match &decl.kind {
                    DeclKind::SetMetatable(s) => {
                        sites.push((s.target.clone(), s.metatable.clone(), at, None));
                    }
                    DeclKind::Local(local) => {
                        if let Some(Value::SetMetatable { target, metatable }) =
                            local.value.as_ref().map(Value::uncast)
                        {
                            let hint = Place::root(Root::Local { file: file_id, decl: d });
                            sites.push(((**target).clone(), (**metatable).clone(), at, Some(hint)));
                        }
                    }
                    DeclKind::Assign(assign) => {
                        if let Some(Value::SetMetatable { target, metatable }) =
                            assign.value.as_ref().map(Value::uncast)
                        {
                            sites.push(((**target).clone(), (**metatable).clone(), at, None));
                        }
                    }
                    _ => {}
                }
            }
            for (scope_id, scope) in file.scopes.iter().enumerate() {
                for (ret_index, ret) in scope.returns.iter().enumerate() {
                    for (value_index, value) in ret.values.iter().enumerate() {
                        if let Value::SetMetatable { target, metatable } = value.uncast() {
                            let at = At { file: file_id, scope: ret.scope, byte: ret.span.start_byte, line: ret.line };
                            let hint = Place::root(Root::Return {
                                file: file_id,
                                scope: scope_id,
                                ret: ret_index,
                                value: value_index,
                            });
                            sites.push(((**target).clone(), (**metatable).clone(), at, Some(hint)));
                        }
                    }
                }
            }
            for (target, metatable, at, hint) in sites {
                let target_abs = match (&hint, target.table_fields()) {
                    (Some(place), Some(_)) => Abs::table(vec![place.clone()]),
                    _ => self.eval(&at, &target, None, 0, 0),
                };
                // The class: the metatable itself, or the `__index` of an inline one.
                let class = match metatable.table_fields() {
                    None => Some(self.eval(&at, &metatable, None, 0, 0)),
                    Some(fields) => fields
                        .iter()
                        .find(|f| f.key == FieldKey::Name("__index".to_string()))
                        .map(|f| f.value.clone())
                        .map(|value| self.eval(&at, &value, None, 0, 0)),
                };
                if let Some(Shape::Table(places)) = class.map(|abs| abs.shape) {
                    self.used_as_metatable.extend(places);
                }
                if let Shape::Table(places) = &target_abs.shape {
                    for place in places {
                        self.metatables
                            .entry(place.clone())
                            .or_default()
                            .push(MetaSite { metatable: metatable.clone(), at });
                    }
                }
            }
            file_id += 1;
        }
    }

    fn root_keys(&self, root: &Root) -> Vec<MemberRoot> {
        let mut out = match root {
            Root::Local { file, decl } => vec![(*file, RootKey::Local(*decl), Vec::new())],
            Root::Global { file, name } => vec![(*file, RootKey::Global(name.clone()), Vec::new())],
            Root::Return { .. } => Vec::new(),
        };
        if let Some(aliases) = self.aliases.get(root) {
            out.extend(aliases.iter().cloned());
        }
        out
    }

    fn constructors(&mut self, place: &Place) -> Vec<Ctor> {
        let mut out = Vec::new();
        if let Some((name, parent_path)) = place.path.split_last() {
            let parent = Place { root: place.root.clone(), path: parent_path.to_vec() };
            let defs = self.members(&parent);
            for def in defs.iter().filter(|d| &d.name == name) {
                let DefKind::Value { value, at, .. } = &def.kind else { continue };
                let Some(fields) = value.table_fields() else { continue };
                let field_path = match &def.decl_ref.field {
                    Some(FieldRef::Table(path)) => path.clone(),
                    _ => Vec::new(),
                };
                out.push(Ctor {
                    file: def.file,
                    fields: fields.to_vec(),
                    at: *at,
                    decl_ref: def.decl_ref.clone(),
                    field_path,
                });
            }
            return out;
        }
        match &place.root {
            Root::Local { file, decl } => {
                let syntax = self.files[*file].clone();
                if let Some(d) = syntax.decls.get(*decl)
                    && let DeclKind::Local(local) = &d.kind
                    && let Some(fields) = local.value.as_ref().and_then(Value::table_fields)
                {
                    out.push(Ctor {
                        file: *file,
                        fields: fields.to_vec(),
                        at: At::decl(*file, d),
                        decl_ref: self.decl_ref(*file, *decl),
                        field_path: Vec::new(),
                    });
                }
                let assigns = self.index[*file].local_assigns.get(decl).cloned().unwrap_or_default();
                for a in assigns {
                    self.assign_ctor(*file, a, &mut out);
                }
            }
            Root::Global { file, name } => {
                let assigns = self.index[*file].global_assigns.get(name).cloned().unwrap_or_default();
                for a in assigns {
                    self.assign_ctor(*file, a, &mut out);
                }
            }
            Root::Return { file, scope, ret, value } => {
                let syntax = self.files[*file].clone();
                let found = syntax.scopes.get(*scope).and_then(|s| s.returns.get(*ret));
                if let Some(ret) = found
                    && let Some(fields) = ret.values.get(*value).and_then(Value::table_fields)
                {
                    out.push(Ctor {
                        file: *file,
                        fields: fields.to_vec(),
                        at: At { file: *file, scope: ret.scope, byte: ret.span.start_byte, line: ret.line },
                        decl_ref: DeclRef {
                            file: self.paths[*file].clone(),
                            line: ret.line,
                            decl: None,
                            field: None,
                            comments: CommentRun::default(),
                        },
                        field_path: Vec::new(),
                    });
                }
            }
        }
        out
    }

    fn assign_ctor(&self, file: FileId, assign: DeclId, out: &mut Vec<Ctor>) {
        let syntax = &self.files[file];
        let Some(decl) = syntax.decls.get(assign) else { return };
        let DeclKind::Assign(a) = &decl.kind else { return };
        if let Some(fields) = a.value.as_ref().and_then(Value::table_fields) {
            out.push(Ctor {
                file,
                fields: fields.to_vec(),
                at: At::decl(file, decl),
                decl_ref: self.decl_ref(file, assign),
                field_path: Vec::new(),
            });
        }
    }

    /// Definitions of `place`'s members: constructor fields, then declarations in source order.
    fn members(&mut self, place: &Place) -> Rc<Vec<Def>> {
        if let Some(memo) = self.member_memo.get(place) {
            return memo.clone();
        }
        if place.path.len() > MAX_WALK_DEPTH as usize + 2 {
            return Rc::new(Vec::new());
        }
        self.member_memo.insert(place.clone(), Rc::new(Vec::new()));
        let mut defs: Vec<Def> = Vec::new();
        for ctor in self.constructors(place) {
            for (i, field) in ctor.fields.iter().enumerate() {
                let FieldKey::Name(name) = &field.key else { continue };
                let mut path = ctor.field_path.clone();
                path.push(i);
                let decl_ref = DeclRef {
                    file: ctor.decl_ref.file.clone(),
                    line: field.line,
                    decl: ctor.decl_ref.decl,
                    field: Some(FieldRef::Table(path)),
                    comments: CommentRun::of(&field.leading),
                };
                defs.push(Def {
                    name: name.clone(),
                    file: ctor.file,
                    owner: place.clone(),
                    kind: DefKind::Value { value: field.value.clone(), at: ctor.at.with_line(field.line), result_index: 0 },
                    decl_ref,
                    line: field.line,
                });
            }
        }
        for (file_id, key, prefix) in self.root_keys(&place.root) {
            if !place.path.starts_with(&prefix) {
                continue;
            }
            let rest = &place.path[prefix.len()..];
            let syntax = self.files[file_id].clone();
            let Some(entries) = self.index[file_id].members.get(&key) else { continue };
            let entries: Vec<(Vec<String>, DeclId)> = entries
                .iter()
                .filter(|(fields, _)| fields.len() == rest.len() + 1 && fields[..rest.len()] == *rest)
                .cloned()
                .collect();
            for (fields, d) in entries {
                let Some(decl) = syntax.decls.get(d) else { continue };
                let name = fields.last().cloned().unwrap_or_default();
                let kind = match &decl.kind {
                    DeclKind::Function(_) => DefKind::Function { decl: d },
                    DeclKind::Assign(assign) => match &assign.value {
                        Some(value) => DefKind::Value {
                            value: value.clone(),
                            at: At::decl(file_id, decl),
                            result_index: assign.result_index,
                        },
                        None => continue,
                    },
                    _ => continue,
                };
                defs.push(Def {
                    name,
                    file: file_id,
                    owner: place.clone(),
                    kind,
                    decl_ref: self.decl_ref(file_id, d),
                    line: decl.span.start_line,
                });
            }
        }
        let mut seen = HashSet::new();
        defs.retain(|def| seen.insert((def.file, def.decl_ref.decl, def.decl_ref.field.clone(), def.name.clone())));
        let defs = Rc::new(defs);
        if self.ready {
            self.member_memo.insert(place.clone(), defs.clone());
        } else {
            self.member_memo.remove(place);
        }
        defs
    }

    /// Member names that only appear deeper, as `Server` in `function Net.Server.Foo()`.
    fn implicit_names(&self, place: &Place) -> Vec<(String, u32)> {
        let mut out = Vec::new();
        for (file_id, key, prefix) in self.root_keys(&place.root) {
            if !place.path.starts_with(&prefix) {
                continue;
            }
            let rest = &place.path[prefix.len()..];
            let Some(entries) = self.index[file_id].members.get(&key) else { continue };
            for (fields, d) in entries {
                if fields.len() > rest.len() + 1 && fields[..rest.len()] == *rest {
                    let line = self.files[file_id].decls.get(*d).map(|d| d.span.start_line).unwrap_or(0);
                    out.push((fields[rest.len()].clone(), line));
                }
            }
        }
        out
    }

    fn eval(&mut self, at: &At, value: &Value, hint: Option<Place>, index: u32, depth: u32) -> Abs {
        if depth > MAX_EVAL_DEPTH || self.budget == 0 {
            return Abs::unknown(Problem::new(Reason::Limit, "evaluation depth or budget exhausted", at));
        }
        self.budget -= 1;
        match value {
            Value::Function(sig) => Abs::new(Shape::Function(FuncRef {
                file: at.file,
                sig: (**sig).clone(),
                is_method: false,
                decl: None,
                name: None,
            })),
            Value::Table(_) => match hint {
                Some(place) => Abs::table(vec![place]),
                None => Abs::opaque("table"),
            },
            Value::Require(arg) => self.require(at, arg, depth + 1),
            Value::SetMetatable { target, .. } => self.eval(at, target, hint, 0, depth + 1),
            Value::Call(call) => self.eval_call(at, call, hint, index, depth + 1),
            Value::Path(path) => self.eval_path(at, path, depth + 1),
            Value::Index { base, field } => {
                let base = self.eval(at, base, None, 0, depth + 1);
                self.access(at, base, field, depth + 1)
            }
            Value::Cast { value: inner, type_text } => {
                let mut abs = self.eval(at, inner, hint, index, depth + 1);
                if !is_top_type(type_text) {
                    abs.ty = self.resolve_type_text(at, type_text);
                    abs.set_type_text(type_text, at.file);
                }
                abs
            }
            Value::String(_) => Abs::opaque("string"),
            Value::Choice(branches) => {
                let mut out: Option<Abs> = None;
                for branch in branches {
                    let abs = self.eval(at, branch, None, index, depth + 1);
                    out = Some(join_opt(out, abs));
                }
                out.unwrap_or_else(|| Abs::opaque("nil"))
            }
            Value::Other(kind) => Abs::opaque(*kind),
        }
    }

    fn eval_call(&mut self, at: &At, call: &CallValue, hint: Option<Place>, index: u32, depth: u32) -> Abs {
        let at = at.with_line(call.line.max(at.line));
        if let Some(callee) = call.callee_path()
            && matches!(callee.as_str(), "table.freeze" | "table.clone")
            && call.args.len() == 1
        {
            return self.eval(&at, &call.args[0], hint, 0, depth + 1);
        }
        if let Some(method) = &call.method {
            return Abs::unknown(Problem::new(
                Reason::CallResult,
                format!("result of a method call :{method}(...)"),
                &at,
            ));
        }
        let callee = self.eval(&at, &call.callee, None, 0, depth + 1);
        let name = call.callee_path().unwrap_or_else(|| call.callee.label().to_string());
        let mut result = match callee.shape {
            Shape::Function(func) => self.call_result(&func, index, depth + 1),
            Shape::Unknown(problem) => Abs::unknown(Problem::new(
                Reason::CallResult,
                format!("result of calling {name}, which is unresolved ({}: {})", problem.reason.label(), problem.detail),
                &at,
            )),
            _ => Abs::unknown(Problem::new(
                Reason::CallResult,
                format!("result of calling {name}, which is not a known function"),
                &at,
            )),
        };
        result.from_call = true;
        result
    }

    /// The `index`th value a function returns, over all its `return`s.
    fn call_result(&mut self, func: &FuncRef, index: u32, depth: u32) -> Abs {
        let key = (func.file, func.sig.body_scope, index);
        if let Some(memo) = self.call_memo.get(&key) {
            return memo.clone();
        }
        let at0 = At { file: func.file, scope: func.sig.body_scope, byte: 0, line: func.sig.line };
        if depth > MAX_EVAL_DEPTH {
            return Abs::unknown(Problem::new(Reason::Limit, "call nesting too deep", &at0));
        }
        self.call_memo.insert(
            key,
            Abs::unknown(Problem::new(Reason::Recursion, "a recursive call's result", &at0)),
        );
        let syntax = self.files[func.file].clone();
        let mut out: Option<Abs> = None;
        if let Some(scope) = syntax.scopes.get(func.sig.body_scope) {
            for (ret_index, ret) in scope.returns.iter().enumerate() {
                let i = index as usize;
                let (value, extra) = match ret.values.get(i) {
                    Some(value) => (value, 0),
                    None => match ret.values.last() {
                        Some(last @ (Value::Call(_) | Value::Other("vararg"))) => {
                            (last, (i + 1 - ret.values.len()) as u32)
                        }
                        _ => continue,
                    },
                };
                let at = At { file: func.file, scope: ret.scope, byte: ret.span.start_byte, line: ret.line };
                let hint = Place::root(Root::Return { file: func.file, scope: func.sig.body_scope, ret: ret_index, value: i });
                let abs = self.eval(&at, value, Some(hint), extra, depth + 1);
                out = Some(join_opt(out, abs));
            }
        }
        let mut result = out.unwrap_or_else(|| {
            Abs::unknown(Problem::new(Reason::NoReturn, "the function returns no value here", &at0))
        });
        if result.type_text.is_none()
            && index == 0
            && let Some(ret) = &func.sig.return_type
            && !is_top_type(ret)
        {
            result.set_type_text(ret, func.file);
            if result.ty.is_none() {
                result.ty = self.resolve_type_text(&at0, ret);
            }
        }
        if self.ready {
            self.call_memo.insert(key, result.clone());
        } else {
            self.call_memo.remove(&key);
        }
        result
    }

    fn eval_path(&mut self, at: &At, path: &NamePath, depth: u32) -> Abs {
        let syntax = self.files[at.file].clone();
        let mut abs = match syntax.resolve_name(at.scope, &path.root, at.byte) {
            Binding::Local(d) => self.eval_local(at.file, d, depth + 1),
            Binding::Param(_) => Abs::unknown(Problem::new(
                Reason::Parameter,
                format!("{} is a function parameter", path.root),
                at,
            )),
            Binding::Global => self.eval_global(at, &path.root, depth + 1),
        };
        for field in &path.fields {
            abs = self.access(at, abs, field, depth + 1);
        }
        abs
    }

    fn eval_local(&mut self, file: FileId, d: DeclId, depth: u32) -> Abs {
        let key = (file, d);
        if let Some(memo) = self.local_memo.get(&key) {
            return memo.clone();
        }
        let syntax = self.files[file].clone();
        let Some(decl) = syntax.decls.get(d) else {
            return Abs::opaque("nil");
        };
        let at = At::decl(file, decl);
        self.local_memo.insert(
            key,
            Abs::unknown(Problem::new(Reason::Recursion, "a value defined in terms of itself", &at)),
        );
        let own = Place::root(Root::Local { file, decl: d });
        let mut result = match &decl.kind {
            DeclKind::Function(f) => Abs::new(Shape::Function(FuncRef {
                file,
                sig: f.sig.clone(),
                is_method: f.is_method,
                decl: Some(d),
                name: Some(f.display_path()),
            })),
            DeclKind::Local(local) => {
                let mut abs = match &local.value {
                    Some(value) if value.table_fields().is_some() => {
                        let mut abs = Abs::table(vec![own.clone()]);
                        if let Some(text) = outer_cast(value) {
                            abs.ty = self.resolve_type_text(&at, text);
                            abs.set_type_text(text, at.file);
                        }
                        abs
                    }
                    Some(value) => self.eval(&at, value, None, local.result_index, depth + 1),
                    None => Abs::opaque("nil"),
                };
                if let Some(text) = &local.type_text
                    && !is_top_type(text)
                    && abs.type_text.is_none()
                {
                    abs.ty = self.resolve_type_text(&at, text);
                    abs.set_type_text(text, at.file);
                }
                abs
            }
            _ => Abs::opaque("declaration"),
        };
        let assigns = self.index[file].local_assigns.get(&d).cloned().unwrap_or_default();
        for a in assigns {
            let Some(assign_decl) = syntax.decls.get(a) else { continue };
            let DeclKind::Assign(assign) = &assign_decl.kind else { continue };
            let Some(value) = &assign.value else { continue };
            let assign_at = At::decl(file, assign_decl);
            let abs = if value.table_fields().is_some() {
                Abs::table(vec![own.clone()])
            } else {
                self.eval(&assign_at, value, None, assign.result_index, depth + 1)
            };
            result = join(result, abs);
        }
        if !matches!(result.shape, Shape::Table(_) | Shape::Function(_))
            && self.index[file].members.contains_key(&RootKey::Local(d))
        {
            // Fields are assigned to it, so it is a table whatever its initial value.
            let mut table = Abs::table(vec![own]);
            table.ty = result.ty.clone();
            table.type_text = result.type_text.clone();
            table.type_file = result.type_file;
            result = table;
        }
        if self.ready {
            self.local_memo.insert(key, result.clone());
        } else {
            self.local_memo.remove(&key);
        }
        result
    }

    fn eval_global(&mut self, at: &At, name: &str, depth: u32) -> Abs {
        let assigns = self.index[at.file].global_assigns.get(name).cloned().unwrap_or_default();
        let has_members = self.index[at.file].members.contains_key(&RootKey::Global(name.to_string()));
        if assigns.is_empty() && !has_members {
            return match name {
                "script" | "game" | "workspace" | "plugin" => Abs::opaque("instance"),
                _ => Abs::unknown(Problem::new(Reason::Global, format!("global {name}"), at)),
            };
        }
        let own = Place::root(Root::Global { file: at.file, name: name.to_string() });
        let syntax = self.files[at.file].clone();
        let mut result: Option<Abs> = None;
        for a in assigns {
            let Some(decl) = syntax.decls.get(a) else { continue };
            let abs = match &decl.kind {
                DeclKind::Function(f) => Abs::new(Shape::Function(FuncRef {
                    file: at.file,
                    sig: f.sig.clone(),
                    is_method: f.is_method,
                    decl: Some(a),
                    name: Some(f.display_path()),
                })),
                DeclKind::Assign(assign) => match &assign.value {
                    Some(value) if value.table_fields().is_some() => Abs::table(vec![own.clone()]),
                    Some(value) => self.eval(&At::decl(at.file, decl), value, None, assign.result_index, depth + 1),
                    None => continue,
                },
                _ => continue,
            };
            result = Some(join_opt(result, abs));
        }
        let mut result = result.unwrap_or_else(|| Abs::table(vec![own.clone()]));
        if has_members && !result.is_table() && !matches!(result.shape, Shape::Function(_)) {
            result = join(Abs::table(vec![own]), result);
        }
        result
    }

    /// `base.name`.
    fn access(&mut self, at: &At, base: Abs, name: &str, depth: u32) -> Abs {
        if depth > MAX_EVAL_DEPTH {
            return Abs::unknown(Problem::new(Reason::Limit, "evaluation depth exhausted", at));
        }
        match &base.shape {
            Shape::Table(places) => {
                let mut out: Option<Abs> = None;
                let mut children = Vec::new();
                for place in places {
                    let defs = self.members(place);
                    for def in defs.iter().filter(|d| d.name == name) {
                        let abs = self.eval_def(def, depth + 1);
                        out = Some(join_opt(out, abs));
                    }
                    let child = place.child(name);
                    if !self.members(&child).is_empty() || !self.implicit_names(&child).is_empty() {
                        children.push(child);
                    }
                }
                if !children.is_empty() {
                    let mut table = Abs::table(children);
                    table.from_call = base.from_call;
                    out = Some(join_opt(out, table));
                }
                if let Some(abs) = &mut out {
                    abs.from_call |= base.from_call;
                    if abs.ty.is_none()
                        && let Some(ty) = &base.ty
                            && let Some((_, field)) = self.type_field(ty, name)
                                && abs.type_text.is_none()
                            {
                                abs.set_type_text(&field.type_text, ty.file);
                            }
                }
                match out {
                    Some(abs) => abs,
                    None => self.typed_field(at, &base, name),
                }
            }
            Shape::Unknown(problem) => Abs::unknown(problem.clone()),
            _ => self.typed_field(at, &base, name),
        }
    }

    /// A field known only from the base's type.
    fn typed_field(&mut self, at: &At, base: &Abs, name: &str) -> Abs {
        if let Some(ty) = &base.ty
            && let Some((_, field)) = self.type_field(ty, name)
        {
            let mut abs = Abs::opaque("typed field");
            abs.set_type_text(&field.type_text, ty.file);
            abs.from_call = base.from_call;
            return abs;
        }
        let what = match &base.shape {
            Shape::Table(_) => "the table".to_string(),
            Shape::Function(_) => "a function".to_string(),
            Shape::Opaque(what) => format!("a {what} value"),
            Shape::Unknown(_) => "an unknown value".to_string(),
        };
        Abs::unknown(Problem::new(Reason::MissingMember, format!("{what} has no static member {name}"), at))
    }

    fn eval_def(&mut self, def: &Def, depth: u32) -> Abs {
        match &def.kind {
            DefKind::Function { decl } => {
                let syntax = self.files[def.file].clone();
                match syntax.decls.get(*decl).map(|d| &d.kind) {
                    Some(DeclKind::Function(f)) => Abs::new(Shape::Function(FuncRef {
                        file: def.file,
                        sig: f.sig.clone(),
                        is_method: f.is_method,
                        decl: Some(*decl),
                        name: Some(f.display_path()),
                    })),
                    _ => Abs::opaque("declaration"),
                }
            }
            DefKind::Value { value, at, result_index } => {
                if value.table_fields().is_some() {
                    let mut abs = Abs::table(vec![def.owner.child(&def.name)]);
                    if let Some(text) = outer_cast(value) {
                        abs.ty = self.resolve_type_text(at, text);
                        abs.set_type_text(text, at.file);
                    }
                    return abs;
                }
                self.eval(at, value, None, *result_index, depth + 1)
            }
        }
    }

    fn require_target(&mut self, at: &At, arg: &Value, depth: u32) -> Result<Target, Problem> {
        match arg.uncast() {
            Value::String(path) => Ok(self.modules.string_require(&self.paths[at.file].clone(), path)),
            other => {
                let inst = self.instance(at, other, depth + 1)?;
                Ok(self.modules.module(inst))
            }
        }
    }

    fn require(&mut self, at: &At, arg: &Value, depth: u32) -> Abs {
        match self.require_target(at, arg, depth) {
            Ok(Target::File(path)) => self.module_value(&path, at, depth + 1),
            Ok(Target::External(text)) => {
                Abs::unknown(Problem::new(Reason::External, format!("require of {text}"), at))
            }
            Ok(Target::Failed(message)) => Abs::unknown(Problem::new(Reason::RequireFailed, message, at)),
            Err(problem) => Abs::unknown(problem),
        }
    }

    fn module_value(&mut self, path: &Path, at: &At, depth: u32) -> Abs {
        let Some(id) = self.load(path) else {
            return Abs::unknown(Problem::new(
                Reason::RequireFailed,
                format!("{} could not be read", path.display()),
                at,
            ));
        };
        if let Some(memo) = self.module_memo.get(&id) {
            return memo.clone();
        }
        self.module_memo.insert(
            id,
            Abs::unknown(Problem::new(Reason::Recursion, "a module that requires itself", at)),
        );
        let syntax = self.files[id].clone();
        let result = match &syntax.module_return {
            Some(ret) => match ret.values.first() {
                Some(value) => {
                    let ret_index = syntax
                        .scopes
                        .first()
                        .and_then(|s| s.returns.iter().position(|r| r.span == ret.span))
                        .unwrap_or(0);
                    let hint = Place::root(Root::Return { file: id, scope: 0, ret: ret_index, value: 0 });
                    let ret_at = At { file: id, scope: ret.scope, byte: ret.span.start_byte, line: ret.line };
                    self.eval(&ret_at, value, Some(hint), 0, depth + 1)
                }
                None => Abs::unknown(Problem::new(Reason::NoReturn, "the module returns nothing", &At {
                    file: id,
                    scope: 0,
                    byte: 0,
                    line: ret.line,
                })),
            },
            None => Abs::unknown(Problem::new(Reason::NoReturn, "the module has no top-level return", &At {
                file: id,
                scope: 0,
                byte: 0,
                line: 1,
            })),
        };
        if self.ready {
            self.module_memo.insert(id, result.clone());
        } else {
            self.module_memo.remove(&id);
        }
        result
    }

    /// Evaluates a require argument as an instance path.
    fn instance(&mut self, at: &At, value: &Value, depth: u32) -> Result<Inst, Problem> {
        if depth > MAX_EVAL_DEPTH {
            return Err(Problem::new(Reason::Limit, "instance path too deep", at));
        }
        match value {
            Value::Cast { value, .. } => self.instance(at, value, depth + 1),
            Value::Path(path) => {
                let mut inst = self.instance_root(at, &path.root, depth + 1)?;
                for field in &path.fields {
                    inst = self.step(at, inst, field)?;
                }
                Ok(inst)
            }
            Value::Index { base, field } => {
                let inst = self.instance(at, base, depth + 1)?;
                self.step(at, inst, field)
            }
            Value::Call(call) => {
                let arg = match call.args.first() {
                    Some(Value::String(name)) => Some(name.clone()),
                    _ => None,
                };
                match (call.method.as_deref(), arg) {
                    (Some("WaitForChild"), Some(name)) => {
                        let inst = self.instance(at, &call.callee, depth + 1)?;
                        self.step(at, inst, &name)
                    }
                    (Some("FindFirstChild"), Some(name)) if call.args.len() == 1 => {
                        let inst = self.instance(at, &call.callee, depth + 1)?;
                        self.step(at, inst, &name)
                    }
                    (Some("GetService"), Some(name)) => Ok(Inst::Outside(format!("game:GetService({name:?})"))),
                    (Some(method), _) => Err(Problem::new(
                        Reason::DynamicRequire,
                        format!("require argument uses :{method}(...)"),
                        at,
                    )),
                    (None, _) => Err(Problem::new(Reason::DynamicRequire, "require argument is a call result", at)),
                }
            }
            other => Err(Problem::new(
                Reason::DynamicRequire,
                format!("require argument is a {}", other.label()),
                at,
            )),
        }
    }

    fn instance_root(&mut self, at: &At, name: &str, depth: u32) -> Result<Inst, Problem> {
        let syntax = self.files[at.file].clone();
        match syntax.resolve_name(at.scope, name, at.byte) {
            Binding::Global => match name {
                "script" => Ok(self.modules.script(&self.paths[at.file])),
                "game" | "workspace" => Ok(Inst::Outside(name.to_string())),
                _ => Err(Problem::new(Reason::Global, format!("require through the global {name}"), at)),
            },
            Binding::Local(d) => {
                let Some(decl) = syntax.decls.get(d) else {
                    return Err(Problem::new(Reason::DynamicRequire, format!("{name} is not declared"), at));
                };
                match &decl.kind {
                    DeclKind::Local(local) => match &local.value {
                        Some(value) => self.instance(&At::decl(at.file, decl), value, depth + 1),
                        None => Err(Problem::new(Reason::DynamicRequire, format!("{name} has no value"), at)),
                    },
                    _ => Err(Problem::new(Reason::DynamicRequire, format!("{name} is not an instance"), at)),
                }
            }
            Binding::Param(_) => Err(Problem::new(
                Reason::Parameter,
                format!("require through the parameter {name}"),
                at,
            )),
        }
    }

    fn step(&self, at: &At, inst: Inst, field: &str) -> Result<Inst, Problem> {
        if field == "Parent" {
            Ok(self.modules.parent(inst))
        } else {
            self.modules.child(inst, field).map_err(|message| Problem::new(Reason::RequireFailed, message, at))
        }
    }

    /// Resolves `Name` or `Module.Name`, with or without generics, through re-exports.
    fn resolve_type_text(&mut self, at: &At, text: &str) -> Option<TypeRef> {
        let (module, name) = parse_type_name(text)?;
        let found = self.find_type(at.file, module.as_deref(), &name)?;
        Some(self.follow_type(found).0)
    }

    fn find_type(&mut self, file: FileId, module: Option<&str>, name: &str) -> Option<TypeRef> {
        let syntax = self.files[file].clone();
        let target_file = match module {
            None => file,
            Some(module) => {
                let Binding::Local(d) = syntax.resolve_name(0, module, usize::MAX) else { return None };
                let decl = syntax.decls.get(d)?;
                let DeclKind::Local(local) = &decl.kind else { return None };
                let Value::Require(arg) = local.value.as_ref()?.uncast() else { return None };
                let at = At::decl(file, decl);
                match self.require_target(&at, arg, 0) {
                    Ok(Target::File(path)) => self.load(&path)?,
                    _ => return None,
                }
            }
        };
        let target = self.files[target_file].clone();
        if let Some((decl, _)) = target.type_alias(name) {
            return Some(TypeRef { file: target_file, decl });
        }
        if let Some((decl, _)) = target.type_function(name) {
            return Some(TypeRef { file: target_file, decl });
        }
        None
    }

    /// Follows `type X = M.X` re-exports to the defining declaration. Returns the last one
    /// reached and, when a hop could not be followed, the name it gave.
    fn follow_type(&mut self, start: TypeRef) -> (TypeRef, Option<String>) {
        let mut current = start;
        for _ in 0..MAX_TYPE_HOPS {
            let syntax = self.files[current.file].clone();
            let Some(DeclKind::TypeAlias(alias)) = syntax.decls.get(current.decl).map(|d| &d.kind) else {
                break;
            };
            if !alias.is_forwarding() {
                break;
            }
            let Some(reference) = &alias.reference else { break };
            if reference.module.is_none() && reference.name == alias.name {
                break;
            }
            match self.find_type(current.file, reference.module.as_deref(), &reference.name) {
                // An alias that applies a type function is a type of its own.
                Some(next) if self.is_type_function(&next) => break,
                Some(next) if next != current => current = next,
                Some(_) => break,
                // An undeclared bare name is a builtin or engine type, such as `Instance`.
                None if reference.module.is_none() => break,
                None => {
                    let named = format!("{}.{}", reference.module.as_deref().unwrap_or(""), reference.name);
                    return (current, Some(named));
                }
            }
        }
        (current, None)
    }

    fn is_type_function(&self, ty: &TypeRef) -> bool {
        matches!(self.files[ty.file].decls.get(ty.decl).map(|d| &d.kind), Some(DeclKind::TypeFunction(_)))
    }

    fn type_field(&self, ty: &TypeRef, name: &str) -> Option<(usize, gloss_syntax::TypeField)> {
        let syntax = &self.files[ty.file];
        let DeclKind::TypeAlias(alias) = &syntax.decls.get(ty.decl)?.kind else { return None };
        let fields = alias.fields.as_ref()?;
        fields
            .iter()
            .enumerate()
            .find(|(_, field)| matches!(&field.key, TypeFieldKey::Name(n) if n == name))
            .map(|(i, field)| (i, field.clone()))
    }

    fn type_field_ref(&self, ty: &TypeRef, index: usize, field: &gloss_syntax::TypeField) -> DeclRef {
        DeclRef {
            file: self.paths[ty.file].clone(),
            line: field.line,
            decl: Some(ty.decl),
            field: Some(FieldRef::Type(index)),
            comments: CommentRun::of(&field.leading),
        }
    }

    fn walk_entry(&mut self, entry: FileId) -> String {
        self.ready_up();
        let syntax = self.files[entry].clone();
        let root_name = syntax
            .module_return
            .as_ref()
            .and_then(|ret| ret.values.first())
            .and_then(|value| value.unwrapped().as_path())
            .filter(|path| path.fields.is_empty())
            .map(|path| path.root.clone())
            .unwrap_or_else(|| self.package.short_name().to_string());

        let Some(ret) = syntax.module_return.clone() else {
            self.unresolved.push(Unresolved {
                reason: Reason::NoReturn,
                detail: "the entry module has no top-level return".to_string(),
                path: Some(root_name.clone()),
                location: self.location(entry, 1),
            });
            self.exported_types(entry, &root_name);
            return root_name;
        };
        let Some(value) = ret.values.first().cloned() else {
            self.unresolved.push(Unresolved {
                reason: Reason::NoReturn,
                detail: "the entry module returns nothing".to_string(),
                path: Some(root_name.clone()),
                location: self.location(entry, ret.line),
            });
            self.exported_types(entry, &root_name);
            return root_name;
        };
        let at = At { file: entry, scope: ret.scope, byte: ret.span.start_byte, line: ret.line };
        let ret_index = syntax
            .scopes
            .first()
            .and_then(|s| s.returns.iter().position(|r| r.span == ret.span))
            .unwrap_or(0);
        let hint = Place::root(Root::Return { file: entry, scope: 0, ret: ret_index, value: 0 });
        let abs = self.eval(&at, &value, Some(hint), 0, 0);

        let decl = match syntax.resolve_name(ret.scope, &root_name, ret.span.start_byte) {
            Binding::Local(d) if value.unwrapped().as_path().is_some() => Some(self.decl_ref(entry, d)),
            // `return function(...)` or `return { ... }`: the comments above it document the package.
            _ => Some(DeclRef {
                file: self.paths[entry].clone(),
                line: ret.line,
                decl: None,
                field: None,
                comments: CommentRun::of(&ret.leading),
            }),
        };
        let mut item = self.make_item(root_name.clone(), &abs, decl, Via::Root);
        if item.definition == item.decl {
            item.definition = None;
        }
        self.report_unknown(&item.path, &abs);
        self.items.push(item);
        if abs.is_table() {
            let frame = Frame { path: root_name.clone(), abs, via: Via::Member, depth: 0, hops: 0 };
            self.plan(&frame);
            self.emit(&frame);
        } else if let Shape::Function(func) = &abs.shape {
            // A module that returns a function: its result may be the API.
            let func = func.clone();
            self.claim(&abs, &root_name);
            if let Some(call) = self.call_frame(&root_name, &func, 0) {
                self.plan(&call);
                self.emit_call(call);
            }
        }
        self.exported_types(entry, &root_name);
        root_name
    }

    /// Makes `path` the canonical path of the table or function `abs` unless it has one.
    /// True when `path` is its canonical path.
    fn claim(&mut self, abs: &Abs, path: &str) -> bool {
        let keys = identity(abs);
        if let Some(existing) = keys.iter().find_map(|key| self.canonical.get(key)) {
            return existing == path;
        }
        for key in keys {
            self.canonical.insert(key, path.to_string());
        }
        true
    }

    fn canonical_of(&self, abs: &Abs) -> Option<String> {
        identity(abs).iter().find_map(|key| self.canonical.get(key).cloned())
    }

    /// Gives each table and function its shortest public path, for `emit` to list it under.
    fn plan(&mut self, root: &Frame) {
        self.claim(&root.abs, &root.path);
        let mut queue = std::collections::VecDeque::from([root.clone()]);
        let mut visited = 0usize;
        while let Some(frame) = queue.pop_front() {
            visited += 1;
            if visited > MAX_FRAMES || frame.depth > MAX_WALK_DEPTH {
                continue;
            }
            let (children, _) = self.children(&frame);
            for child in children {
                if child.item.private {
                    continue;
                }
                if (child.walk || matches!(child.abs.shape, Shape::Function(_)))
                    && self.claim(&child.abs, &child.item.path)
                    && child.walk
                {
                    queue.push_back(Frame {
                        path: child.item.path.clone(),
                        abs: child.abs.clone(),
                        via: frame.via,
                        depth: frame.depth + 1,
                        hops: frame.hops,
                    });
                }
                if let Some(call) = child.call
                    && self.claim(&call.abs, &call.path)
                {
                    queue.push_back(call);
                }
            }
        }
    }

    /// Depth-first pass that lists the members of `frame` in source order.
    fn emit(&mut self, frame: &Frame) {
        if frame.depth > MAX_WALK_DEPTH {
            self.unresolved.push(Unresolved {
                reason: Reason::Limit,
                detail: "tables nest too deeply; members not listed".to_string(),
                path: Some(frame.path.clone()),
                location: self.frame_location(frame),
            });
            return;
        }
        let (children, extras) = self.children(frame);
        for child in children {
            let Child { mut item, abs, walk, call } = child;
            self.report_unknown(&item.path, &abs);
            if item.private {
                self.items.push(item);
                continue;
            }
            if (walk || matches!(abs.shape, Shape::Function(_)))
                && let Some(canonical) = self.canonical_of(&abs).filter(|c| *c != item.path)
            {
                item.alias_of = Some(canonical);
                self.items.push(item);
                continue;
            }
            let path = item.path.clone();
            self.items.push(item);
            if walk {
                self.emit(&Frame { path, abs, via: frame.via, depth: frame.depth + 1, hops: frame.hops });
            }
            if let Some(call) = call {
                self.emit_call(call);
            }
        }
        self.items.extend(extras);
    }

    fn emit_call(&mut self, call: Frame) {
        let mut item = self.make_item(call.path.clone(), &call.abs, None, Via::CallResult);
        if let Some(canonical) = self.canonical_of(&call.abs).filter(|c| *c != call.path) {
            item.alias_of = Some(canonical);
            self.items.push(item);
            return;
        }
        self.items.push(item);
        self.emit(&call);
    }

    fn frame_location(&self, frame: &Frame) -> Location {
        match &frame.abs.shape {
            Shape::Table(places) => match places.first().map(|p| &p.root) {
                Some(Root::Local { file, decl }) => {
                    let line = self.files[*file].decls.get(*decl).map(|d| d.span.start_line).unwrap_or(1);
                    self.location(*file, line)
                }
                Some(Root::Global { file, .. }) | Some(Root::Return { file, .. }) => self.location(*file, 1),
                None => self.location(0, 1),
            },
            _ => self.location(0, 1),
        }
    }

    fn report_unknown(&mut self, path: &str, abs: &Abs) {
        if let Shape::Unknown(problem) = &abs.shape {
            let location = self.location(problem.file, problem.line);
            self.unresolved.push(Unresolved {
                reason: problem.reason,
                detail: problem.detail.clone(),
                path: Some(path.to_string()),
                location,
            });
        }
    }

    /// The members of a table frame in order of first definition, plus the items listed after
    /// them: the metatable's `__call` and fields only the table's type declares.
    fn children(&mut self, frame: &Frame) -> (Vec<Child>, Vec<PublicItem>) {
        let Shape::Table(places) = &frame.abs.shape else { return (Vec::new(), Vec::new()) };
        let places = places.clone();
        let path = frame.path.as_str();
        let via = frame.via;

        let mut order: Vec<(String, Vec<Def>)> = Vec::new();
        for place in &places {
            for def in self.members(place).iter() {
                match order.iter_mut().find(|(name, _)| *name == def.name) {
                    Some((_, defs)) => defs.push(def.clone()),
                    None => order.push((def.name.clone(), vec![def.clone()])),
                }
            }
        }
        for place in &places {
            for (name, _) in self.implicit_names(place) {
                if !order.iter().any(|(n, _)| *n == name) {
                    order.push((name, Vec::new()));
                }
            }
        }

        let mut out = Vec::new();
        let mut listed: HashSet<String> = HashSet::new();
        for (name, defs) in order {
            if name.starts_with("__") {
                continue; // metamethods and the `__index` of a class
            }
            listed.insert(name.clone());
            let at = match defs.first() {
                Some(def) => def.at(&self.files),
                None => At { file: 0, scope: 0, byte: 0, line: 1 },
            };
            let child = self.access(&at, frame.abs.clone(), &name, 0);
            let def = defs.iter().find(|d| d.has_doc()).or(defs.first()).cloned();
            let is_method = match &child.shape {
                Shape::Function(func) => func.takes_self(),
                _ => def.as_ref().is_some_and(|d| d.is_method_decl(&self.files)),
            };
            let sep = if is_method { ':' } else { '.' };
            let child_path = format!("{path}{sep}{name}");
            let decl = def.as_ref().map(|d| d.decl_ref.clone());
            let mut item = self.make_item(child_path.clone(), &child, decl, via);
            if is_method && item.kind == ItemKind::Function {
                item.kind = ItemKind::Method;
            }
            if let Some(ty) = &frame.abs.ty
                && let Some((index, field)) = self.type_field(ty, &name)
            {
                if item.type_origin.is_none() {
                    item.type_origin = Some(self.type_field_ref(ty, index, &field));
                }
                if item.type_text.is_none() {
                    item.type_text = Some(field.type_text.clone());
                    item.type_file = Some(self.paths[ty.file].clone());
                }
            }
            if item.definition == item.decl {
                item.definition = None;
            }
            item.private = is_private(&child_path);
            // Objects built by calls are walked only as API tables inside a call-result walk.
            let walk = !item.private
                && match &child.shape {
                    Shape::Table(places) if child.from_call => {
                        via == Via::CallResult && self.is_api_table(&places.clone(), 2)
                    }
                    Shape::Table(_) => true,
                    _ => false,
                };
            if child.is_table() && !walk && !item.private {
                item.kind = ItemKind::Property;
                item.definition = None;
                item.binding = None;
            }
            let call = match &child.shape {
                Shape::Function(func) if frame.hops == 0 && !is_method && !item.private => {
                    let func = func.clone();
                    self.call_frame(&child_path, &func, frame.depth)
                }
                _ => None,
            };
            out.push(Child { item, abs: child, walk, call });
        }

        // `setmetatable(T, { __call = f })`: T is callable.
        let mut extras = self.callable(path, &places, via);

        // Fields only the table's type declares. A table with no static members (filled at
        // run time) is described by its type alone.
        if let Some(ty) = frame.abs.ty.clone().filter(|_| !listed.is_empty()) {
            let syntax = self.files[ty.file].clone();
            if let Some(DeclKind::TypeAlias(alias)) = syntax.decls.get(ty.decl).map(|d| &d.kind) {
                for (index, field) in alias.fields.iter().flatten().enumerate() {
                    let TypeFieldKey::Name(name) = &field.key else { continue };
                    if listed.contains(name) || name.starts_with("__") {
                        continue;
                    }
                    extras.push(self.type_field_item(path, name, &ty, index, field, Via::TypeField));
                }
            }
        }
        (out, extras)
    }

    /// The table a public function returns, when it is an API table (one holding functions).
    fn call_frame(&mut self, path: &str, func: &FuncRef, depth: u32) -> Option<Frame> {
        let result = self.call_result(func, 0, 0);
        let Shape::Table(places) = &result.shape else { return None };
        if !self.is_api_table(&places.clone(), 2) {
            return None;
        }
        let mut abs = result.clone();
        abs.from_call = false;
        Some(Frame { path: format!("{path}()"), abs, via: Via::CallResult, depth: depth + 1, hops: 1 })
    }

    /// True when the table, or one nested up to `depth` levels in it, has a function.
    fn is_api_table(&mut self, places: &[Place], depth: u32) -> bool {
        let abs = Abs::table(places.to_vec());
        let mut names: Vec<String> = Vec::new();
        for place in places {
            for def in self.members(place).iter() {
                if !names.contains(&def.name) {
                    names.push(def.name.clone());
                }
            }
            for (name, _) in self.implicit_names(place) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        for name in names {
            if name.starts_with("__") {
                continue;
            }
            let at = At { file: 0, scope: 0, byte: 0, line: 1 };
            let child = self.access(&at, abs.clone(), &name, 0);
            match &child.shape {
                Shape::Function(_) => return true,
                Shape::Table(inner) if depth > 0 => {
                    let inner = inner.clone();
                    if self.is_api_table(&inner, depth - 1) {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// The `__call` of the metatables set on `places`.
    fn callable(&mut self, path: &str, places: &[Place], via: Via) -> Vec<PublicItem> {
        let mut out: Vec<PublicItem> = Vec::new();
        let mut sites: Vec<MetaSite> = Vec::new();
        for place in places {
            if let Some(list) = self.metatables.get(place) {
                sites.extend(list.iter().cloned());
            }
        }
        for site in sites {
            let call = match site.metatable.table_fields() {
                Some(fields) => fields
                    .iter()
                    .find(|f| f.key == FieldKey::Name("__call".to_string()))
                    .map(|f| (f.value.clone(), site.at.with_line(f.line), CommentRun::of(&f.leading), f.line)),
                None => None,
            };
            let (abs, decl) = match call {
                Some((value, at, comments, line)) => {
                    let abs = self.eval(&at, &value, None, 0, 0);
                    let decl = DeclRef {
                        file: self.paths[site.at.file].clone(),
                        line,
                        decl: None,
                        field: None,
                        comments,
                    };
                    (abs, Some(decl))
                }
                None => {
                    let meta = self.eval(&site.at, &site.metatable, None, 0, 0);
                    if !meta.is_table() {
                        continue;
                    }
                    let abs = self.access(&site.at, meta, "__call", 0);
                    if !matches!(abs.shape, Shape::Function(_)) {
                        continue;
                    }
                    (abs, None)
                }
            };
            let Shape::Function(func) = &abs.shape else { continue };
            let item_path = format!("{path}.__call");
            if out.iter().any(|i| i.path == item_path) {
                continue;
            }
            let mut sig = func.sig.clone();
            if !sig.params.is_empty() {
                sig.params.remove(0); // the table itself
            }
            let definition = func.decl.map(|d| self.decl_ref(func.file, d));
            out.push(PublicItem {
                path: item_path,
                kind: ItemKind::Callable,
                via: if via == Via::CallResult { Via::CallResult } else { Via::Metatable },
                decl,
                definition,
                type_origin: None,
                signature: Some(sig.render(path)),
                type_text: None,
                type_file: None,
                binding: func.name.clone(),
                alias_of: None,
                private: false,
            });
        }
        out
    }

    fn type_field_item(
        &self,
        container: &str,
        name: &str,
        ty: &TypeRef,
        index: usize,
        field: &gloss_syntax::TypeField,
        via: Via,
    ) -> PublicItem {
        let (kind, signature) = match &field.callback {
            Some(callback) if callback.takes_self() => {
                let head = format!("{container}:{name}");
                (ItemKind::Method, Some(render_callback(&head, callback, true)))
            }
            Some(callback) => {
                let head = format!("{container}.{name}");
                (ItemKind::Function, Some(render_callback(&head, callback, false)))
            }
            None => (ItemKind::Property, None),
        };
        let sep = if kind == ItemKind::Method { ':' } else { '.' };
        PublicItem {
            path: format!("{container}{sep}{name}"),
            kind,
            via,
            decl: Some(self.type_field_ref(ty, index, field)),
            definition: None,
            type_origin: None,
            signature,
            type_text: Some(field.type_text.clone()),
            type_file: Some(self.paths[ty.file].clone()),
            binding: None,
            alias_of: None,
            private: is_private(container) || name.starts_with('_'),
        }
    }

    fn make_item(&mut self, path: String, abs: &Abs, decl: Option<DeclRef>, via: Via) -> PublicItem {
        let kind = self.kind_of(abs);
        let (signature, definition, binding) = match &abs.shape {
            Shape::Function(func) => {
                let mut sig = func.sig.clone();
                if !func.is_method && kind_is_method(func) && !sig.params.is_empty() {
                    sig.params.remove(0); // explicit `self`
                }
                let definition = func.decl.map(|d| self.decl_ref(func.file, d));
                (Some(sig.render(&path)), definition, func.name.clone())
            }
            Shape::Table(places) => {
                let mut definition = None;
                let mut binding = None;
                // Of several places, prefer a local with a comment run above it.
                let mut roots: Vec<&Place> = places.iter().filter(|p| p.path.is_empty()).collect();
                roots.sort_by_key(|place| match &place.root {
                    Root::Local { file, decl } => {
                        let documented = self.files[*file].decls.get(*decl).is_some_and(|d| !d.leading.is_empty());
                        if documented { 0 } else { 1 }
                    }
                    _ => 2,
                });
                for place in roots {
                    match &place.root {
                        Root::Local { file, decl } => {
                            definition = Some(self.decl_ref(*file, *decl));
                            if let Some(DeclKind::Local(local)) = self.files[*file].decls.get(*decl).map(|d| &d.kind) {
                                binding = Some(local.name.clone());
                            }
                            break;
                        }
                        Root::Global { name, .. } => {
                            binding = Some(name.clone());
                        }
                        Root::Return { file, scope, ret, .. } => {
                            if definition.is_none() {
                                let line = self.files[*file]
                                    .scopes
                                    .get(*scope)
                                    .and_then(|s| s.returns.get(*ret))
                                    .map(|r| r.line)
                                    .unwrap_or(1);
                                definition = Some(DeclRef {
                                    file: self.paths[*file].clone(),
                                    line,
                                    decl: None,
                                    field: None,
                                    comments: CommentRun::default(),
                                });
                            }
                        }
                    }
                }
                (None, definition, binding)
            }
            _ => (None, None, None),
        };
        let type_origin = abs.ty.as_ref().map(|ty| self.decl_ref(ty.file, ty.decl));
        PublicItem {
            path,
            kind,
            via,
            decl,
            definition,
            type_origin,
            signature,
            type_text: abs.type_text.clone(),
            type_file: abs.type_file.map(|file| self.paths[file].clone()),
            binding,
            alias_of: None,
            private: false,
        }
    }

    fn kind_of(&mut self, abs: &Abs) -> ItemKind {
        match &abs.shape {
            Shape::Table(places) => {
                let places = places.clone();
                if self.is_class(&places) {
                    ItemKind::Class
                } else if self.is_api_table(&places, 1) {
                    ItemKind::Namespace
                } else {
                    ItemKind::Table
                }
            }
            Shape::Function(func) => {
                if kind_is_method(func) {
                    ItemKind::Method
                } else {
                    ItemKind::Function
                }
            }
            Shape::Opaque(_) => ItemKind::Property,
            // The value could not be followed, but its declared type is known.
            Shape::Unknown(_) if abs.type_text.is_some() => ItemKind::Property,
            Shape::Unknown(_) => ItemKind::Value,
        }
    }

    fn is_class(&mut self, places: &[Place]) -> bool {
        if places.iter().any(|p| self.used_as_metatable.contains(p)) {
            return true;
        }
        let mut has_index = false;
        for place in places {
            let defs = self.members(place);
            if defs.iter().any(|d| d.is_method_decl(&self.files)) {
                return true;
            }
            has_index |= defs.iter().any(|d| d.name == "__index");
        }
        if has_index {
            let at = At { file: 0, scope: 0, byte: 0, line: 1 };
            let index = self.access(&at, Abs::table(places.to_vec()), "__index", 0);
            if let Shape::Table(targets) = &index.shape {
                return targets.iter().any(|t| places.contains(t));
            }
        }
        false
    }

    /// Lists the entry's exported types and type functions, with origins and table fields.
    fn exported_types(&mut self, entry: FileId, root: &str) {
        let syntax = self.files[entry].clone();
        for (d, decl) in syntax.decls.iter().enumerate() {
            if decl.depth != 0 {
                continue;
            }
            match &decl.kind {
                DeclKind::TypeAlias(alias) if alias.exported => {
                    let path = format!("{root}.{}", alias.name);
                    let (origin, missing) = self.follow_type(TypeRef { file: entry, decl: d });
                    if let Some(named) = missing {
                        self.unresolved.push(Unresolved {
                            reason: Reason::TypeNotFound,
                            detail: format!("re-exported type {named} not found"),
                            path: Some(path.clone()),
                            location: self.location(entry, decl.span.start_line),
                        });
                    }
                    let origin_syntax = self.files[origin.file].clone();
                    let origin_decl = origin_syntax.decls.get(origin.decl);
                    // The original's body, unless the alias applies a type function.
                    let (type_text, type_file) = match origin_decl.map(|d| &d.kind) {
                        Some(DeclKind::TypeAlias(found)) => (found.type_text.clone(), origin.file),
                        _ => (alias.type_text.clone(), entry),
                    };
                    let is_origin = origin == TypeRef { file: entry, decl: d };
                    let item = PublicItem {
                        path,
                        kind: ItemKind::Type,
                        via: Via::ExportedType,
                        decl: Some(self.decl_ref(entry, d)),
                        definition: None,
                        type_origin: if is_origin { None } else { Some(self.decl_ref(origin.file, origin.decl)) },
                        signature: None,
                        type_text: Some(type_text),
                        type_file: Some(self.paths[type_file].clone()),
                        binding: None,
                        alias_of: None,
                        private: false,
                    };
                    self.items.push(item);
                    if let Some((holder, fields)) = self.table_type_fields(&origin) {
                        for (index, field) in fields.iter().enumerate() {
                            let TypeFieldKey::Name(name) = &field.key else { continue };
                            let item = self.type_field_item(&alias.name, name, &holder, index, field, Via::ExportedTypeField);
                            self.items.push(item);
                        }
                    }
                }
                DeclKind::TypeFunction(function) if function.exported => {
                    let item = PublicItem {
                        path: format!("{root}.{}", function.name),
                        kind: ItemKind::TypeFunction,
                        via: Via::ExportedType,
                        decl: Some(self.decl_ref(entry, d)),
                        definition: None,
                        type_origin: None,
                        signature: Some(function.signature_text.clone()),
                        type_text: None,
                        type_file: None,
                        binding: None,
                        alias_of: None,
                        private: false,
                    };
                    self.items.push(item);
                }
                _ => {}
            }
        }
    }

    /// Adds the types public items name but the entry does not export, and the types those
    /// name in turn. Names resolve in the files that declare each item.
    fn referenced_types(&mut self) {
        let mut known: HashSet<TypeRef> = HashSet::new();
        let mut taken: HashSet<String> = HashSet::new();
        let mut seeds: Vec<TypeRef> = Vec::new();
        let mut queue: VecDeque<(Vec<FileId>, String, HashSet<String>)> = VecDeque::new();
        for item in &self.items {
            let type_ref = |r: &DeclRef| match (self.ids.get(&r.file), r.decl, &r.field) {
                (Some(&file), Some(decl), None) => Some(TypeRef { file, decl }),
                _ => None,
            };
            if item.via == Via::ExportedType {
                known.extend([&item.decl, &item.type_origin].into_iter().flatten().filter_map(type_ref));
                if let Some((_, name)) = item.path.rsplit_once('.') {
                    taken.insert(name.to_string());
                }
            } else if let Some(origin) = item.type_origin.as_ref().and_then(type_ref) {
                seeds.push(origin);
            }
            let files: Vec<FileId> = [&item.type_origin, &item.definition, &item.decl]
                .into_iter()
                .flatten()
                .filter_map(|r| self.ids.get(&r.file).copied())
                .collect();
            if files.is_empty() {
                continue;
            }
            let mut skip = HashSet::new();
            let mut text = String::new();
            if let Some(sig) = &item.signature {
                let rest = match sig.strip_prefix(item.path.as_str()) {
                    Some(rest) => rest,
                    None => sig.find(['(', '<']).map_or("", |i| &sig[i..]),
                };
                skip.extend(leading_generics(rest));
                text.push_str(rest);
                text.push(' ');
            }
            if let Some(type_text) = &item.type_text {
                text.push_str(type_text);
            }
            for r in [&item.decl, &item.type_origin].into_iter().flatten() {
                if let (Some(&file), Some(decl)) = (self.ids.get(&r.file), r.decl)
                    && let Some(DeclKind::TypeAlias(alias)) = self.files[file].decls.get(decl).map(|d| &d.kind)
                {
                    skip.extend(alias.generics.iter().map(|g| g.name.clone()));
                }
            }
            queue.push_back((files, text, skip));
        }

        let mut found = Vec::new();
        for origin in seeds {
            self.add_referenced(origin, &mut known, &mut taken, &mut found, &mut queue);
        }
        let mut lookups = 0usize;
        let mut cache: HashMap<(FileId, Option<String>, String), Option<TypeRef>> = HashMap::new();
        'queue: while let Some((files, text, skip)) = queue.pop_front() {
            for (module, name) in type_names_in(&text) {
                if module.is_none() && skip.contains(&name) {
                    continue;
                }
                let mut target = None;
                for &file in &files {
                    lookups += 1;
                    if lookups > MAX_TYPE_LOOKUPS {
                        self.unresolved.push(Unresolved {
                            reason: Reason::Limit,
                            detail: format!("stopped listing referenced types after {MAX_TYPE_LOOKUPS} lookups"),
                            path: None,
                            location: self.location(file, 1),
                        });
                        break 'queue;
                    }
                    let key = (file, module.clone(), name.clone());
                    let hit = match cache.get(&key) {
                        Some(hit) => hit.clone(),
                        None => {
                            let hit = self.find_type(file, module.as_deref(), &name).map(|t| self.follow_type(t).0);
                            cache.insert(key, hit.clone());
                            hit
                        }
                    };
                    if hit.is_some() {
                        target = hit;
                        break;
                    }
                }
                if let Some(origin) = target {
                    self.add_referenced(origin, &mut known, &mut taken, &mut found, &mut queue);
                }
            }
        }
        self.items.extend(found);
    }

    /// Lists a referenced type, unless already listed, with its fields, and queues its body.
    fn add_referenced(
        &mut self,
        origin: TypeRef,
        known: &mut HashSet<TypeRef>,
        taken: &mut HashSet<String>,
        found: &mut Vec<PublicItem>,
        queue: &mut VecDeque<(Vec<FileId>, String, HashSet<String>)>,
    ) {
        if !known.insert(origin.clone()) {
            return;
        }
        let syntax = self.files[origin.file].clone();
        let Some(decl) = syntax.decls.get(origin.decl) else { return };
        let (type_name, kind, type_text, signature) = match &decl.kind {
            DeclKind::TypeAlias(alias) => (alias.name.clone(), ItemKind::Type, Some(alias.type_text.clone()), None),
            DeclKind::TypeFunction(function) => {
                (function.name.clone(), ItemKind::TypeFunction, None, Some(function.signature_text.clone()))
            }
            _ => return,
        };
        let path = if taken.insert(type_name.clone()) {
            type_name.clone()
        } else {
            let qualified = format!("{}.{type_name}", module_stem(&self.paths[origin.file]));
            taken.insert(qualified.clone());
            qualified
        };
        found.push(PublicItem {
            path: path.clone(),
            kind,
            via: Via::ReferencedType,
            decl: Some(self.decl_ref(origin.file, origin.decl)),
            definition: None,
            type_origin: None,
            signature,
            type_file: type_text.as_ref().map(|_| self.paths[origin.file].clone()),
            type_text,
            binding: None,
            alias_of: None,
            private: false,
        });
        if let DeclKind::TypeAlias(alias) = &decl.kind {
            if let Some((holder, fields)) = self.table_type_fields(&origin)
                && fields.len() <= MAX_REFERENCED_FIELDS
            {
                for (index, field) in fields.iter().enumerate() {
                    let TypeFieldKey::Name(field_name) = &field.key else { continue };
                    found.push(self.type_field_item(&path, field_name, &holder, index, field, Via::ReferencedTypeField));
                }
            }
            let generics = alias.generics.iter().map(|g| g.name.clone()).collect();
            queue.push_back((vec![origin.file], alias.type_text.clone(), generics));
        }
    }

    /// The fields of a table type alias, and the alias that holds them: `Fields` for the class
    /// idiom `typeof(setmetatable({} :: Fields, Meta))`.
    fn table_type_fields(&mut self, ty: &TypeRef) -> Option<(TypeRef, Vec<gloss_syntax::TypeField>)> {
        let syntax = self.files[ty.file].clone();
        let DeclKind::TypeAlias(alias) = &syntax.decls.get(ty.decl)?.kind else { return None };
        if let Some(fields) = &alias.fields {
            return Some((ty.clone(), fields.clone()));
        }
        let inner = alias.type_text.strip_prefix("typeof(setmetatable(")?;
        let inner = inner.trim_start().strip_prefix("{}")?.trim_start().strip_prefix("::")?;
        let end = inner.find([',', ')'])?;
        let (module, name) = parse_type_name(&inner[..end])?;
        let holder = self.find_type(ty.file, module.as_deref(), &name)?;
        let holder = self.follow_type(holder).0;
        let holder_syntax = self.files[holder.file].clone();
        let DeclKind::TypeAlias(found) = &holder_syntax.decls.get(holder.decl)?.kind else { return None };
        Some((holder.clone(), found.fields.clone()?))
    }
}

/// A path segment starts with `_`.
fn is_private(path: &str) -> bool {
    path.split(['.', ':']).any(|segment| segment.starts_with('_') && !segment.starts_with("__"))
}

fn kind_is_method(func: &FuncRef) -> bool {
    func.takes_self()
}

/// `any` and `unknown` say nothing about a value's shape.
fn is_top_type(text: &str) -> bool {
    matches!(text.trim(), "any" | "unknown")
}

/// The outermost cast type of a value, ignoring `any`.
fn outer_cast(value: &Value) -> Option<&str> {
    let mut current = value;
    for _ in 0..16 {
        match current {
            Value::Cast { type_text, value } => {
                if !is_top_type(type_text) {
                    return Some(type_text);
                }
                current = value;
            }
            _ => return None,
        }
    }
    None
}

/// `Name`, `Name<...>`, `Module.Name`, `Module.Name<...>` (and a trailing `?`).
fn parse_type_name(text: &str) -> Option<(Option<String>, String)> {
    let text = text.trim().trim_end_matches('?');
    let head = match text.find('<') {
        Some(i) if text.ends_with('>') => &text[..i],
        Some(_) => return None,
        None => text,
    };
    let is_ident = |s: &str| {
        !s.is_empty()
            && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    match head.split_once('.') {
        Some((module, name)) if is_ident(module) && is_ident(name) => {
            Some((Some(module.to_string()), name.to_string()))
        }
        None if is_ident(head) => Some((None, head.to_string())),
        _ => None,
    }
}

/// `head<G>(a: A, B): R` for a function type.
fn render_callback(head: &str, callback: &CallbackType, method: bool) -> String {
    let params: Vec<String> = callback
        .params
        .iter()
        .skip(usize::from(method))
        .map(|p| match &p.name {
            Some(name) => format!("{name}: {}", p.type_text),
            None => p.type_text.clone(),
        })
        .collect();
    format!("{head}{}({}): {}", render_generics(&callback.generics), params.join(", "), callback.return_type)
}

/// The instance name of a module file: its stem, or the folder's name for `init.luau`.
fn module_stem(path: &Path) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let stem = stem.split('.').next().unwrap_or(stem);
    if stem == "init"
        && let Some(parent) = path.parent().and_then(|p| p.file_name()).and_then(|s| s.to_str())
    {
        return parent.to_string();
    }
    stem.to_string()
}

/// Names in a leading `<A, B = X, C...>` (the generics of a signature).
fn leading_generics(text: &str) -> Vec<String> {
    let Some(body) = text.strip_prefix('<') else { return Vec::new() };
    let mut names = Vec::new();
    let mut depth = 0u32;
    let mut part_start = true;
    let mut ident = String::new();
    for ch in body.chars() {
        match ch {
            '<' | '(' | '{' | '[' => depth += 1,
            '>' | ')' | '}' | ']' if depth == 0 => break,
            '>' | ')' | '}' | ']' => depth -= 1,
            ',' if depth == 0 => {
                if !ident.is_empty() {
                    names.push(std::mem::take(&mut ident));
                }
                part_start = true;
                continue;
            }
            _ => {}
        }
        if depth == 0 && part_start {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                ident.push(ch);
                continue;
            }
            if !ident.is_empty() {
                names.push(std::mem::take(&mut ident));
                part_start = false;
            }
        }
    }
    if !ident.is_empty() {
        names.push(ident);
    }
    names
}

/// The `(module, name)` pairs of [`type_names`], in order and without repeats.
fn type_names_in(text: &str) -> Vec<(Option<String>, String)> {
    let mut out: Vec<(Option<String>, String)> = Vec::new();
    for name in type_names(text) {
        let entry = (name.module.map(str::to_string), name.name.to_string());
        if !out.contains(&entry) {
            out.push(entry);
        }
    }
    out
}

/// One type name in a type text, such as `Types.Connection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeName<'a> {
    /// The name's bytes in the text, with the module but without type arguments.
    pub range: std::ops::Range<usize>,
    /// `Types` in `Types.Connection`; `None` for a bare name.
    pub module: Option<&'a str>,
    pub name: &'a str,
}

/// Every type name a type text refers to (`Name` or `Module.Name`), in order, generic
/// parameters included. Field names, strings, `typeof(...)`, value paths and builtins are skipped.
///
/// ```
/// let text = "(name: string, options: Types.DefineOptions?): Types.Bundle<D>";
/// let names: Vec<_> = gloss_resolve::type_names(text).into_iter().map(|n| &text[n.range]).collect();
/// assert_eq!(names, ["Types.DefineOptions", "Types.Bundle", "D"]);
/// ```
pub fn type_names(text: &str) -> Vec<TypeName<'_>> {
    const SKIP: &[&str] = &[
        "read", "write", "nil", "true", "false", "any", "unknown", "never", "string", "number", "boolean",
        "thread", "buffer", "vector", "type",
    ];
    let bytes = text.as_bytes();
    let is_start = |b: u8| b.is_ascii_alphabetic() || b == b'_';
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut out: Vec<TypeName<'_>> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'"' || c == b'\'' || c == b'`' {
            i += 1;
            while i < bytes.len() && bytes[i] != c {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
            continue;
        }
        if !is_start(c) || (i > 0 && (is_ident(bytes[i - 1]) || bytes[i - 1] == b'.')) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && is_ident(bytes[i]) {
            i += 1;
        }
        let first = &text[start..i];
        let mut module = None;
        let mut name = first;
        if i + 1 < bytes.len() && bytes[i] == b'.' && is_start(bytes[i + 1]) {
            let second = i + 1;
            let mut end = second;
            while end < bytes.len() && is_ident(bytes[end]) {
                end += 1;
            }
            i = end;
            if i < bytes.len() && bytes[i] == b'.' {
                // `a.b.c` is a value path, not a type name.
                while i < bytes.len() && (bytes[i] == b'.' || is_ident(bytes[i])) {
                    i += 1;
                }
                continue;
            }
            module = Some(first);
            name = &text[second..end];
        }
        if module.is_none() && first == "typeof" {
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'(' {
                let mut depth = 0u32;
                while j < bytes.len() {
                    match bytes[j] {
                        b'(' => depth += 1,
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                j += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                i = j;
            }
            continue;
        }
        let mut j = i;
        while j < bytes.len() && bytes[j] == b' ' {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b':' && bytes.get(j + 1) != Some(&b':') {
            continue;
        }
        if module.is_none() && SKIP.contains(&name) {
            continue;
        }
        out.push(TypeName { range: start..i, module, name });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_names() {
        assert_eq!(parse_type_name("Types.Codec<T>"), Some((Some("Types".into()), "Codec".into())));
        assert_eq!(parse_type_name("DebugApi"), Some((None, "DebugApi".into())));
        assert_eq!(parse_type_name("Foo?"), Some((None, "Foo".into())));
        assert_eq!(parse_type_name("{ string }"), None);
        assert_eq!(parse_type_name("typeof(x)"), None);
        assert_eq!(parse_type_name("A | B"), None);
    }

    #[test]
    fn names_in_type_text() {
        let names = |text: &str| -> Vec<String> {
            type_names_in(text)
                .into_iter()
                .map(|(m, n)| match m {
                    Some(m) => format!("{m}.{n}"),
                    None => n,
                })
                .collect()
        };
        assert_eq!(
            names("(name: string, defs: D, options: Types.DefineOptions?): Types.Bundle<D>"),
            ["D", "Types.DefineOptions", "Types.Bundle"]
        );
        assert_eq!(names("{ read Kind: \"A\" | \"B\", Value: typeof(x.y)?, [Key]: Map<K, V> }"), ["Key", "Map", "K", "V"]);
        assert_eq!(names("(self: Conn, ...number) -> (boolean, Err?)"), ["Conn", "Err"]);
        assert_eq!(names("a.b.c | Mod.Name"), ["Mod.Name"]);
        assert_eq!(leading_generics("<T, U = Map<K, V>, R...>(x: T)"), ["T", "U", "R"]);
        assert_eq!(leading_generics("(x: T)"), Vec::<String>::new());
        assert_eq!(module_stem(Path::new("src/Types.luau")), "Types");
        assert_eq!(module_stem(Path::new("src/Schema/init.luau")), "Schema");
        assert_eq!(module_stem(Path::new("src/Boot.server.luau")), "Boot");
    }
}
