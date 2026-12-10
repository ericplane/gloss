//! Builds a package's docs model from its surface, doc comments and docs-folder entries.
//!
//! Doc comments (`--[=[ ]=]` blocks and `---` groups) are placed and merged by these rules:
//!
//! 1. A comment above an item's declaration, definition or field type documents that item.
//! 2. Else its tags place it: `@within X` with `@function`/`@method`/`@prop Y` on `X.Y`, or
//!    `@type`/`@interface Y` on the type `Y`. Tags naming no item declare one in docs only.
//! 3. `@within` an unknown container is an [`IssueKind::Orphan`]; other tagged comments that fit
//!    nowhere are [`IssueKind::Unplaced`]; untagged ones above nothing public are ignored.
//! 4. Two comments on one item merge when one is only a summary ([`Weight::Summary`]): it gives
//!    the summary and the other the rest. Otherwise the second is an [`IssueKind::Duplicate`].
//! 5. `@ignore` drops the item and its members; `@private` keeps it with `attrs.private`.
//!
//! Docs-folder entries are placed by their heading's symbol once IDs are known:
//!
//! 1. An item with no doc comment takes the entry as its doc.
//! 2. A source comment that is only a summary line gives the summary; the entry gives the rest.
//! 3. Any other source comment wins over an entry with content ([`IssueKind::Conflict`]); a stub
//!    entry only sets the member's position.
//! 4. A second entry for an item is an [`IssueKind::Duplicate`]; the first by file path wins.
//! 5. A symbol naming nothing declares an item when the entry has a kind tag and its container
//!    exists, or `@class` and a bare name; otherwise it is an [`IssueKind::Orphan`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use gloss_doc::{DeclaredKind, DocBlock, ProblemKind, TagKind};
use gloss_resolve::{DeclRef, FieldRef, ItemKind, Package, PublicItem, Reason, Surface, Via};
use gloss_sidecar::{DocFile, Entry, UNSORTED};
use gloss_syntax::{Access, DeclKind, FileSyntax, Owner};

use crate::entries;
use crate::{
    Attrs, CodeParam, CodeSource, Declared, Deprecated, Described, DocForm, DocSource, Field, Issue, IssueKind,
    Item, Kind, Link, Note, PackageModel, Realm, Suggestion,
};

mod code;
mod comments;
mod links;
mod util;

use comments::{FileInfo, GapKey, Unit, UnitKind};
use util::{dotted, last_segment, split_last, strip_generics};

/// Builds the docs model of one package; its paths are relative to `project_root`. Never panics.
pub fn build(project_root: &Path, package: &Package, surface: &Surface) -> PackageModel {
    build_with_docs(project_root, package, surface, &[])
}

/// [`build`] with the package's docs-folder files merged in; `docs` may be in any order.
pub fn build_with_docs(project_root: &Path, package: &Package, surface: &Surface, docs: &[DocFile]) -> PackageModel {
    let built = catch_unwind(AssertUnwindSafe(|| Builder::new(project_root, package, surface, docs).run()));
    built.unwrap_or_else(|_| {
        let entry = util::relative(project_root, &surface.entry);
        PackageModel {
            name: package.name.clone(),
            root: surface.root.clone(),
            unresolved: vec![Note {
                file: entry.clone(),
                line: 0,
                message: "internal error: the docs model could not be built for this package".into(),
                path: None,
            }],
            entry,
            ..PackageModel::default()
        }
    })
}

type NodeId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Role {
    Member,
    Container,
    Type,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Callable {
    No,
    /// `__call` of a metatable: the first parameter is the table.
    Metatable,
    /// The package's value is a function.
    Root,
}

/// An item under construction.
#[derive(Debug, Clone)]
struct Node {
    role: Role,
    kind: Kind,
    name: String,
    /// A container's name before an `@class` renamed it.
    alt_name: Option<String>,
    /// A member's path below its container: `WaitReady`, `Raw.F32`.
    rel: String,
    /// Members: their container. Types: the container they live in.
    container: Option<NodeId>,
    declared: Declared,
    public_path: Option<String>,
    /// Index into `surface.items`.
    item: Option<usize>,
    /// Comment gaps that may document the node, ranked 0 declaration, 1 definition, 2 type.
    sites: Vec<(GapKey, u8)>,
    alias_path: Option<String>,
    alias_of: Option<NodeId>,
    /// A container made from or named after a type.
    class_type: Option<NodeId>,
    /// A data-table entry, kept only when a doc comment lands on it.
    latent: bool,
    private: bool,
    exported: bool,
    /// Types: the surface items of their fields.
    type_fields: Vec<usize>,
    /// Data-table properties: the surface items of their entries.
    entries: Vec<usize>,
    /// Containers: member nodes in order.
    members: Vec<NodeId>,
    doc: Option<usize>,
    /// A summary-only comment merged into `doc`: it gives the summary.
    summary_doc: Option<usize>,
    /// The doc sits at the item's code, so a hover line may sit below it.
    doc_at_code: bool,
    impl_fn: Option<(usize, Owner)>,
    callable: Callable,
    ignored: bool,
    id: String,
}

impl Node {
    fn new(role: Role, kind: Kind, name: impl Into<String>) -> Self {
        let name = name.into();
        Node {
            role,
            kind,
            rel: name.clone(),
            name,
            alt_name: None,
            container: None,
            declared: Declared::Code,
            public_path: None,
            item: None,
            sites: Vec::new(),
            alias_path: None,
            alias_of: None,
            class_type: None,
            latent: false,
            private: false,
            exported: false,
            type_fields: Vec::new(),
            entries: Vec::new(),
            members: Vec::new(),
            doc: None,
            summary_doc: None,
            doc_at_code: false,
            impl_fn: None,
            callable: Callable::No,
            ignored: false,
            id: String::new(),
        }
    }
}

/// Where a path of the surface leads while walking it.
#[derive(Debug, Clone)]
enum Frame {
    Container(NodeId),
    /// A call result whose members are all containers.
    Transparent,
    /// A data table: its entries are latent members of `container`.
    Table { container: NodeId, rel: String, property: NodeId },
}

/// A doc comment that wants a node.
#[derive(Debug, Clone)]
struct Claim {
    node: NodeId,
    unit: usize,
    /// 0..=2 for a comment at one of the node's sites, 3 by tags.
    rank: u8,
    class: bool,
    untagged: bool,
    at_code: bool,
    impl_fn: Option<(usize, Owner)>,
}

/// An issue whose message needs final IDs.
#[derive(Debug, Clone)]
enum Pending {
    Duplicate { node: NodeId, unit: usize, kept: usize },
    Orphan { unit: usize, within: String },
    Unplaced { unit: usize, why: String },
    WithinUnknown { node: NodeId, unit: usize, within: String },
    /// An entry whose symbol names nothing, with the symbol it most likely meant.
    EntryOrphan { unit: usize, message: String, help: String, suggestion: Option<String> },
    /// A second entry for an item.
    EntryDuplicate { node: NodeId, unit: usize, kept: usize },
    /// An entry with content for an item a doc comment documents.
    EntryConflict { node: NodeId, unit: usize, source: usize },
    /// An entry whose kind tag names something else than its heading.
    EntryName { unit: usize, line: u32, tag: String },
}

/// What a doc comment carries ([`Builder::weight`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Weight {
    /// No prose, and no tags but placement tags.
    Empty,
    /// At most [`SUMMARY_LINES`] lines of prose and no tags but placement tags.
    Summary,
    /// Other tags, or more prose than a summary.
    Full,
}

/// The most lines of prose a summary-only comment may have.
pub(crate) const SUMMARY_LINES: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnitUse {
    Unused,
    Ignored,
    Used,
}

struct Builder<'a> {
    root_dir: &'a Path,
    package: &'a Package,
    surface: &'a Surface,
    files: Vec<FileInfo<'a>>,
    file_index: HashMap<&'a Path, usize>,
    /// The path of each of `files`.
    file_paths: Vec<&'a Path>,
    /// How the docs name each listed type, by declaration.
    type_names: HashMap<(PathBuf, usize), String>,
    units: Vec<Unit>,
    unit_use: Vec<UnitUse>,
    /// Units of each gap, in order.
    gap_units: HashMap<GapKey, Vec<usize>>,
    nodes: Vec<Node>,
    root: NodeId,
    code_containers: Vec<NodeId>,
    type_classes: Vec<NodeId>,
    hand_classes: Vec<NodeId>,
    site_map: HashMap<GapKey, Vec<(NodeId, u8)>>,
    claims: Vec<Claim>,
    pending: Vec<Pending>,
    hand_members: HashMap<(NodeId, String), NodeId>,
    hand_types: HashMap<String, NodeId>,
    hand_class_names: HashMap<String, NodeId>,
    /// The class made from each type, whose prose the type shows.
    class_of_type: HashMap<NodeId, NodeId>,
    /// The docs-folder files.
    docs: &'a [DocFile],
    /// The units of their entries: files by path, then entries in file order.
    entry_units: Vec<usize>,
    /// The position of each node's first entry in `entry_units`.
    entry_rank: HashMap<NodeId, usize>,
}

impl<'a> Builder<'a> {
    fn new(root_dir: &'a Path, package: &'a Package, surface: &'a Surface, docs: &'a [DocFile]) -> Self {
        Builder {
            root_dir,
            package,
            surface,
            docs,
            entry_units: Vec::new(),
            entry_rank: HashMap::new(),
            files: Vec::new(),
            file_index: HashMap::new(),
            file_paths: Vec::new(),
            type_names: type_names(surface),
            units: Vec::new(),
            unit_use: Vec::new(),
            gap_units: HashMap::new(),
            nodes: Vec::new(),
            root: 0,
            code_containers: Vec::new(),
            type_classes: Vec::new(),
            hand_classes: Vec::new(),
            site_map: HashMap::new(),
            claims: Vec::new(),
            pending: Vec::new(),
            hand_members: HashMap::new(),
            hand_types: HashMap::new(),
            hand_class_names: HashMap::new(),
            class_of_type: HashMap::new(),
        }
    }

    fn run(mut self) -> PackageModel {
        self.read_files();
        self.read_entries();
        self.skeleton();
        self.index_sites();
        self.bind_classes();
        self.place_docs();
        self.resolve_claims();
        self.assign_homes();
        self.mark_ignored();
        if self.entry_units.is_empty() {
            self.assign_ids(false);
        } else {
            // Entries name items by ID, so they are placed once comments have settled the IDs.
            self.assign_ids(true);
            self.place_entries();
            self.mark_ignored();
            self.assign_ids(false);
        }
        self.finish()
    }

    fn read_files(&mut self) {
        // Every reference's comment run, so runs with no owner (a `return` line) are gaps too.
        let mut sites: HashMap<&Path, Vec<(usize, usize, bool)>> = HashMap::new();
        for item in &self.surface.items {
            for r in [&item.decl, &item.definition, &item.type_origin].into_iter().flatten() {
                sites.entry(r.file.as_path()).or_default().push((
                    r.comments.start,
                    r.comments.end,
                    r.comments.blank_line_after,
                ));
            }
        }
        for (index, (path, syntax)) in self.surface.files.iter().enumerate() {
            let rel = util::relative(self.root_dir, path);
            let file_sites = sites.get(path.as_path()).map(Vec::as_slice).unwrap_or(&[]);
            let info = comments::analyze(index, rel, syntax, file_sites, &mut self.units);
            self.files.push(info);
            self.file_index.insert(path.as_path(), index);
            self.file_paths.push(path.as_path());
        }
        self.unit_use = vec![UnitUse::Unused; self.units.len()];
        for (index, unit) in self.units.iter().enumerate() {
            if let Some(gap) = unit.gap {
                self.gap_units.entry(gap).or_default().push(index);
            }
        }
    }

    /// One unit per docs-folder entry: files by path, then entries in file order.
    fn read_entries(&mut self) {
        let docs = self.docs;
        let mut files: Vec<usize> = (0..docs.len()).collect();
        files.sort_by(|&a, &b| docs[a].path.cmp(&docs[b].path));
        for file in files {
            for (index, entry) in docs[file].entries.iter().enumerate() {
                self.units.push(Unit {
                    file: usize::MAX,
                    end: 0,
                    kind: UnitKind::Entry,
                    form: DocForm::Entry,
                    start_line: entry.line,
                    end_line: entry.end_line.max(entry.line),
                    gap: None,
                    block: entry.block.clone(),
                    lines: Vec::new(),
                    directive: false,
                    entry: Some((file, index)),
                });
                self.unit_use.push(UnitUse::Unused);
                self.entry_units.push(self.units.len() - 1);
            }
        }
    }

    /// The docs-folder entry behind a unit.
    fn entry_of(&self, unit: usize) -> Option<&'a Entry> {
        let (file, index) = self.units[unit].entry?;
        self.docs.get(file)?.entries.get(index)
    }

    /// The file a unit comes from, relative to the project root.
    fn unit_path(&self, unit: usize) -> String {
        match self.units[unit].entry {
            Some((file, _)) => self.docs[file].path.clone(),
            None => self.files[self.units[unit].file].rel.clone(),
        }
    }

    fn file_of(&self, r: &DeclRef) -> Option<usize> {
        self.file_index.get(r.file.as_path()).copied()
    }

    fn syntax_of(&self, r: &DeclRef) -> Option<&'a FileSyntax> {
        self.file_of(r).map(|f| self.files[f].syntax)
    }

    fn gap_of_ref(&self, r: &DeclRef) -> Option<GapKey> {
        let file = self.file_of(r)?;
        (r.comments.start < r.comments.end).then_some((file, r.comments.start, r.comments.end))
    }

    fn rel_of(&self, r: &DeclRef) -> String {
        match self.file_of(r) {
            Some(file) => self.files[file].rel.clone(),
            None => util::relative(self.root_dir, &r.file),
        }
    }

    fn add(&mut self, node: Node) -> NodeId {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    fn add_member(&mut self, container: NodeId, mut node: Node) -> NodeId {
        node.container = Some(container);
        let id = self.add(node);
        if let Some(c) = self.nodes.get_mut(container) {
            c.members.push(id);
        }
        id
    }

    /// The comment gaps above an item's declaration, definition and type origin, as selected.
    fn sites_of(&self, item: &PublicItem, decl: bool, definition: bool, type_origin: bool) -> Vec<(GapKey, u8)> {
        let mut out = Vec::new();
        let mut push = |r: &Option<DeclRef>, rank: u8| {
            if let Some(gap) = r.as_ref().and_then(|r| self.gap_of_ref(r))
                && !out.iter().any(|(g, _)| *g == gap)
            {
                out.push((gap, rank));
            }
        };
        if decl {
            push(&item.decl, 0);
        }
        if definition {
            push(&item.definition, 1);
        }
        if type_origin {
            push(&item.type_origin, 2);
        }
        out
    }

    fn skeleton(&mut self) {
        let surface = self.surface;
        let items = &surface.items;
        let root_index = items.iter().position(|item| item.via == Via::Root);
        let root_item = root_index.and_then(|i| items.get(i));
        let root_path = root_item.map_or_else(|| surface.root.clone(), |item| item.path.clone());

        let root_kind = match root_item.map(|item| item.kind) {
            Some(ItemKind::Class) => Kind::Class,
            _ => Kind::Namespace,
        };
        let mut root = Node::new(Role::Container, root_kind, surface.root.clone());
        root.public_path = Some(root_path.clone());
        root.item = root_index;
        if let Some(item) = root_item {
            root.sites = self.sites_of(item, true, true, true);
        }
        self.root = self.add(root);
        self.code_containers.push(self.root);

        let mut frames: HashMap<String, Frame> = HashMap::new();
        let mut value_nodes: HashMap<String, NodeId> = HashMap::new();
        frames.insert(root_path.clone(), Frame::Container(self.root));
        value_nodes.insert(root_path.clone(), self.root);

        if let Some(item) = root_item
            && matches!(item.kind, ItemKind::Function | ItemKind::Method | ItemKind::Callable)
        {
            let mut call = Node::new(Role::Member, Kind::Callable, "__call");
            call.item = root_index;
            call.public_path = Some(root_path.clone());
            call.sites = self.sites_of(item, true, true, true);
            call.callable = Callable::Root;
            self.add_member(self.root, call);
        }

        // Direct value children of each path, to spot transparent call results.
        let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
        for (index, item) in items.iter().enumerate() {
            if item.kind.is_type() || is_type_field(item.via) {
                continue;
            }
            if let Some((parent, _)) = split_last(&item.path) {
                children.entry(parent).or_default().push(index);
            }
        }
        let is_container_kind = |item: &PublicItem| {
            matches!(item.kind, ItemKind::Namespace | ItemKind::Class) && !item.private && item.alias_of.is_none()
        };

        let mut current_type: Option<NodeId> = None;
        for (index, item) in items.iter().enumerate() {
            if Some(index) == root_index {
                continue;
            }
            if matches!(item.via, Via::ExportedTypeField | Via::ReferencedTypeField) {
                if let Some(ty) = current_type {
                    self.nodes[ty].type_fields.push(index);
                }
                continue;
            }
            if item.kind.is_type() {
                let exported = item.via == Via::ExportedType;
                let name = if exported {
                    item.path.strip_prefix(&format!("{root_path}.")).unwrap_or(&item.path).to_string()
                } else {
                    item.path.clone()
                };
                let kind = if item.kind == ItemKind::TypeFunction { Kind::TypeFunction } else { Kind::Type };
                let mut node = Node::new(Role::Type, kind, name);
                node.item = Some(index);
                node.exported = exported;
                node.public_path = exported.then(|| item.path.clone());
                node.sites = self.sites_of(item, true, false, true);
                current_type = Some(self.add(node));
                continue;
            }
            current_type = None;

            // `Root()`: a call result of a callable package.
            let split = split_last(&item.path).or_else(|| item.path.strip_suffix("()").map(|parent| (parent, "()")));
            let Some((parent_path, last)) = split else { continue };
            // The nearest known frame above the item, and the path between.
            let mut frame_path = parent_path;
            let mut between: Vec<&str> = Vec::new();
            let mut frame = None;
            for _ in 0..64 {
                if let Some(found) = frames.get(frame_path) {
                    frame = Some(found.clone());
                    break;
                }
                let Some((up, segment)) = split_last(frame_path) else { break };
                between.push(segment);
                frame_path = up;
            }
            let Some(frame) = frame else { continue };
            between.reverse();
            let mut rel = between.join(".");
            if !rel.is_empty() {
                rel.push('.');
            }
            rel.push_str(last);

            match frame {
                Frame::Transparent => {
                    if is_container_kind(item) {
                        let mut node = Node::new(Role::Container, container_kind(item.kind), last);
                        node.item = Some(index);
                        node.public_path = Some(item.path.clone());
                        node.sites = self.sites_of(item, true, true, true);
                        let id = self.add(node);
                        self.code_containers.push(id);
                        frames.insert(item.path.clone(), Frame::Container(id));
                        value_nodes.insert(item.path.clone(), id);
                    }
                }
                Frame::Table { container, rel: table_rel, property } => {
                    let mut node = Node::new(Role::Member, member_kind(item.kind), last);
                    node.rel = format!("{table_rel}.{rel}");
                    node.item = Some(index);
                    node.public_path = Some(item.path.clone());
                    node.sites = self.sites_of(item, true, item.alias_of.is_none(), field_type(item));
                    node.latent = true;
                    node.private = item.private;
                    node.alias_path = item.alias_of.clone();
                    let entry_rel = node.rel.clone();
                    let id = self.add_member(container, node);
                    self.nodes[property].entries.push(index);
                    value_nodes.insert(item.path.clone(), id);
                    if item.kind == ItemKind::Table && item.alias_of.is_none() {
                        frames.insert(item.path.clone(), Frame::Table { container, rel: entry_rel, property: id });
                    }
                }
                Frame::Container(parent) => {
                    if is_container_kind(item) && last.ends_with("()") {
                        let kids = children.get(item.path.as_str()).map(Vec::as_slice).unwrap_or(&[]);
                        let live: Vec<&PublicItem> = kids
                            .iter()
                            .filter_map(|&k| items.get(k))
                            .filter(|kid| !kid.private && kid.alias_of.is_none())
                            .collect();
                        if !live.is_empty() && live.iter().all(|kid| is_container_kind(kid)) {
                            frames.insert(item.path.clone(), Frame::Transparent);
                            continue;
                        }
                        let name = self
                            .declared_type_name(item)
                            .or_else(|| Some(last.trim_end_matches("()").to_string()).filter(|n| !n.is_empty()))
                            .or_else(|| item.binding.clone())
                            .unwrap_or_else(|| "Result".to_string());
                        let mut node = Node::new(Role::Container, container_kind(item.kind), name);
                        node.item = Some(index);
                        node.public_path = Some(item.path.clone());
                        node.sites = self.sites_of(item, true, true, true);
                        let id = self.add(node);
                        self.code_containers.push(id);
                        frames.insert(item.path.clone(), Frame::Container(id));
                        value_nodes.insert(item.path.clone(), id);
                        continue;
                    }
                    if is_container_kind(item) {
                        let mut node = Node::new(Role::Container, container_kind(item.kind), last);
                        node.item = Some(index);
                        node.public_path = Some(item.path.clone());
                        node.sites = self.sites_of(item, false, true, true);
                        let id = self.add(node);
                        self.code_containers.push(id);
                        frames.insert(item.path.clone(), Frame::Container(id));
                        value_nodes.insert(item.path.clone(), id);

                        let mut holder = Node::new(Role::Member, Kind::Property, last);
                        holder.rel = rel;
                        holder.item = Some(index);
                        holder.public_path = Some(item.path.clone());
                        holder.sites = self.sites_of(item, true, false, false);
                        holder.alias_of = Some(id);
                        self.add_member(parent, holder);
                        continue;
                    }
                    if item.alias_of.is_some() && last.ends_with("()") {
                        continue;
                    }
                    let mut node = Node::new(Role::Member, member_kind(item.kind), last);
                    node.rel = rel.clone();
                    node.item = Some(index);
                    node.public_path = Some(item.path.clone());
                    node.sites = self.sites_of(item, true, item.alias_of.is_none(), field_type(item));
                    node.private = item.private;
                    node.alias_path = item.alias_of.clone();
                    if item.via == Via::Metatable || item.kind == ItemKind::Callable {
                        node.callable = Callable::Metatable;
                    }
                    let id = self.add_member(parent, node);
                    value_nodes.insert(item.path.clone(), id);
                    if item.kind == ItemKind::Table && item.alias_of.is_none() && !item.private {
                        frames.insert(item.path.clone(), Frame::Table { container: parent, rel, property: id });
                    }
                }
            }
        }

        // Aliases point at the node listed first.
        for index in 0..self.nodes.len() {
            if let Some(path) = self.nodes[index].alias_path.clone()
                && let Some(&target) = value_nodes.get(&path)
                && target != index
            {
                self.nodes[index].alias_of = Some(target);
            }
        }
    }

    /// The name of the type alias an item's type comes from.
    fn declared_type_name(&self, item: &PublicItem) -> Option<String> {
        let r = item.type_origin.as_ref()?;
        let decl = self.syntax_of(r)?.decls.get(r.decl?)?;
        match &decl.kind {
            DeclKind::TypeAlias(alias) => Some(alias.name.clone()),
            _ => None,
        }
    }

    fn index_sites(&mut self) {
        for (id, node) in self.nodes.iter().enumerate() {
            for &(gap, rank) in &node.sites {
                self.site_map.entry(gap).or_default().push((id, rank));
            }
        }
    }

    fn class_name(&self, unit: usize) -> String {
        let name = self.units[unit].block.declared_name().unwrap_or("");
        strip_generics(name).to_string()
    }

    fn bind_classes(&mut self) {
        let class_units: Vec<usize> = (0..self.units.len())
            .filter(|&u| {
                self.units[u].kind == UnitKind::Doc
                    && self.units[u].block.declared_kind() == Some(DeclaredKind::Class)
            })
            .collect();
        let mut bound: HashSet<NodeId> = HashSet::new();
        let mut done: HashSet<usize> = HashSet::new();

        // 1. Above a container's declaration, definition or type.
        for &unit in &class_units {
            let Some(gap) = self.units[unit].gap else { continue };
            let Some(candidates) = self.site_map.get(&gap) else { continue };
            let best = candidates
                .iter()
                .filter_map(|&(node, rank)| {
                    let n = &self.nodes[node];
                    match n.role {
                        Role::Container => Some((rank, node)),
                        Role::Member => n
                            .alias_of
                            .filter(|&target| self.nodes[target].role == Role::Container && n.item.is_some())
                            .filter(|&target| self.nodes[target].public_path == n.public_path)
                            .map(|target| (rank, target)),
                        Role::Type => None,
                    }
                })
                .min();
            if let Some((_, container)) = best {
                self.bind_class(unit, container, true, &mut bound);
                done.insert(unit);
            }
        }
        // 2. A container of that name.
        for &unit in &class_units {
            if done.contains(&unit) {
                continue;
            }
            let name = self.class_name(unit);
            let containers: Vec<NodeId> = self.code_containers.clone();
            let matching: Vec<NodeId> = containers
                .into_iter()
                .filter(|&c| self.nodes[c].name == name || self.nodes[c].alt_name.as_deref() == Some(name.as_str()))
                .collect();
            if let Some(&container) = matching.iter().find(|c| !bound.contains(c)).or(matching.first()) {
                self.bind_class(unit, container, false, &mut bound);
                done.insert(unit);
            }
        }
        // 3. A type of that name.
        for &unit in &class_units {
            if done.contains(&unit) {
                continue;
            }
            let name = self.class_name(unit);
            let gap = self.units[unit].gap;
            let found = (0..self.nodes.len())
                .filter(|&n| self.nodes[n].role == Role::Type && type_name_is(&self.nodes[n], &name))
                .min_by_key(|&n| {
                    let above = gap.is_some_and(|g| self.nodes[n].sites.iter().any(|(s, _)| *s == g));
                    (!above, !self.nodes[n].exported, n)
                });
            let Some(ty) = found else { continue };
            done.insert(unit);
            let above = gap.is_some_and(|g| self.nodes[ty].sites.iter().any(|(s, _)| *s == g));
            let class = match self.class_of_type.get(&ty) {
                Some(&class) => class,
                None => self.class_from_type(ty, &name),
            };
            self.bind_class(unit, class, above, &mut bound);
        }
        // 4. Declared in docs only.
        for &unit in &class_units {
            if done.contains(&unit) {
                continue;
            }
            let name = self.class_name(unit);
            let class = match self.hand_class_names.get(&name) {
                Some(&class) => class,
                None => {
                    let mut node = Node::new(Role::Container, Kind::Class, name.clone());
                    node.declared = Declared::Docs;
                    let class = self.add(node);
                    self.hand_classes.push(class);
                    self.hand_class_names.insert(name, class);
                    class
                }
            };
            self.bind_class(unit, class, false, &mut bound);
        }
    }

    /// `at_code`: the comment sits above the container's table or type.
    fn bind_class(&mut self, unit: usize, container: NodeId, at_code: bool, bound: &mut HashSet<NodeId>) {
        self.unit_use[unit] = UnitUse::Used;
        self.claims.push(Claim {
            node: container,
            unit,
            rank: 0,
            class: true,
            untagged: false,
            at_code,
            impl_fn: None,
        });
        if bound.insert(container) {
            let name = self.class_name(unit);
            let node = &mut self.nodes[container];
            if !name.is_empty() && node.name != name {
                node.alt_name = Some(std::mem::replace(&mut node.name, name));
            }
        }
    }

    /// A class over a type; its members are the type's fields when any of them is a function.
    fn class_from_type(&mut self, ty: NodeId, name: &str) -> NodeId {
        let mut node = Node::new(Role::Container, Kind::Class, name);
        node.class_type = Some(ty);
        let class = self.add(node);
        self.type_classes.push(class);
        self.class_of_type.insert(ty, class);

        let fields = self.nodes[ty].type_fields.clone();
        let items = &self.surface.items;
        let callable = fields.iter().any(|&f| {
            items.get(f).is_some_and(|item| matches!(item.kind, ItemKind::Function | ItemKind::Method))
        });
        if callable {
            for f in fields {
                let Some(item) = items.get(f) else { continue };
                let mut member = Node::new(Role::Member, member_kind(item.kind), last_segment(&item.path));
                member.item = Some(f);
                member.sites = self.sites_of(item, true, false, false);
                member.private = item.private;
                let id = self.add_member(class, member);
                for &(gap, rank) in &self.nodes[id].sites.clone() {
                    self.site_map.entry(gap).or_default().push((id, rank));
                }
            }
        }
        class
    }

    fn place_docs(&mut self) {
        for unit in 0..self.units.len() {
            if self.units[unit].kind != UnitKind::Doc || self.unit_use[unit] != UnitUse::Unused {
                continue;
            }
            match self.units[unit].block.declared_kind() {
                Some(DeclaredKind::Class) => {}
                Some(DeclaredKind::Type | DeclaredKind::Interface) => {
                    let name = self.units[unit].block.declared_name().unwrap_or("").to_string();
                    self.place_type(unit, strip_generics(&name), true);
                }
                Some(DeclaredKind::Function | DeclaredKind::Method | DeclaredKind::Prop) => {
                    let name = self.units[unit].block.declared_name().unwrap_or("").trim().to_string();
                    let kind = match self.units[unit].block.declared_kind() {
                        Some(DeclaredKind::Function) => Kind::Function,
                        Some(DeclaredKind::Method) => Kind::Method,
                        _ => Kind::Property,
                    };
                    self.place_member(unit, &name, kind, true);
                }
                None => self.place_untagged(unit),
            }
        }
    }

    /// Whether `unit` is its gap's last doc comment, or a block with only a summary below it.
    fn is_nearest(&self, unit: usize) -> bool {
        let Some(gap) = self.units[unit].gap else { return false };
        let last = self
            .gap_units
            .get(&gap)
            .and_then(|units| units.iter().rev().find(|&&u| self.units[u].kind == UnitKind::Doc))
            .copied();
        last == Some(unit) || last.is_some_and(|last| self.summary_below(unit, last))
    }

    /// Whether `summary` is a summary-only `---` group right below the `--[=[ ]=]` block `doc`.
    fn summary_below(&self, doc: usize, summary: usize) -> bool {
        let (d, s) = (&self.units[doc], &self.units[summary]);
        d.kind == UnitKind::Doc
            && s.kind == UnitKind::Doc
            && d.form == DocForm::Block
            && s.form == DocForm::TripleDash
            && d.gap.is_some()
            && d.gap == s.gap
            && self.weight(summary, true) != Weight::Full
            && d.gap.and_then(|gap| self.gap_units.get(&gap)).is_some_and(|units| {
                let after = units.iter().skip_while(|&&u| u != doc).skip(1);
                after.copied().find(|&u| self.units[u].kind == UnitKind::Doc) == Some(summary)
            })
    }

    /// The function declaration `unit` sits directly above, when named `name`'s last segment.
    fn fn_below(&self, unit: usize, name: &str) -> Option<(usize, Owner)> {
        if !self.is_nearest(unit) {
            return None;
        }
        let (file, start, end) = self.units[unit].gap?;
        let owner = self.files[file].owner_of.get(&(start, end))?;
        let view = code::fn_at_owner(self.files[file].syntax, owner)?;
        (view.name == last_segment(name.trim()) || name.is_empty()).then(|| (file, owner.clone()))
    }

    fn within_matches(&self, node: NodeId, within: Option<&str>) -> bool {
        let Some(within) = within.map(str::trim) else { return true };
        let Some(container) = self.nodes[node].container else { return false };
        let c = &self.nodes[container];
        let within = strip_generics(within);
        c.name == within || c.alt_name.as_deref() == Some(within) || c.public_path.as_deref() == Some(within)
    }

    fn find_container(&self, within: &str) -> Option<NodeId> {
        let within = strip_generics(within.trim());
        let all = self.code_containers.iter().chain(&self.type_classes).chain(&self.hand_classes);
        let all: Vec<NodeId> = all.copied().collect();
        all.iter()
            .copied()
            .find(|&c| self.nodes[c].name == within)
            .or_else(|| all.iter().copied().find(|&c| self.nodes[c].alt_name.as_deref() == Some(within)))
            .or_else(|| all.iter().copied().find(|&c| self.nodes[c].public_path.as_deref() == Some(within)))
    }

    /// A member of `container` by its path below it, also through properties holding containers.
    fn find_member(&self, container: NodeId, path: &str, depth: u32) -> Option<NodeId> {
        if depth > 8 {
            return None;
        }
        let path = dotted(path);
        let members = &self.nodes[container].members;
        if let Some(&found) = members.iter().find(|&&m| dotted(&self.nodes[m].rel) == path) {
            return Some(found);
        }
        let (first, rest) = path.split_once('.')?;
        let holder = members.iter().copied().find(|&m| self.nodes[m].rel == first)?;
        let target = self.nodes[holder].alias_of?;
        if self.nodes[target].role != Role::Container {
            return None;
        }
        self.find_member(target, rest, depth + 1)
    }

    /// `at_decl`: placed by tags directly above a declaration of the item's name.
    fn claim(
        &mut self,
        node: NodeId,
        unit: usize,
        rank: u8,
        untagged: bool,
        impl_fn: Option<(usize, Owner)>,
        at_decl: bool,
    ) {
        self.unit_use[unit] = UnitUse::Used;
        let at_code = rank < 3 || impl_fn.is_some() || at_decl;
        self.claims.push(Claim { node, unit, rank, class: false, untagged, at_code, impl_fn });
    }

    /// Whether `unit` sits directly above a declaration of any kind named `name`'s last segment.
    fn decl_below(&self, unit: usize, name: &str) -> bool {
        if !self.is_nearest(unit) {
            return false;
        }
        let Some((file, start, end)) = self.units[unit].gap else { return false };
        let Some(owner) = self.files[file].owner_of.get(&(start, end)) else { return false };
        self.declared_name(file, owner).is_some_and(|(declared, _)| declared == last_segment(name.trim()))
    }

    fn place_member(&mut self, unit: usize, name: &str, kind: Kind, tagged: bool) {
        let within = self.units[unit].block.within().map(str::to_string);
        let wanted = dotted(name);
        // At one of the item's own sites.
        if let Some(gap) = self.units[unit].gap
            && let Some(candidates) = self.site_map.get(&gap)
        {
            let found = candidates
                .iter()
                .filter(|&&(n, _)| {
                    let node = &self.nodes[n];
                    node.role == Role::Member
                        && (dotted(&node.rel) == wanted || node.name == wanted)
                        && self.within_matches(n, within.as_deref())
                })
                .min_by_key(|&&(n, rank)| (rank, n))
                .copied();
            if let Some((node, rank)) = found {
                self.claim(node, unit, rank, !tagged, None, false);
                return;
            }
        }
        // By tags.
        let Some(within) = within else {
            self.unit_use[unit] = UnitUse::Used;
            self.pending.push(Pending::Unplaced {
                unit,
                why: format!("`{name}` has no `@within` and is not above its declaration"),
            });
            return;
        };
        let Some(container) = self.find_container(&within) else {
            self.unit_use[unit] = UnitUse::Used;
            self.pending.push(Pending::Orphan { unit, within });
            return;
        };
        let impl_fn = self.fn_below(unit, name);
        let at_decl = self.decl_below(unit, name);
        if let Some(member) = self.find_member(container, name, 0) {
            self.claim(member, unit, 3, !tagged, impl_fn, at_decl);
            return;
        }
        let key = (container, wanted.clone());
        let member = match self.hand_members.get(&key) {
            Some(&member) => member,
            None => {
                let mut node = Node::new(Role::Member, kind, last_segment(&wanted));
                node.rel = wanted;
                node.declared = if impl_fn.is_some() { Declared::Code } else { Declared::Docs };
                let member = self.add_member(container, node);
                self.hand_members.insert(key, member);
                member
            }
        };
        self.claim(member, unit, 3, !tagged, impl_fn, at_decl);
    }

    fn place_type(&mut self, unit: usize, name: &str, tagged: bool) {
        // At the type's own declaration.
        if let Some(gap) = self.units[unit].gap
            && let Some(candidates) = self.site_map.get(&gap)
        {
            let found = candidates
                .iter()
                .filter(|&&(n, _)| self.nodes[n].role == Role::Type && type_name_is(&self.nodes[n], name))
                .min_by_key(|&&(n, rank)| (rank, n))
                .copied();
            if let Some((node, rank)) = found {
                self.claim(node, unit, rank, !tagged, None, false);
                return;
            }
        }
        // By name.
        let found = (0..self.nodes.len())
            .filter(|&n| self.nodes[n].role == Role::Type && type_name_is(&self.nodes[n], name))
            .min_by_key(|&n| (self.nodes[n].declared == Declared::Docs, !self.nodes[n].exported, n));
        if let Some(node) = found {
            self.claim(node, unit, 3, !tagged, None, false);
            return;
        }
        // Declared in docs only, in its `@within` container or the root.
        let within = self.units[unit].block.within().map(str::to_string);
        let home = match &within {
            Some(within) => match self.find_container(within) {
                Some(home) => home,
                None => {
                    self.unit_use[unit] = UnitUse::Used;
                    self.pending.push(Pending::Orphan { unit, within: within.clone() });
                    return;
                }
            },
            None => self.root,
        };
        if name.is_empty() {
            self.unit_use[unit] = UnitUse::Used;
            self.pending.push(Pending::Unplaced { unit, why: "the type has no name".into() });
            return;
        }
        let node = match self.hand_types.get(name) {
            Some(&node) => node,
            None => {
                let mut node = Node::new(Role::Type, Kind::Type, name);
                node.declared = Declared::Docs;
                node.container = Some(home);
                let node = self.add(node);
                self.hand_types.insert(name.to_string(), node);
                node
            }
        };
        self.claim(node, unit, 3, !tagged, None, false);
    }

    fn place_untagged(&mut self, unit: usize) {
        let within = self.units[unit].block.within().map(str::to_string);
        let nearest = self.is_nearest(unit);
        if nearest
            && let Some(gap) = self.units[unit].gap
            && let Some(candidates) = self.site_map.get(&gap)
        {
            let best = candidates
                .iter()
                .min_by_key(|&&(n, rank)| {
                    (!self.within_matches(n, within.as_deref()), rank, self.nodes[n].role, n)
                })
                .copied();
            if let Some((node, rank)) = best {
                self.claim(node, unit, rank, true, None, false);
                return;
            }
        }
        // `@within X` above a non-public declaration: the declaration names the member.
        if let Some(within) = &within
            && nearest
            && let Some((file, start, end)) = self.units[unit].gap
            && let Some(owner) = self.files[file].owner_of.get(&(start, end)).cloned()
            && let Some((name, kind)) = self.declared_name(file, &owner)
        {
            if kind == Kind::Type {
                if self.find_container(within).is_none() {
                    self.unit_use[unit] = UnitUse::Used;
                    self.pending.push(Pending::Orphan { unit, within: within.clone() });
                    return;
                }
                self.place_type(unit, &name, false);
            } else {
                self.place_member(unit, &name, kind, false);
            }
            return;
        }
        if let Some(within) = within {
            self.unit_use[unit] = UnitUse::Used;
            self.pending.push(Pending::Unplaced {
                unit,
                why: format!("it has `@within {within}` but no name and is not above a declaration"),
            });
            return;
        }
        // A summary line below a block placed by its tags summarizes the block's item.
        let above = self.units[unit].gap.and_then(|gap| {
            let units = self.gap_units.get(&gap)?;
            let at = units.iter().position(|&u| u == unit)?;
            units[..at].iter().rev().copied().find(|&u| self.units[u].kind == UnitKind::Doc)
        });
        if nearest
            && let Some(block) = above.filter(|&block| self.summary_below(block, unit))
            && let Some(claim) = self.claims.iter().find(|c| c.unit == block).cloned()
        {
            self.claim(claim.node, unit, claim.rank, true, claim.impl_fn, claim.at_code);
            return;
        }
        self.unit_use[unit] = UnitUse::Ignored;
    }

    /// The name and kind a declaration gives a doc comment without a name.
    fn declared_name(&self, file: usize, owner: &Owner) -> Option<(String, Kind)> {
        let syntax = self.files[file].syntax;
        if let Some(view) = code::fn_at_owner(syntax, owner) {
            return Some((view.name.clone(), code::fn_kind(&view)));
        }
        match owner {
            Owner::Decl(id) => match &syntax.decls.get(*id)?.kind {
                DeclKind::Local(local) => Some((local.name.clone(), Kind::Property)),
                DeclKind::Assign(assign) => Some((assign.target.last().to_string(), Kind::Property)),
                DeclKind::TypeAlias(alias) => Some((alias.name.clone(), Kind::Type)),
                DeclKind::TypeFunction(function) => Some((function.name.clone(), Kind::Type)),
                _ => None,
            },
            Owner::TableField { decl, path } => {
                let field = comments::table_field(comments::decl_value(syntax, *decl)?, path)?;
                match &field.key {
                    gloss_syntax::FieldKey::Name(name) => Some((name.clone(), Kind::Property)),
                    _ => None,
                }
            }
            Owner::TypeField { decl, index } => match &syntax.decls.get(*decl)?.kind {
                DeclKind::TypeAlias(alias) => {
                    let field = alias.fields.as_ref()?.get(*index)?;
                    let gloss_syntax::TypeFieldKey::Name(name) = &field.key else { return None };
                    let kind = match &field.callback {
                        Some(callback) if callback.takes_self() => Kind::Method,
                        Some(_) => Kind::Function,
                        None => Kind::Property,
                    };
                    Some((name.clone(), kind))
                }
                _ => None,
            },
            Owner::ReturnField { .. } => None,
        }
    }

    fn resolve_claims(&mut self) {
        let mut by_node: BTreeMap<NodeId, Vec<Claim>> = BTreeMap::new();
        for claim in std::mem::take(&mut self.claims) {
            by_node.entry(claim.node).or_default().push(claim);
        }
        for (node, mut claims) in by_node {
            claims.sort_by_key(|c| (c.rank, !c.class, c.unit));
            let mut seen: HashSet<usize> = HashSet::new();
            // The doc comment, and a summary-only comment merged into it.
            let mut doc: Option<Claim> = None;
            let mut summary: Option<Claim> = None;
            for claim in claims {
                if !seen.insert(claim.unit) {
                    continue;
                }
                let Some(current) = &doc else {
                    doc = Some(claim);
                    continue;
                };
                match (self.weight(current.unit, current.at_code), self.weight(claim.unit, claim.at_code)) {
                    (_, Weight::Empty) => {}
                    (Weight::Empty, _) => doc = Some(claim),
                    // A hover one-liner plus a full comment: one doc.
                    (Weight::Summary, Weight::Full) => summary = doc.replace(claim),
                    (Weight::Full, Weight::Summary) if summary.is_none() => summary = Some(claim),
                    // A short block with its summary line below it.
                    (Weight::Summary, Weight::Summary)
                        if summary.is_none() && self.summary_below(current.unit, claim.unit) =>
                    {
                        summary = Some(claim);
                    }
                    // A second summary adds nothing.
                    (Weight::Full | Weight::Summary, Weight::Summary) => {}
                    (Weight::Full, Weight::Full) => {
                        // An untagged comment at a definition or type is the code's own note.
                        if claim.untagged && claim.rank >= 1 {
                            continue;
                        }
                        self.pending.push(Pending::Duplicate { node, unit: claim.unit, kept: current.unit });
                    }
                }
            }
            let n = &mut self.nodes[node];
            if let Some(doc) = doc {
                n.doc = Some(doc.unit);
                n.doc_at_code = doc.at_code;
                if n.impl_fn.is_none() {
                    n.impl_fn = doc.impl_fn.or_else(|| summary.as_ref().and_then(|s| s.impl_fn.clone()));
                }
            }
            n.summary_doc = summary.map(|s| s.unit);
        }
        self.share_call_doc();
    }

    /// A callable package and its `__call` share their doc.
    fn share_call_doc(&mut self) {
        let root = self.root;
        let call = self.nodes[root].members.iter().copied().find(|&m| self.nodes[m].callable == Callable::Root);
        if let Some(call) = call {
            let (from, to) = match (self.nodes[root].doc, self.nodes[call].doc) {
                (None, Some(_)) => (call, root),
                (Some(_), None) => (root, call),
                _ => (root, root),
            };
            if from != to {
                self.nodes[to].doc = self.nodes[from].doc;
                self.nodes[to].summary_doc = self.nodes[from].summary_doc;
                self.nodes[to].doc_at_code = self.nodes[from].doc_at_code;
            }
        }
    }

    /// What a doc comment carries; with `at_code`, placement tags don't count.
    fn weight(&self, unit: usize, at_code: bool) -> Weight {
        let block = &self.units[unit].block;
        if block.tags.iter().any(|tag| !at_code || !entries::is_placement(&tag.kind)) {
            return Weight::Full;
        }
        let lines = block.description.lines().filter(|line| !line.trim().is_empty()).count();
        match lines {
            0 => Weight::Empty,
            1..=SUMMARY_LINES => Weight::Summary,
            _ => Weight::Full,
        }
    }

    /// Types live in their doc's `@within` container, else in the root.
    fn assign_homes(&mut self) {
        for node in 0..self.nodes.len() {
            if self.nodes[node].role != Role::Type || self.nodes[node].container.is_some() {
                continue;
            }
            let mut home = self.root;
            if let Some(unit) = self.nodes[node].doc
                && let Some(within) = self.units[unit].block.within().map(str::to_string)
            {
                match self.find_container(&within) {
                    Some(found) => home = found,
                    None => self.pending.push(Pending::WithinUnknown { node, unit, within }),
                }
            }
            self.nodes[node].container = Some(home);
        }
    }

    fn mark_ignored(&mut self) {
        for node in 0..self.nodes.len() {
            if let Some(unit) = self.nodes[node].doc
                && self.units[unit].block.is_ignored()
            {
                self.nodes[node].ignored = true;
            }
        }
        // A hidden container hides its members, and a hidden member its data-table entries.
        for node in 0..self.nodes.len() {
            let mut current = self.nodes[node].container;
            for _ in 0..8 {
                let Some(container) = current else { break };
                if self.nodes[container].ignored {
                    self.nodes[node].ignored = true;
                    break;
                }
                current = self.nodes[container].container;
            }
        }
    }

    fn page_order(&self) -> Vec<NodeId> {
        let mut types = self.type_classes.clone();
        types.sort_by_key(|&c| self.nodes[c].class_type);
        self.code_containers
            .iter()
            .chain(&types)
            .chain(&self.hand_classes)
            .copied()
            .filter(|&c| !self.nodes[c].ignored)
            .collect()
    }

    fn is_kept(&self, node: NodeId) -> bool {
        let n = &self.nodes[node];
        !n.ignored && (!n.latent || n.doc.is_some())
    }

    /// `provisional`: also give latent and hidden items IDs, last, for entries to name.
    fn assign_ids(&mut self, provisional: bool) {
        for node in &mut self.nodes {
            node.id.clear();
        }
        let mut taken: HashSet<String> = HashSet::new();
        let unique = |base: String, taken: &mut HashSet<String>| -> String {
            if taken.insert(base.clone()) {
                return base;
            }
            for n in 2.. {
                let candidate = format!("{base}#{n}");
                if taken.insert(candidate.clone()) {
                    return candidate;
                }
            }
            base
        };
        let order = self.page_order();
        for &container in &order {
            let id = unique(self.nodes[container].name.clone(), &mut taken);
            self.nodes[container].id = id;
        }
        for &container in &order {
            let container_id = self.nodes[container].id.clone();
            for member in self.nodes[container].members.clone() {
                if !self.is_kept(member) {
                    continue;
                }
                let base = self.member_id(&container_id, member);
                self.nodes[member].id = unique(base, &mut taken);
            }
        }
        for node in 0..self.nodes.len() {
            if self.nodes[node].role != Role::Type || self.nodes[node].ignored {
                continue;
            }
            let home = self.nodes[node].container.unwrap_or(self.root);
            let home_id = self.nodes[home].id.clone();
            let base = format!("type {home_id}.{}", self.nodes[node].name);
            self.nodes[node].id = unique(base, &mut taken);
        }
        if provisional {
            for &container in &order {
                let container_id = self.nodes[container].id.clone();
                for member in self.nodes[container].members.clone() {
                    let n = &self.nodes[member];
                    if n.ignored || !n.latent || !n.id.is_empty() {
                        continue;
                    }
                    let base = self.member_id(&container_id, member);
                    self.nodes[member].id = unique(base, &mut taken);
                }
            }
            // Hidden items last, so they take no shown item's ID; their entries are not orphans.
            let containers: Vec<NodeId> =
                self.code_containers.iter().chain(&self.type_classes).chain(&self.hand_classes).copied().collect();
            for &container in &containers {
                if self.nodes[container].id.is_empty() {
                    let id = unique(self.nodes[container].name.clone(), &mut taken);
                    self.nodes[container].id = id;
                }
            }
            for &container in &containers {
                let container_id = self.nodes[container].id.clone();
                for member in self.nodes[container].members.clone() {
                    let n = &self.nodes[member];
                    if !n.ignored || !n.id.is_empty() {
                        continue;
                    }
                    let base = self.member_id(&container_id, member);
                    self.nodes[member].id = unique(base, &mut taken);
                }
            }
            for node in 0..self.nodes.len() {
                let n = &self.nodes[node];
                if n.role != Role::Type || !n.ignored || !n.id.is_empty() {
                    continue;
                }
                let home = n.container.unwrap_or(self.root);
                let base = format!("type {}.{}", self.nodes[home].id, n.name);
                self.nodes[node].id = unique(base, &mut taken);
            }
        }
    }

    fn member_id(&self, container_id: &str, member: NodeId) -> String {
        let node = &self.nodes[member];
        let separator = if node.kind == Kind::Method { ":" } else { "." };
        let base = format!("{container_id}{separator}{}", dotted(&node.rel));
        if node.kind != Kind::Method {
            return base;
        }
        // Only the last step of a dotted path is the method's.
        match base.rfind('.') {
            Some(at) if at > container_id.len() => format!("{}:{}", &base[..at], &base[at + 1..]),
            _ => base,
        }
    }

    /// An item's `name`: the last segment of its path.
    fn item_name(&self, node: NodeId) -> String {
        let n = &self.nodes[node];
        match n.role {
            Role::Member => last_segment(&dotted(&n.rel)).to_string(),
            _ => n.name.clone(),
        }
    }

    /// Places every entry by its symbol and merges it into the item's docs, using provisional IDs.
    fn place_entries(&mut self) {
        let (model, by_id) = self.id_index();
        let classes = self.declare_entry_classes(&model, &by_id);
        let mut first: HashMap<NodeId, usize> = HashMap::new();
        for (rank, unit) in self.entry_units.clone().into_iter().enumerate() {
            let Some(entry) = self.entry_of(unit) else { continue };
            self.unit_use[unit] = UnitUse::Used;
            let found = model.resolve_link(&entry.symbol).and_then(|id| by_id.get(id)).copied();
            let node = match found.or_else(|| classes.get(&unit).copied()) {
                Some(node) => node,
                None => match self.declare_entry(unit, &entry.symbol, &model, &by_id) {
                    Ok(node) => node,
                    Err(orphan) => {
                        self.pending.push(orphan);
                        continue;
                    }
                },
            };
            if let Some(&kept) = first.get(&node) {
                self.pending.push(Pending::EntryDuplicate { node, unit, kept });
                continue;
            }
            first.insert(node, unit);
            self.entry_rank.insert(node, rank);
            self.check_entry_name(unit, &entry.symbol);
            self.merge_entry(node, unit);
        }
        self.share_call_doc();
    }

    /// The class each `@class` entry with a new bare name declares, by unit.
    fn declare_entry_classes(
        &mut self,
        model: &PackageModel,
        by_id: &HashMap<String, NodeId>,
    ) -> HashMap<usize, NodeId> {
        let mut out = HashMap::new();
        for unit in self.entry_units.clone() {
            let Some(entry) = self.entry_of(unit) else { continue };
            if self.units[unit].block.declared_kind() != Some(DeclaredKind::Class)
                || model.resolve_link(&entry.symbol).is_some_and(|id| by_id.contains_key(id))
            {
                continue;
            }
            let parts = entries::split_symbol(&entry.symbol);
            let name = strip_generics(parts.name).to_string();
            if parts.container.is_some() || name.is_empty() {
                continue;
            }
            let class = match self.hand_class_names.get(&name) {
                Some(&class) => class,
                None => {
                    let mut node = Node::new(Role::Container, Kind::Class, name.clone());
                    node.declared = Declared::Docs;
                    let class = self.add(node);
                    self.hand_classes.push(class);
                    self.hand_class_names.insert(name, class);
                    class
                }
            };
            out.insert(unit, class);
        }
        out
    }

    /// A model of the IDs so far, for [`PackageModel::resolve_link`], and the node behind each ID.
    fn id_index(&self) -> (PackageModel, HashMap<String, NodeId>) {
        let mut model = PackageModel::default();
        let mut by_id: HashMap<String, NodeId> = HashMap::new();
        for (node, n) in self.nodes.iter().enumerate() {
            if n.id.is_empty() || by_id.contains_key(&n.id) {
                continue;
            }
            by_id.insert(n.id.clone(), node);
            model.items.insert(
                n.id.clone(),
                Item {
                    id: n.id.clone(),
                    name: self.item_name(node),
                    kind: n.kind,
                    parent: None,
                    members: Vec::new(),
                    declared: n.declared,
                    public_path: n.public_path.clone(),
                    summary: None,
                    description: None,
                    signature: None,
                    ty: None,
                    fields: Vec::new(),
                    attrs: Attrs::default(),
                    errors: Vec::new(),
                    links: Vec::new(),
                    code: None,
                    doc: None,
                    summary_comment: None,
                    note: None,
                    computed: None,
                },
            );
        }
        for n in &self.nodes {
            if let Some(target) = n.alias_of
                && !n.id.is_empty()
                && !self.nodes[target].id.is_empty()
            {
                model.aliases.insert(n.id.clone(), self.nodes[target].id.clone());
            }
        }
        (model, by_id)
    }

    /// Declares the item an entry names when it has a kind tag and its container exists.
    fn declare_entry(
        &mut self,
        unit: usize,
        symbol: &str,
        model: &PackageModel,
        by_id: &HashMap<String, NodeId>,
    ) -> Result<NodeId, Pending> {
        let parts = entries::split_symbol(symbol);
        let kind = self.units[unit].block.declared_kind();
        if kind == Some(DeclaredKind::Class) {
            // `declare_entry_classes` already declared every class it could.
            return Err(self.entry_orphan(unit, symbol, kind, by_id));
        }
        let is_type = matches!(kind, Some(DeclaredKind::Type | DeclaredKind::Interface));
        let container = match parts.container {
            Some(text) => self.entry_container(text, model, by_id),
            None if is_type => Some(self.root),
            None => None,
        };
        let (Some(kind), Some(container), false) = (kind, container, parts.name.is_empty()) else {
            return Err(self.entry_orphan(unit, symbol, kind, by_id));
        };
        let name = parts.name.to_string();
        if is_type {
            if let Some(&node) = self.hand_types.get(&name) {
                return Ok(node);
            }
            let mut node = Node::new(Role::Type, Kind::Type, name.clone());
            node.declared = Declared::Docs;
            node.container = Some(container);
            let node = self.add(node);
            self.hand_types.insert(name, node);
            return Ok(node);
        }
        let key = (container, name.clone());
        if let Some(&member) = self.hand_members.get(&key) {
            return Ok(member);
        }
        let kind = match kind {
            DeclaredKind::Function => Kind::Function,
            DeclaredKind::Method => Kind::Method,
            _ => Kind::Property,
        };
        let mut node = Node::new(Role::Member, kind, name);
        node.declared = Declared::Docs;
        let member = self.add_member(container, node);
        self.hand_members.insert(key, member);
        Ok(member)
    }

    /// The container a symbol's container part names, by ID, path or a property holding it.
    fn entry_container(&self, text: &str, model: &PackageModel, by_id: &HashMap<String, NodeId>) -> Option<NodeId> {
        let found = model.resolve_link(text).and_then(|id| by_id.get(id)).copied();
        let found = found.and_then(|node| match self.nodes[node].role {
            Role::Container => Some(node),
            _ => self.nodes[node].alias_of.filter(|&target| self.nodes[target].role == Role::Container),
        });
        found.or_else(|| self.find_container(text))
    }

    fn entry_orphan(
        &self,
        unit: usize,
        symbol: &str,
        kind: Option<DeclaredKind>,
        by_id: &HashMap<String, NodeId>,
    ) -> Pending {
        let parts = entries::split_symbol(symbol);
        // Never suggest a hidden item: an entry for it documents nothing either.
        let shown = by_id.iter().filter(|&(_, &node)| !self.nodes[node].ignored).map(|(id, _)| id.as_str());
        let suggestion = entries::suggest(symbol, shown).map(str::to_string);
        let tag = kind.map(|kind| match kind {
            DeclaredKind::Function => "@function",
            DeclaredKind::Method => "@method",
            DeclaredKind::Prop => "@prop",
            DeclaredKind::Type => "@type",
            DeclaredKind::Interface => "@interface",
            DeclaredKind::Class => "@class",
        });
        let (message, fallback) = match (tag, parts.container) {
            (Some("@class"), _) => (
                format!("`{symbol}` has `@class`, but a class is declared by its name alone"),
                format!("write the heading as `{}`", parts.name),
            ),
            (None, Some(_)) => (
                format!("`{symbol}` names no item, so this entry documents nothing"),
                "fix the symbol, or declare the item in docs only with a kind tag such as `@function`".to_string(),
            ),
            (None, None) => {
                (format!("`{symbol}` names no item, so this entry documents nothing"), "fix the symbol".to_string())
            }
            (Some(tag), Some(container)) => (
                format!("`{symbol}` has `{tag}`, but `{container}` names no container to declare it in"),
                "fix the symbol, or declare the container first".to_string(),
            ),
            (Some(tag), None) => (
                format!("`{symbol}` has `{tag}`, but names no container to declare it in"),
                format!("write the symbol as `Container.{}`", parts.name),
            ),
        };
        let help = match &suggestion {
            Some(suggested) => format!("did you mean `{suggested}`?"),
            None => fallback,
        };
        Pending::EntryOrphan { unit, message, help, suggestion }
    }

    /// Reports a kind tag that names something else than the entry's heading, which wins.
    fn check_entry_name(&mut self, unit: usize, symbol: &str) {
        let Some(named) = self.units[unit].block.declared_name() else { return };
        let named = entries::split_symbol(named).name;
        if !named.is_empty() && named != entries::split_symbol(symbol).name {
            let line = self.units[unit]
                .block
                .tags
                .iter()
                .find(|tag| {
                    matches!(
                        tag.kind,
                        TagKind::Class(_)
                            | TagKind::Function(_)
                            | TagKind::Method(_)
                            | TagKind::Prop { .. }
                            | TagKind::Type { .. }
                            | TagKind::Interface(_)
                    )
                })
                .and_then(|tag| u32::try_from(tag.line).ok())
                .unwrap_or(self.units[unit].start_line);
            self.pending.push(Pending::EntryName { unit, line, tag: named.to_string() });
        }
    }

    /// Merges an item's first entry into its docs (entry rules 1 to 3).
    fn merge_entry(&mut self, node: NodeId, unit: usize) {
        let stub = self.entry_of(unit).is_some_and(Entry::is_stub);
        let n = &self.nodes[node];
        match n.doc {
            None => {
                let n = &mut self.nodes[node];
                n.doc = Some(unit);
                n.doc_at_code = false;
            }
            Some(source)
                if n.summary_doc.is_none() && entries::is_summary_line(&self.units[source].block) =>
            {
                let n = &mut self.nodes[node];
                n.summary_doc = Some(source);
                n.doc = Some(unit);
            }
            Some(source) => {
                // A hidden item shows neither, so the two do not conflict yet.
                if !stub && !self.nodes[node].ignored {
                    self.pending.push(Pending::EntryConflict { node, unit, source });
                }
            }
        }
    }

    /// Reorders a container's members by their entries; a member without one stays after the
    /// member with an entry that comes before it in code order, or first if none does.
    fn entry_order(&self, order: Vec<NodeId>) -> Vec<NodeId> {
        let mut ranked: Vec<NodeId> = order.iter().copied().filter(|m| self.entry_rank.contains_key(m)).collect();
        if ranked.is_empty() {
            return order;
        }
        ranked.sort_by_key(|m| self.entry_rank[m]);
        let mut after: HashMap<Option<NodeId>, Vec<NodeId>> = HashMap::new();
        let mut anchor = None;
        for &member in &order {
            if self.entry_rank.contains_key(&member) {
                anchor = Some(member);
            } else {
                after.entry(anchor).or_default().push(member);
            }
        }
        let mut out = after.remove(&None).unwrap_or_default();
        for member in ranked {
            out.push(member);
            out.extend(after.remove(&Some(member)).unwrap_or_default());
        }
        out
    }

    /// A node's doc comment from source: its `doc`, or its `summary_doc` when `doc` is an entry.
    fn source_doc(&self, node: NodeId) -> Option<usize> {
        let n = &self.nodes[node];
        match n.doc {
            Some(doc) if self.units[doc].kind == UnitKind::Entry => n.summary_doc,
            doc => doc,
        }
    }

    /// The doc comment whose text a node shows: its `doc`, or `summary_doc` for a stub entry.
    fn text_doc(&self, node: NodeId) -> Option<usize> {
        let n = &self.nodes[node];
        match n.doc {
            Some(doc) if self.entry_of(doc).is_some_and(Entry::is_stub) => n.summary_doc,
            doc => doc,
        }
    }

    /// The type a node's docs name with `read` (`@prop` or `@type`): its doc's, else its summary's.
    fn doc_given_type(&self, node: NodeId, read: fn(&DocBlock) -> Option<String>) -> Option<String> {
        [self.text_doc(node), self.nodes[node].summary_doc]
            .into_iter()
            .flatten()
            .find_map(|unit| read(&self.units[unit].block))
    }

    fn finish(&mut self) -> PackageModel {
        let order = self.page_order();
        let mut items: BTreeMap<String, Item> = BTreeMap::new();
        let mut aliases = BTreeMap::new();
        let mut class_types = BTreeMap::new();

        // Types listed in their containers after the values.
        let mut types_of: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
        for node in 0..self.nodes.len() {
            if self.nodes[node].role == Role::Type && !self.nodes[node].ignored {
                types_of.entry(self.nodes[node].container.unwrap_or(self.root)).or_default().push(node);
            }
        }

        // Type aliases by name, for doc types that fill in what the code leaves open.
        let alias_bodies = self.type_aliases();
        let type_aliases: BTreeMap<&str, &str> =
            alias_bodies.iter().map(|(name, body)| (name.as_str(), body.as_str())).collect();

        let mut emit: Vec<NodeId> = Vec::new();
        for &container in &order {
            emit.push(container);
            for &member in &self.nodes[container].members {
                if self.is_kept(member) {
                    emit.push(member);
                }
            }
            if let Some(types) = types_of.get(&container) {
                emit.extend(types.iter().copied());
            }
        }
        for node in emit {
            let item = self.item(node, types_of.get(&node).map(Vec::as_slice).unwrap_or(&[]), &type_aliases);
            if let Some(target) = self.nodes[node].alias_of
                && self.is_kept(target)
                && !self.nodes[target].id.is_empty()
            {
                aliases.insert(item.id.clone(), self.nodes[target].id.clone());
            }
            if let Some(ty) = self.nodes[node].class_type.or_else(|| self.call_result_type(node))
                && !self.nodes[ty].ignored
                && !self.nodes[ty].id.is_empty()
            {
                class_types.insert(item.id.clone(), self.nodes[ty].id.clone());
            }
            if !items.contains_key(&item.id) {
                items.insert(item.id.clone(), item);
            }
        }

        let mut model = PackageModel {
            name: self.package.name.clone(),
            version: util::manifest_version(self.package),
            entry: util::relative(self.root_dir, &self.surface.entry),
            root: self.surface.root.clone(),
            containers: order.iter().map(|&c| self.nodes[c].id.clone()).collect(),
            items,
            unresolved: self.unresolved_notes(),
            parse_errors: self.parse_error_notes(),
            issues: self.issues(),
            aliases,
            class_types,
        };
        // Links resolve once every item exists.
        let resolved: Vec<(String, Vec<Option<String>>)> = model
            .items
            .iter()
            .map(|(id, item)| {
                (id.clone(), item.links.iter().map(|link| model.resolve_link(&link.text).cloned()).collect())
            })
            .collect();
        for (id, targets) in resolved {
            if let Some(item) = model.items.get_mut(&id) {
                for (link, target) in item.links.iter_mut().zip(targets) {
                    link.target = target;
                }
            }
        }
        model
    }

    /// For a container made from a call result: the type it is named after.
    fn call_result_type(&self, node: NodeId) -> Option<NodeId> {
        let n = &self.nodes[node];
        if n.role != Role::Container {
            return None;
        }
        let item = self.surface.items.get(n.item?)?;
        if !item.path.ends_with("()") {
            return None;
        }
        let r = item.type_origin.as_ref()?;
        let gap = self.gap_of_ref(r);
        let line = r.line;
        (0..self.nodes.len()).find(|&t| {
            let ty = &self.nodes[t];
            ty.role == Role::Type
                && ty.name == n.name
                && ty.item.and_then(|i| self.surface.items.get(i)).is_some_and(|ti| {
                    [&ti.decl, &ti.type_origin]
                        .into_iter()
                        .flatten()
                        .any(|tr| tr.file == r.file && (tr.line == line || gap.is_some() && self.gap_of_ref(tr) == gap))
                })
        })
    }

    fn item(&self, node: NodeId, types: &[NodeId], type_aliases: &BTreeMap<&str, &str>) -> Item {
        let n = &self.nodes[node];
        let surface_item = n.item.and_then(|i| self.surface.items.get(i));
        let code = self.code_of(node);
        // The code's types as the docs name them; `code` keeps them as written.
        let code_files = self.code_files(node);
        let shown_code = code.as_ref().map(|code| self.as_class_method(node, self.shown_code(code, &code_files)));
        let doc_unit = n.doc;
        let doc = doc_unit.map(|unit| self.doc_source(node, unit));
        let summary_unit = n.summary_doc;
        let summary_comment = summary_unit.map(|unit| self.doc_source(node, unit));
        let note_unit = match self.source_doc(node) {
            Some(unit) => self.hover_line(unit).filter(|_| n.doc_at_code),
            None => self.plain_note(node),
        };
        let note = note_unit.map(|unit| self.doc_source(node, unit));
        let block = self.text_doc(node).map(|unit| &self.units[unit].block);

        // A summary line with only placement tags leaves the summary to the doc.
        let summary_of = |doc: &DocBlock, summary: Option<usize>| {
            summary
                .map(|unit| self.units[unit].block.summary())
                .filter(|s| !s.trim().is_empty())
                .or_else(|| Some(doc.summary()))
                .filter(|s| !s.trim().is_empty())
        };
        let mut summary = match block {
            Some(block) => summary_of(block, summary_unit),
            None => summary_unit.map(|unit| self.units[unit].block.summary()).filter(|s| !s.trim().is_empty()),
        };
        let mut description =
            block.map(|b| b.description.clone()).filter(|d| !d.trim().is_empty());
        // A type made into a class reads like its class.
        if summary.is_none()
            && description.is_none()
            && let Some(&class) = self.class_of_type.get(&node)
            && let Some(unit) = self.text_doc(class)
        {
            let class_block = &self.units[unit].block;
            summary = summary_of(class_block, self.nodes[class].summary_doc);
            description = Some(class_block.description.clone()).filter(|d| !d.trim().is_empty());
        }

        let parent = match n.role {
            Role::Container => None,
            _ => n.container.map(|c| self.nodes[c].id.clone()).filter(|id| !id.is_empty()),
        };
        let mut members: Vec<String> = Vec::new();
        if n.role == Role::Container {
            let order: Vec<NodeId> =
                n.members.iter().copied().filter(|&m| self.is_kept(m)).chain(types.iter().copied()).collect();
            members = self.entry_order(order).into_iter().map(|m| self.nodes[m].id.clone()).collect();
        }

        let signature = match n.kind {
            Kind::Function | Kind::Method | Kind::Callable | Kind::TypeFunction => {
                let head = match (n.kind, n.callable) {
                    (Kind::Callable, _) => {
                        n.container.map(|c| self.nodes[c].id.clone()).unwrap_or_else(|| n.id.clone())
                    }
                    (Kind::TypeFunction, _) => n.id.strip_prefix("type ").unwrap_or(&n.id).to_string(),
                    _ => n.id.clone(),
                };
                let drop_first = match n.callable {
                    Callable::Metatable => true,
                    Callable::Root => false,
                    Callable::No => {
                        n.kind == Kind::Method
                            && code.as_ref().and_then(|c| c.params.first()).is_some_and(|p| p.name == "self")
                    }
                };
                Some(code::signature(&head, shown_code.as_ref(), block, drop_first, type_aliases))
            }
            _ => None,
        };

        let ty = match n.role {
            Role::Type => or_doc_type(
                shown_code.as_ref().and_then(|c| c.ty.clone()),
                self.doc_given_type(node, doc_type),
                type_aliases,
            ),
            Role::Member if n.kind == Kind::Property => or_doc_type(
                surface_item
                    .and_then(|item| {
                        let text = item.type_text.as_deref()?;
                        let files: Vec<&Path> =
                            item.type_file.iter().map(PathBuf::as_path).chain(code_files.iter().copied()).collect();
                        Some(self.shown_type(text, &files))
                    })
                    .or_else(|| shown_code.as_ref().and_then(|c| c.ty.clone())),
                self.doc_given_type(node, doc_prop_type),
                type_aliases,
            )
            .or_else(|| {
                n.alias_of.filter(|&t| self.nodes[t].role == Role::Container).map(|t| self.nodes[t].id.clone())
            }),
            _ => None,
        };

        let fields = self.fields_of(node, block, type_aliases);
        let attrs = self.attrs_of(node, block);
        let errors = block
            .map(|b| {
                b.tags
                    .iter()
                    .filter_map(|tag| match &tag.kind {
                        TagKind::Error { ty, desc } => Some(Described { ty: ty.clone(), desc: desc.clone() }),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let links = self.links_of(doc_unit, summary_unit);

        Item {
            id: n.id.clone(),
            name: self.item_name(node),
            kind: n.kind,
            parent,
            members,
            declared: n.declared,
            public_path: n.public_path.clone(),
            summary,
            description,
            signature,
            ty,
            fields,
            attrs,
            errors,
            links,
            code,
            doc,
            summary_comment,
            note,
            computed: None,
        }
    }

    fn doc_source(&self, node: NodeId, unit: usize) -> DocSource {
        let u = &self.units[unit];
        if let Some(entry) = self.entry_of(unit) {
            return DocSource {
                file: self.unit_path(unit),
                line: u.start_line,
                end_line: u.end_line,
                form: DocForm::Entry,
                attached: false,
                block: u.block.clone(),
                signature: entry.signature.as_ref().map(|block| block.text.replace("\r\n", "\n")),
                review: entry.review.as_ref().map(|marker| marker.was.clone()),
                signature_line: entry.signature.as_ref().map(|block| block.line),
                review_line: entry.review.as_ref().map(|marker| marker.line),
            };
        }
        let attached = self.attached(node, unit);
        DocSource {
            file: self.files[u.file].rel.clone(),
            line: u.start_line,
            end_line: u.end_line,
            form: u.form,
            attached,
            block: u.block.clone(),
            signature: None,
            review: None,
            signature_line: None,
            review_line: None,
        }
    }

    /// Whether a comment is directly above the node's own code, with no blank line between.
    fn attached(&self, node: NodeId, unit: usize) -> bool {
        let u = &self.units[unit];
        let Some(gap) = u.gap else { return false };
        let n = &self.nodes[node];
        let own = n.sites.iter().any(|(g, _)| *g == gap)
            || n.class_type.is_some_and(|ty| self.nodes[ty].sites.iter().any(|(g, _)| *g == gap))
            || (n.doc_at_code && self.source_doc(node).is_some_and(|doc| self.units[doc].gap == Some(gap)));
        if !own {
            return false;
        }
        let file = &self.files[gap.0];
        if file.blank_after.get(&(gap.1, gap.2)).copied().unwrap_or(false) {
            return false;
        }
        let comments = &file.syntax.comments;
        let last = gap.2.min(comments.len());
        let start = u.end.saturating_sub(1);
        (start..last.saturating_sub(1)).all(|k| match (comments.get(k), comments.get(k + 1)) {
            (Some(a), Some(b)) => b.start_line <= a.end_line.saturating_add(1),
            _ => true,
        })
    }

    /// The unit right above the code below a gap, looking past directives (`-- selene: allow(...)`).
    fn code_unit(&self, gap: GapKey) -> Option<usize> {
        let units = self.gap_units.get(&gap)?;
        let mut index = units.len().checked_sub(1)?;
        while index > 0 && self.units[units[index]].directive {
            let directive = &self.units[units[index]];
            let previous = &self.units[units[index - 1]];
            if directive.start_line > previous.end_line.saturating_add(1) {
                break;
            }
            index -= 1;
        }
        units.get(index).copied()
    }

    /// A one-line prose comment between a `--[=[ ]=]` doc and its code: the item's note.
    fn hover_line(&self, doc: usize) -> Option<usize> {
        // Below a `---` group, a `--` line may be an LDoc continuation.
        if self.units[doc].form != DocForm::Block {
            return None;
        }
        let gap = self.units[doc].gap?;
        let last = self.code_unit(gap)?;
        let unit = &self.units[last];
        if last == doc || unit.kind != UnitKind::Plain || !unit.is_one_line() {
            return None;
        }
        let file = &self.files[gap.0];
        if file.blank_after.get(&(gap.1, gap.2)).copied().unwrap_or(false) {
            return None;
        }
        comments::is_prose(unit, file).then_some(last)
    }

    /// A plain prose comment right above one of the node's sites, as an undocumented item's note.
    fn plain_note(&self, node: NodeId) -> Option<usize> {
        let mut sites = self.nodes[node].sites.clone();
        sites.sort_by_key(|&(_, rank)| rank);
        for (gap, _) in sites {
            let Some(last) = self.code_unit(gap) else { continue };
            let unit = &self.units[last];
            let file = &self.files[gap.0];
            if unit.kind != UnitKind::Plain || file.blank_after.get(&(gap.1, gap.2)).copied().unwrap_or(false) {
                continue;
            }
            if comments::is_prose(unit, file) {
                return Some(last);
            }
        }
        None
    }

    /// The doc's links, then the summary comment's links that the doc lacks.
    fn links_of(&self, doc: Option<usize>, summary: Option<usize>) -> Vec<Link> {
        let mut out: Vec<Link> = Vec::new();
        for unit in [doc, summary].into_iter().flatten() {
            let mut found = Vec::new();
            let block = &self.units[unit].block;
            let lines = &block.description_lines;
            let line_of = |i: usize| lines.get(i).and_then(|&n| u32::try_from(n).ok());
            links::scan(&block.description, &line_of, &mut found);
            for tag in &block.tags {
                let text = match &tag.kind {
                    TagKind::Param { desc, .. }
                    | TagKind::Return { desc, .. }
                    | TagKind::Error { desc, .. }
                    | TagKind::Field { desc, .. }
                    | TagKind::Deprecated { desc, .. } => desc.as_deref(),
                    _ => None,
                };
                if let Some(text) = text {
                    let line = u32::try_from(tag.line).ok();
                    links::scan(text, &|_| line, &mut found);
                }
            }
            let from_doc = out.len();
            let file = self.unit_path(unit);
            for c in found {
                if Some(unit) != doc && out[..from_doc].iter().any(|k| k.text == c.text) {
                    continue;
                }
                out.push(Link { text: c.text, target: None, line: c.line, file: Some(file.clone()) });
            }
        }
        out
    }

    fn code_of(&self, node: NodeId) -> Option<CodeSource> {
        let n = &self.nodes[node];
        if let Some((file, owner)) = &n.impl_fn {
            let info = self.files.get(*file)?;
            if let Some(view) = code::fn_at_owner(info.syntax, owner) {
                return Some(code::code_from_fn(&view, info.rel.clone(), view.line, view.end_line, false));
            }
        }
        if n.role == Role::Container
            && let Some(ty) = n.class_type
        {
            return self.type_code(ty);
        }
        if n.declared == Declared::Docs {
            return None;
        }
        let item = self.surface.items.get(n.item?)?;
        match n.role {
            Role::Type => self.type_code(node),
            Role::Container => {
                let r = item.definition.as_ref().or(item.decl.as_ref()).or(item.type_origin.as_ref())?;
                let (line, end_line) = self.ref_lines(r);
                Some(CodeSource {
                    file: self.rel_of(r),
                    line,
                    end_line,
                    public: true,
                    ty: item.type_text.clone(),
                    ..CodeSource::default()
                })
            }
            Role::Member => match n.kind {
                Kind::Function | Kind::Method | Kind::Callable => self.function_code(item),
                _ => self.value_code(item),
            },
        }
    }

    /// First and last line of what a reference points at.
    fn ref_lines(&self, r: &DeclRef) -> (u32, u32) {
        let end = match (&r.field, self.syntax_of(r).and_then(|s| s.decls.get(r.decl?))) {
            (None, Some(decl)) => decl.span.end_line,
            _ => r.line,
        };
        (r.line, end.max(r.line))
    }

    fn function_code(&self, item: &PublicItem) -> Option<CodeSource> {
        let at = item.decl.as_ref().or(item.definition.as_ref())?;
        let file = self.rel_of(at);
        let (line, mut end_line) = self.ref_lines(at);
        // Its declaration, else definition, else a function on its line (`__call = function`).
        let mut view = self.syntax_of(at).and_then(|syntax| code::fn_at_ref(syntax, at));
        if let Some(found) = &view
            && (at.field.is_some() || at.decl.is_none())
        {
            end_line = end_line.max(found.end_line);
        }
        if view.is_none()
            && let Some(definition) = item.definition.as_ref().filter(|d| !std::ptr::eq(*d, at))
        {
            view = self.syntax_of(definition).and_then(|syntax| code::fn_at_ref(syntax, definition));
        }
        if view.is_none()
            && let Some(syntax) = self.syntax_of(at)
            && let Some(found) = code::fn_at_line(syntax, at.line, last_segment(&item.path))
        {
            end_line = end_line.max(found.end_line);
            view = Some(found);
        }
        if let Some(view) = view {
            let mut code = code::code_from_fn(&view, file, line, end_line, true);
            code.ty = item.type_text.clone();
            return Some(code);
        }
        // A field of a table type: the declaration, or the type the value takes its type from.
        for r in [&item.decl, &item.type_origin].into_iter().flatten() {
            if let Some(field) = self.syntax_of(r).and_then(|s| code::type_field(s, r)) {
                let mut code = code::code_from_type_field(field, self.rel_of(r), true);
                if !std::ptr::eq(r, at) {
                    code.file = file;
                    code.line = line;
                    code.end_line = end_line;
                }
                return Some(code);
            }
        }
        Some(CodeSource { file, line, end_line, public: true, ty: item.type_text.clone(), ..CodeSource::default() })
    }

    fn value_code(&self, item: &PublicItem) -> Option<CodeSource> {
        let at = item.decl.as_ref().or(item.definition.as_ref())?;
        if let Some(field) = self.syntax_of(at).and_then(|s| code::type_field(s, at)) {
            let mut code = code::code_from_type_field(field, self.rel_of(at), true);
            code.ty = item.type_text.clone().or(code.ty);
            return Some(code);
        }
        let (line, end_line) = self.ref_lines(at);
        Some(CodeSource {
            file: self.rel_of(at),
            line,
            end_line,
            public: true,
            ty: item.type_text.clone(),
            ..CodeSource::default()
        })
    }

    fn type_code(&self, node: NodeId) -> Option<CodeSource> {
        let item = self.surface.items.get(self.nodes[node].item?)?;
        let r = item.type_origin.as_ref().or(item.decl.as_ref())?;
        let syntax = self.syntax_of(r)?;
        let decl = syntax.decls.get(r.decl?)?;
        let file = self.rel_of(r);
        match &decl.kind {
            DeclKind::TypeAlias(alias) => {
                Some(code::code_from_alias(alias, file, decl.span.start_line, decl.span.end_line))
            }
            DeclKind::TypeFunction(function) => {
                let view = code::FnView {
                    sig: &function.sig,
                    name: function.name.clone(),
                    declaration: function.signature_text.clone(),
                    is_method: false,
                    attributes: &[],
                    line: decl.span.start_line,
                    end_line: decl.span.end_line,
                };
                Some(code::code_from_fn(&view, file, decl.span.start_line, decl.span.end_line, true))
            }
            _ => Some(CodeSource {
                file,
                line: r.line,
                end_line: r.line,
                public: true,
                ty: item.type_text.clone(),
                ..CodeSource::default()
            }),
        }
    }

    /// The function attributes (`@deprecated`) of the node's declaration.
    fn attributes_of(&self, node: NodeId) -> Vec<String> {
        let n = &self.nodes[node];
        if let Some((file, owner)) = &n.impl_fn
            && let Some(view) = self.files.get(*file).and_then(|f| code::fn_at_owner(f.syntax, owner))
        {
            return view.attributes.to_vec();
        }
        let Some(item) = n.item.and_then(|i| self.surface.items.get(i)) else { return Vec::new() };
        [&item.decl, &item.definition]
            .into_iter()
            .flatten()
            .find_map(|r| code::fn_at_ref(self.syntax_of(r)?, r))
            .map(|view| view.attributes.to_vec())
            .unwrap_or_default()
    }

    fn fields_of(&self, node: NodeId, block: Option<&DocBlock>, type_aliases: &BTreeMap<&str, &str>) -> Vec<Field> {
        let n = &self.nodes[node];
        let doc_fields: Vec<(String, Option<String>, Option<String>, u32)> = block
            .map(|b| {
                b.tags
                    .iter()
                    .filter_map(|tag| match &tag.kind {
                        TagKind::Field { name, ty, desc } => {
                            Some((name.clone(), ty.clone(), desc.clone(), u32::try_from(tag.line).unwrap_or(0)))
                        }
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let doc_desc = |name: &str| {
            doc_fields.iter().find(|(field, ..)| field == name).and_then(|(_, _, desc, _)| desc.clone())
        };
        let doc_type_of =
            |name: &str| doc_fields.iter().find(|(field, ..)| field == name).and_then(|(_, ty, ..)| ty.clone());
        let sources: &[usize] = match n.role {
            Role::Type => &n.type_fields,
            Role::Member if !n.entries.is_empty() => &n.entries,
            _ => &[],
        };
        let mut fields = Vec::new();
        for &index in sources {
            let Some(item) = self.surface.items.get(index) else { continue };
            let name = last_segment(&item.path).to_string();
            let field = item.decl.as_ref().and_then(|r| code::type_field(self.syntax_of(r)?, r));
            let access = field.and_then(|f| f.access).map(|a| match a {
                Access::Read => "read".to_string(),
                Access::Write => "write".to_string(),
            });
            let files: Vec<&Path> = item
                .type_file
                .iter()
                .map(PathBuf::as_path)
                .chain([&item.decl, &item.type_origin, &item.definition].into_iter().flatten().map(|r| r.file.as_path()))
                .collect();
            let ty = or_doc_type(
                item.type_text
                    .as_deref()
                    .or_else(|| field.map(|f| f.type_text.as_str()))
                    .map(|text| self.shown_type(text, &files)),
                doc_type_of(&name),
                type_aliases,
            );
            let (comment_desc, note) = match self.field_comment(item) {
                Some(unit) if self.units[unit].kind == UnitKind::Doc => {
                    (Some(self.units[unit].block.summary()).filter(|s| !s.trim().is_empty()), None)
                }
                Some(unit) => (None, Some(self.field_note(unit))),
                None => (None, None),
            };
            let desc = doc_desc(&name).or(comment_desc);
            fields.push(Field { name, ty, desc, access, line: item.decl.as_ref().map(|r| r.line), note, computed: None });
        }
        if fields.is_empty() && (n.role == Role::Type || n.declared == Declared::Docs) {
            for (name, ty, desc, line) in doc_fields {
                fields.push(Field { name, ty, desc, access: None, line: Some(line), note: None, computed: None });
            }
        }
        fields
    }

    /// The doc comment, or plain prose comment, directly above a field or entry.
    fn field_comment(&self, item: &PublicItem) -> Option<usize> {
        let r = item.decl.as_ref()?;
        let gap = self.gap_of_ref(r)?;
        let last = self.code_unit(gap)?;
        let unit = &self.units[last];
        let file = &self.files[gap.0];
        if file.blank_after.get(&(gap.1, gap.2)).copied().unwrap_or(false) {
            return None;
        }
        match unit.kind {
            UnitKind::Doc => Some(last),
            UnitKind::Plain => comments::is_prose(unit, file).then_some(last),
            UnitKind::Entry => None,
        }
    }

    /// A plain comment directly above a field, as the field's note.
    fn field_note(&self, unit: usize) -> DocSource {
        let u = &self.units[unit];
        DocSource {
            file: self.files[u.file].rel.clone(),
            line: u.start_line,
            end_line: u.end_line,
            form: u.form,
            attached: true,
            block: u.block.clone(),
            signature: None,
            review: None,
            signature_line: None,
            review_line: None,
        }
    }

    fn attrs_of(&self, node: NodeId, block: Option<&DocBlock>) -> Attrs {
        let n = &self.nodes[node];
        let mut attrs = Attrs::default();
        // An entry's group heading is its first `@tag`; a stub's is not.
        if let Some(group) = n
            .doc
            .and_then(|unit| self.entry_of(unit))
            .filter(|entry| !entry.is_stub())
            .and_then(|entry| entry.group.as_deref())
            && !group.trim().is_empty()
            && group != UNSORTED
        {
            attrs.tags.push(group.trim().to_string());
        }
        if let Some(block) = block {
            for tag in &block.tags {
                match &tag.kind {
                    TagKind::Server => push_realm(&mut attrs.realm, Realm::Server),
                    TagKind::Client => push_realm(&mut attrs.realm, Realm::Client),
                    TagKind::Plugin => push_realm(&mut attrs.realm, Realm::Plugin),
                    TagKind::Yields => attrs.yields = true,
                    TagKind::Deprecated { version, desc } => {
                        attrs.deprecated = Some(Deprecated { version: version.clone(), desc: desc.clone() });
                    }
                    TagKind::Since(version) => attrs.since = Some(version.clone()),
                    TagKind::Unreleased => attrs.unreleased = true,
                    TagKind::Private => attrs.private = true,
                    TagKind::Readonly => attrs.readonly = true,
                    TagKind::Tag(tag) if !attrs.tags.contains(tag) => attrs.tags.push(tag.clone()),
                    _ => {}
                }
            }
        }
        if n.private || (n.role != Role::Type && last_segment(&n.rel).starts_with('_') && !n.rel.starts_with("__")) {
            attrs.private = true;
        }
        if attrs.deprecated.is_none() && self.attributes_of(node).iter().any(|a| a == "deprecated") {
            attrs.deprecated = Some(Deprecated::default());
        }
        if !attrs.readonly
            && let Some(item) = n.item.and_then(|i| self.surface.items.get(i))
            && n.role == Role::Member
            && let Some(field) = item.decl.as_ref().and_then(|r| code::type_field(self.syntax_of(r)?, r))
            && field.access == Some(Access::Read)
        {
            attrs.readonly = true;
        }
        if attrs.realm.is_empty() && n.role == Role::Member {
            let mut current = n.container;
            for _ in 0..8 {
                let Some(container) = current else { break };
                if let Some(unit) = self.nodes[container].doc {
                    let realm = realm_of(&self.units[unit].block);
                    if !realm.is_empty() {
                        attrs.realm = realm;
                        break;
                    }
                }
                current = self.nodes[container].container;
            }
        }
        attrs
    }

    fn unresolved_notes(&self) -> Vec<Note> {
        self.surface
            .unresolved
            .iter()
            .filter(|u| u.reason != Reason::ParseError)
            .map(|u| Note {
                file: util::relative(self.root_dir, &u.location.file),
                line: u.location.line,
                message: format!("{}: {}", u.reason.label(), u.detail),
                path: u.path.clone(),
            })
            .collect()
    }

    fn parse_error_notes(&self) -> Vec<Note> {
        let mut notes = Vec::new();
        for (index, (path, syntax)) in self.surface.files.iter().enumerate() {
            let Some(first) = syntax.errors.first() else { continue };
            let more = syntax.errors.len() - 1;
            let mut message = first.message.clone();
            if more > 0 {
                message.push_str(&format!(" (and {more} more)"));
            }
            let public = self
                .surface
                .unresolved
                .iter()
                .find(|u| u.reason == Reason::ParseError && u.location.file == *path)
                .and_then(|u| u.path.clone());
            notes.push(Note {
                file: self.files.get(index).map_or_else(|| util::relative(self.root_dir, path), |f| f.rel.clone()),
                line: u32::try_from(first.line).unwrap_or(0),
                message,
                path: public,
            });
        }
        notes
    }

    fn issues(&self) -> Vec<Issue> {
        let mut issues = Vec::new();
        let id_of = |node: NodeId| Some(self.nodes[node].id.clone()).filter(|id| !id.is_empty());
        // An entry's item ID, or its symbol when the item is gone (`@ignore`).
        let entry_id = |node: NodeId, unit: usize| {
            id_of(node)
                .or_else(|| self.entry_of(unit).map(|entry| entry.symbol.clone()))
                .unwrap_or_else(|| "?".to_string())
        };
        let issue = |kind: IssueKind, id: Option<String>, unit: usize, message: String, help: Option<String>| Issue {
            kind,
            id,
            file: self.unit_path(unit),
            line: self.units[unit].start_line,
            message,
            help,
            suggestion: None,
        };
        for pending in &self.pending {
            let issue = match pending {
                Pending::Duplicate { node, unit, kept } => {
                    let id = id_of(*node);
                    let message = format!(
                        "`{}` already has a doc comment at {}:{}; this one is ignored",
                        id.as_deref().unwrap_or("?"),
                        self.unit_path(*kept),
                        self.units[*kept].start_line
                    );
                    issue(IssueKind::Duplicate, id, *unit, message, Some("merge the two comments into one".into()))
                }
                Pending::Orphan { unit, within } => {
                    let name = self.units[*unit].block.declared_name().unwrap_or("").trim();
                    let message = if name.is_empty() {
                        format!("`@within {within}` names no container")
                    } else {
                        format!("`@within {within}` names no container, so `{name}` has nowhere to go")
                    };
                    issue(IssueKind::Orphan, None, *unit, message, self.container_hint(within))
                }
                Pending::Unplaced { unit, why } => issue(
                    IssueKind::Unplaced,
                    None,
                    *unit,
                    format!("doc comment cannot be placed: {why}"),
                    Some("add `@within` with the container, or move the comment above the declaration".into()),
                ),
                Pending::WithinUnknown { node, unit, within } => {
                    let message = format!(
                        "`@within {within}` names no container; `{}` is listed under `{}`",
                        self.nodes[*node].name, self.nodes[self.root].id
                    );
                    issue(IssueKind::Orphan, id_of(*node), *unit, message, self.container_hint(within))
                }
                Pending::EntryOrphan { unit, message, help, suggestion } => {
                    let mut orphan = issue(IssueKind::Orphan, None, *unit, message.clone(), Some(help.clone()));
                    orphan.suggestion = suggestion.as_ref().zip(self.entry_of(*unit)).map(|(suggested, entry)| {
                        Suggestion { text: entry.symbol.clone(), replacement: suggested.clone() }
                    });
                    orphan
                }
                Pending::EntryDuplicate { node, unit, kept } => {
                    let message = format!(
                        "`{}` already has an entry at {}:{}; this one is ignored",
                        entry_id(*node, *unit),
                        self.unit_path(*kept),
                        self.units[*kept].start_line
                    );
                    issue(IssueKind::Duplicate, id_of(*node), *unit, message, Some("merge the two entries into one".into()))
                }
                Pending::EntryConflict { node, unit, source } => {
                    let message = format!(
                        "`{}` is documented in both {}:{} and {}:{}",
                        entry_id(*node, *unit),
                        self.unit_path(*source),
                        self.units[*source].start_line,
                        self.unit_path(*unit),
                        self.units[*unit].start_line
                    );
                    let help = "keep one; `gloss eject` or `gloss inline` moves docs between them";
                    issue(IssueKind::Conflict, id_of(*node), *unit, message, Some(help.into()))
                }
                Pending::EntryName { unit, line, tag } => {
                    let symbol = self.entry_of(*unit).map_or("?", |entry| entry.symbol.as_str());
                    let message = format!(
                        "the kind tag names `{tag}`, but the heading names `{symbol}`; the heading's symbol is used"
                    );
                    let mut named = issue(IssueKind::DocProblem, None, *unit, message, None);
                    named.line = *line;
                    named
                }
            };
            if !issues.iter().any(|i: &Issue| i.file == issue.file && i.line == issue.line && i.kind == issue.kind)
            {
                issues.push(issue);
            }
        }
        // Problems of the doc comments and entries.
        let mut placed: HashMap<usize, NodeId> = HashMap::new();
        for (node, n) in self.nodes.iter().enumerate() {
            for unit in [n.doc, n.summary_doc].into_iter().flatten() {
                placed.entry(unit).or_insert(node);
            }
        }
        for (index, unit) in self.units.iter().enumerate() {
            // Report used comments, comments meant for the docs (`@class` with no name) and entries.
            let reported = match self.unit_use[index] {
                UnitUse::Used => true,
                UnitUse::Ignored | UnitUse::Unused => comments::meant_for_docs(unit),
            };
            let reported = match unit.kind {
                UnitKind::Doc => reported,
                UnitKind::Entry => true,
                UnitKind::Plain => false,
            };
            if !reported {
                continue;
            }
            let node = placed.get(&index).copied();
            let id = node.and_then(id_of);
            for problem in &unit.block.problems {
                if problem.kind == ProblemKind::NotMoonwave && !self.loses_type(problem, node) {
                    continue;
                }
                issues.push(Issue {
                    kind: IssueKind::DocProblem,
                    id: id.clone(),
                    file: self.unit_path(index),
                    line: u32::try_from(problem.line).unwrap_or(unit.start_line),
                    message: problem.message.clone(),
                    help: None,
                    suggestion: None,
                });
            }
        }
        // Problems of the docs-folder files.
        for file in self.docs {
            for problem in &file.problems {
                issues.push(Issue {
                    kind: IssueKind::DocProblem,
                    id: None,
                    file: file.path.clone(),
                    line: problem.line,
                    message: problem.message.clone(),
                    help: None,
                    suggestion: None,
                });
            }
        }
        issues.sort_by(|a, b| {
            (&a.file, a.line, kind_order(a.kind), &a.message).cmp(&(&b.file, b.line, kind_order(b.kind), &b.message))
        });
        issues
    }

    /// Whether a Moonwave-only problem matters here: a missing type that no code supplies.
    fn loses_type(&self, problem: &gloss_doc::Problem, node: Option<NodeId>) -> bool {
        problem.message.contains("requires a type") && node.is_some_and(|node| self.code_of(node).is_none())
    }

    fn container_hint(&self, within: &str) -> Option<String> {
        let within_lower = within.trim().to_ascii_lowercase();
        let close = self
            .page_order()
            .into_iter()
            .map(|c| self.nodes[c].id.clone())
            .find(|id| id.to_ascii_lowercase() == within_lower);
        Some(match close {
            Some(id) => format!("did you mean `{id}`?"),
            None => format!("declare the container with `@class {}`", within.trim()),
        })
    }

    /// The files the code of `node` may be written in, most likely first.
    fn code_files(&self, node: NodeId) -> Vec<&'a Path> {
        let n = &self.nodes[node];
        let mut files: Vec<&'a Path> = Vec::new();
        if let Some((file, _)) = n.impl_fn
            && let Some(&path) = self.file_paths.get(file)
        {
            files.push(path);
        }
        let source = match (n.role, n.class_type) {
            (Role::Container, Some(ty)) => ty,
            _ => node,
        };
        let surface = self.surface;
        if let Some(item) = self.nodes[source].item.and_then(|i| surface.items.get(i)) {
            let refs = match self.nodes[source].role {
                Role::Type => [&item.type_origin, &item.decl, &item.definition],
                _ => [&item.decl, &item.definition, &item.type_origin],
            };
            for r in refs.into_iter().flatten() {
                if !files.contains(&r.file.as_path()) {
                    files.push(r.file.as_path());
                }
            }
        }
        files
    }

    /// A type written in one of `files`, with each listed `Module.Name` as the docs name it.
    fn shown_type(&self, text: &str, files: &[&Path]) -> String {
        let mut out = String::with_capacity(text.len());
        let mut cursor = 0;
        for name in gloss_resolve::type_names(text) {
            let Some(module) = name.module else { continue };
            let shown = files.iter().find_map(|file| {
                let decl = self.surface.type_decl(file, Some(module), name.name)?;
                self.type_names.get(&decl)
            });
            if let Some(shown) = shown {
                out.push_str(&text[cursor..name.range.start]);
                out.push_str(shown);
                cursor = name.range.end;
            }
        }
        out.push_str(&text[cursor..]);
        out
    }

    /// `code` with the types it shows written as the docs name them.
    fn shown_code(&self, code: &CodeSource, files: &[&Path]) -> CodeSource {
        let shown = |text: &Option<String>| text.as_deref().map(|text| self.shown_type(text, files));
        CodeSource {
            params: code
                .params
                .iter()
                .map(|param| CodeParam { name: param.name.clone(), ty: shown(&param.ty) })
                .collect(),
            returns: shown(&code.returns),
            generics: code.generics.iter().map(|generic| self.shown_type(generic, files)).collect(),
            ty: shown(&code.ty),
            ..code.clone()
        }
    }

    /// Each non-generic type alias's shown type by name; a name two types share is left out.
    fn type_aliases(&self) -> BTreeMap<String, String> {
        let mut found: BTreeMap<String, Option<String>> = BTreeMap::new();
        for node in 0..self.nodes.len() {
            let n = &self.nodes[node];
            if n.role != Role::Type || n.ignored || n.name.contains('<') {
                continue;
            }
            let code = self.code_of(node);
            if code.as_ref().is_some_and(|code| !code.generics.is_empty()) {
                continue;
            }
            let shown = code
                .as_ref()
                .and_then(|code| code.ty.as_deref())
                .map(|ty| self.shown_type(ty, &self.code_files(node)));
            let Some(body) = shown.or_else(|| self.doc_given_type(node, doc_type)) else {
                continue;
            };
            found
                .entry(n.name.clone())
                .and_modify(|seen| {
                    if seen.as_ref() != Some(&body) {
                        *seen = None;
                    }
                })
                .or_insert(Some(body));
        }
        found.into_iter().filter_map(|(name, body)| Some((name, body?))).collect()
    }

    /// A method's `code` with its bare `self` type renamed to its class (`self: Big` in `BigValue`).
    fn as_class_method(&self, node: NodeId, code: CodeSource) -> CodeSource {
        let n = &self.nodes[node];
        let class = n.container.and_then(|container| self.nodes[container].class_type);
        let receiver = code.params.first().filter(|param| param.name == "self").and_then(|param| param.ty.as_deref());
        let (Kind::Method, Some(class), Some(receiver)) = (n.kind, class, receiver) else {
            return code;
        };
        let receiver = receiver.trim().to_string();
        let class_name = self.nodes[class].name.as_str();
        // Only a bare name: `any`, `Signal<T>` and `Types.Signal` are left as they are.
        let bare = matches!(
            gloss_resolve::type_names(&receiver).as_slice(),
            [only] if only.module.is_none() && only.range == (0..receiver.len())
        );
        if !bare || receiver == class_name {
            return code;
        }
        let rename = |text: &Option<String>| {
            text.as_deref().map(|text| {
                let mut out = String::with_capacity(text.len());
                let mut cursor = 0;
                for name in gloss_resolve::type_names(text) {
                    if name.module.is_none() && name.name == receiver {
                        out.push_str(&text[cursor..name.range.start]);
                        out.push_str(class_name);
                        cursor = name.range.end;
                    }
                }
                out.push_str(&text[cursor..]);
                out
            })
        };
        CodeSource {
            params: code.params.iter().map(|param| CodeParam { name: param.name.clone(), ty: rename(&param.ty) }).collect(),
            returns: rename(&code.returns),
            ..code
        }
    }
}

/// How the docs name each listed type, by declaration: its exported name, else its path.
fn type_names(surface: &Surface) -> HashMap<(PathBuf, usize), String> {
    let prefix = format!("{}.", surface.root);
    let mut names = HashMap::new();
    for item in &surface.items {
        let name = match item.via {
            Via::ExportedType => item.path.strip_prefix(&prefix).unwrap_or_else(|| last_segment(&item.path)),
            Via::ReferencedType => item.path.as_str(),
            _ => continue,
        };
        for r in [&item.type_origin, &item.decl].into_iter().flatten() {
            if let Some(decl) = r.decl
                && r.field.is_none()
            {
                names.entry((r.file.clone(), decl)).or_insert_with(|| name.to_string());
            }
        }
    }
    names
}

fn is_type_field(via: Via) -> bool {
    matches!(via, Via::ExportedTypeField | Via::ReferencedTypeField)
}

/// Whether an item's type reference is a field of its container's type (a site for its docs).
fn field_type(item: &PublicItem) -> bool {
    item.type_origin.as_ref().is_some_and(|r| matches!(r.field, Some(FieldRef::Type(_))))
}

fn container_kind(kind: ItemKind) -> Kind {
    if kind == ItemKind::Class { Kind::Class } else { Kind::Namespace }
}

fn member_kind(kind: ItemKind) -> Kind {
    match kind {
        ItemKind::Function => Kind::Function,
        ItemKind::Method => Kind::Method,
        ItemKind::Callable => Kind::Callable,
        ItemKind::TypeFunction => Kind::TypeFunction,
        ItemKind::Type => Kind::Type,
        _ => Kind::Property,
    }
}

fn type_name_is(node: &Node, name: &str) -> bool {
    let name = strip_generics(name);
    !name.is_empty() && (node.name == name || last_segment(&node.name) == name)
}

fn push_realm(realms: &mut Vec<Realm>, realm: Realm) {
    if !realms.contains(&realm) {
        realms.push(realm);
    }
}

fn realm_of(block: &DocBlock) -> Vec<Realm> {
    let mut realms = Vec::new();
    for tag in &block.tags {
        match tag.kind {
            TagKind::Server => push_realm(&mut realms, Realm::Server),
            TagKind::Client => push_realm(&mut realms, Realm::Client),
            TagKind::Plugin => push_realm(&mut realms, Realm::Plugin),
            _ => {}
        }
    }
    realms
}

/// The type an `@type`/`@interface` comment gives.
fn doc_type(block: &DocBlock) -> Option<String> {
    block.tags.iter().find_map(|tag| match &tag.kind {
        TagKind::Type { ty, .. } => ty.clone(),
        _ => None,
    })
}

fn doc_prop_type(block: &DocBlock) -> Option<String> {
    block.tags.iter().find_map(|tag| match &tag.kind {
        TagKind::Prop { ty, .. } => ty.clone(),
        _ => None,
    })
}

/// The code's type, or the doc's where the code has none or the doc fills in an `any`/`string`.
fn or_doc_type(code: Option<String>, doc: Option<String>, aliases: &BTreeMap<&str, &str>) -> Option<String> {
    match (code, doc) {
        (Some(code), Some(doc)) if crate::types::fills_in(&doc, &code, aliases) => Some(doc),
        (Some(code), _) => Some(code),
        (None, doc) => doc,
    }
}

fn kind_order(kind: IssueKind) -> u8 {
    match kind {
        IssueKind::Duplicate => 0,
        IssueKind::Orphan => 1,
        IssueKind::Conflict => 2,
        IssueKind::Unplaced => 3,
        IssueKind::DocProblem => 4,
    }
}
