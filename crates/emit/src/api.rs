//! What goes on which API page, shared by every target.

use std::collections::{BTreeMap, BTreeSet};

use gloss_model::{DocForm, Item, Kind, PackageModel, Realm};

use crate::text;

/// The group of members that have no `@tag`.
pub const GENERAL: &str = "General";

/// Where each item of one package is shown.
pub struct Plan<'m> {
    pub model: &'m PackageModel,
    /// Containers with a page of their own, in the model's order, with their page paths.
    pub pages: Vec<(&'m Item, String)>,
    /// Containers shown on another's page: ID to the host's ID and the property holding it.
    pub inlined: BTreeMap<&'m str, (&'m str, &'m str)>,
    /// The Types page, when there are types to show.
    pub types_page: Option<String>,
    /// The types on it, in the order the docs declare them.
    pub types: Vec<&'m Item>,
    /// Type names on the Types page, for links from signatures and field types.
    type_names: BTreeMap<&'m str, &'m Item>,
    /// Container names with a page, for field types.
    page_names: BTreeMap<&'m str, &'m Item>,
    /// Classes with a page, for the types a signature names: `Connection`.
    class_names: BTreeMap<&'m str, &'m Item>,
}

/// One member as a page shows it.
#[derive(Clone)]
pub struct Member<'m> {
    pub item: &'m Item,
    /// The path below the page's container: `WaitReady`, `Raw.F32`, `Exchange.Attempt`.
    pub path: String,
    /// `:` for methods, else `.`.
    pub sep: char,
    pub group: String,
}

impl Member<'_> {
    /// The heading text: `.WaitReady`, `:Connect`, `.Exchange.Attempt`.
    pub fn heading(&self) -> String {
        format!("{}{}", self.sep, self.path)
    }

    /// The anchor before repeats are numbered.
    pub fn anchor(&self) -> String {
        text::slug(&self.path)
    }
}

impl<'m> Plan<'m> {
    pub fn new(model: &'m PackageModel, folder: String) -> Plan<'m> {
        let inlined = inlined_containers(model);
        let mut pages = Vec::new();
        let mut taken: BTreeSet<String> = BTreeSet::new();
        for id in &model.containers {
            let Some(item) = model.get(id) else { continue };
            if inlined.contains_key(id.as_str()) || is_hidden(model, item) {
                continue;
            }
            let page = unique(&mut taken, &folder, &text::slug(id));
            pages.push((item, page));
        }
        let types = types_on_page(model);
        let types_page = (!types.is_empty()).then(|| unique(&mut taken, &folder, "types"));
        let mut type_names = BTreeMap::new();
        for item in &types {
            type_names.entry(item.name.as_str()).or_insert(*item);
        }
        let page_names = pages.iter().map(|(item, _)| (item.name.as_str(), *item)).collect();
        let class_names = pages
            .iter()
            .filter(|(item, _)| item.kind == Kind::Class || model.class_types.contains_key(&item.id))
            .map(|(item, _)| (item.name.as_str(), *item))
            .collect();
        Plan { model, pages, inlined, types_page, types, type_names, page_names, class_names }
    }

    /// Whether the item is shown on some page, or is a container shown inside another.
    pub fn shows(&self, item: &Item) -> bool {
        self.inlined.contains_key(item.id.as_str()) || self.page_of(item).is_some()
    }

    /// The page an item is shown on, and whether it has a heading of its own there.
    pub fn page_of(&self, item: &Item) -> Option<(String, bool)> {
        if let Some((_, page)) = self.pages.iter().find(|(page_item, _)| page_item.id == item.id) {
            return Some((page.clone(), false));
        }
        if item.kind.is_type() {
            // A type behind a class is documented by the class's page.
            if let Some((class, _)) = self.model.class_types.iter().find(|(_, ty)| **ty == item.id)
                && let Some((_, page)) = self.pages.iter().find(|(page_item, _)| page_item.id == *class)
            {
                return Some((page.clone(), false));
            }
            if self.types.iter().any(|ty| ty.id == item.id) {
                return Some((self.types_page.clone()?, true));
            }
            return None;
        }
        let parent = item.parent.as_deref()?;
        let host = self.host_of(parent)?;
        let (_, page) = self.pages.iter().find(|(page_item, _)| page_item.id == host)?;
        if is_hidden(self.model, item) {
            return None;
        }
        Some((page.clone(), true))
    }

    /// The container whose page shows the members of `container`.
    fn host_of<'a>(&'a self, container: &'a str) -> Option<&'a str> {
        let mut current = container;
        for _ in 0..16 {
            match self.inlined.get(current) {
                Some((host, _)) => current = host,
                None => return Some(current),
            }
        }
        None
    }

    /// The members a container's page shows, inlined containers' included, in docs order; a
    /// property holding an inlined container comes first, followed by the container's members.
    pub fn members(&self, container: &'m Item) -> Vec<Member<'m>> {
        let (mut out, mut holders) = (Vec::new(), Vec::new());
        self.collect_members(container, "", None, &mut out, &mut holders, 0);
        // Stable, so entries and undocumented members keep the model's order.
        out.sort_by(|a, b| doc_position(a.item).cmp(&doc_position(b.item)));
        // Outer holders are found first, so an inner one's block stays inside the outer one's.
        for path in holders {
            out = gather(out, &path);
        }
        out
    }

    /// Adds the members to `out`, and to `holders` the paths of properties holding inlined containers.
    fn collect_members(
        &self,
        container: &'m Item,
        prefix: &str,
        inherited: Option<&str>,
        out: &mut Vec<Member<'m>>,
        holders: &mut Vec<String>,
        depth: usize,
    ) {
        for item in self.model.members(container) {
            if item.kind.is_type() || is_hidden(self.model, item) {
                continue;
            }
            let path = format!("{prefix}{}", member_path(container, item));
            let group = item
                .attrs
                .tags
                .first()
                .map(String::as_str)
                .or(inherited)
                .unwrap_or(GENERAL)
                .to_owned();
            let sep = if item.kind == Kind::Method { ':' } else { '.' };
            // A property holding a container shown here: itself, then the container's members.
            let shown_here = self.model.aliases.get(&item.id).and_then(|target| {
                let (host, name) = self.inlined.get(target.as_str())?;
                (*host == container.id && *name == item.name).then_some(target)
            });
            if let Some(target) = shown_here
                && depth < 8
                && let Some(inner) = self.model.get(target)
            {
                out.push(Member { item, path: path.clone(), sep, group: group.clone() });
                holders.push(path.clone());
                let inherited = item.attrs.tags.first().map(String::as_str).or(inherited);
                self.collect_members(inner, &format!("{path}."), inherited, out, holders, depth + 1);
                continue;
            }
            out.push(Member { item, path, sep, group });
        }
    }

    /// A member's signature as written from the page's container, or `Name: type` for a property.
    pub fn signature(&self, page: &Item, member: &Member) -> String {
        let item = member.item;
        let full = format!("{}{}{}", page.name, member.sep, member.path);
        if item.kind.is_callable() {
            if let Some(signature) = &item.signature {
                let own = item.parent.as_deref().and_then(|parent| self.model.get(parent));
                let text = signature.text.as_str();
                if let Some(own) = own
                    && own.id != page.id
                {
                    for sep in ['.', ':'] {
                        if let Some(rest) = text.strip_prefix(&format!("{}{sep}{}", own.name, item.name)) {
                            return format!("{full}{rest}");
                        }
                    }
                }
                return text.to_owned();
            }
            return format!("{full}()");
        }
        match &item.ty {
            Some(ty) => format!("{full}: {ty}"),
            None => full,
        }
    }

    /// The types and classes with docs that a signature names, in order, except `container`.
    pub fn type_refs(&self, signature: &str, head: &str, container: &str) -> Vec<&'m Item> {
        let body = signature.strip_prefix(head).unwrap_or(signature);
        let mut found: Vec<&'m Item> = Vec::new();
        for word in words(body) {
            if word == container {
                continue;
            }
            if let Some(item) = self.type_names.get(word).or_else(|| self.class_names.get(word))
                && !found.iter().any(|seen| seen.id == item.id)
            {
                found.push(item);
            }
        }
        found
    }

    /// The type or container with a page that a field's type names; `Server?` names `Server`.
    pub fn type_target(&self, ty: &str) -> Option<&'m Item> {
        let base = ty.strip_suffix('?').unwrap_or(ty).trim();
        self.type_names.get(base).or_else(|| self.page_names.get(base)).copied()
    }

    /// The Types page's groups, in order of first appearance.
    pub fn type_groups(&self) -> Vec<(String, Vec<&'m Item>)> {
        let mut groups: Vec<(String, Vec<&'m Item>)> = Vec::new();
        for item in &self.types {
            let group = item.attrs.tags.first().map(String::as_str).unwrap_or(GENERAL);
            match groups.iter_mut().find(|(name, _)| name == group) {
                Some((_, items)) => items.push(item),
                None => groups.push((group.to_owned(), vec![item])),
            }
        }
        groups
    }

    /// A type's heading: its name and generic parameters, `Codec<T>`.
    pub fn type_title(&self, item: &Item) -> String {
        let generics = item.code.as_ref().map(|code| code.generics.as_slice()).unwrap_or(&[]);
        let name = &item.name;
        if generics.is_empty() || name.contains('<') {
            name.clone()
        } else {
            format!("{name}<{}>", generics.join(", "))
        }
    }

    /// A type's declaration for its signature block: `type Codec<T> = { read __T: T }`.
    pub fn type_declaration(&self, item: &Item) -> Option<String> {
        if item.kind == Kind::TypeFunction {
            return item
                .code
                .as_ref()
                .and_then(|code| code.declaration.clone())
                .map(|declaration| declaration.strip_prefix("export ").unwrap_or(&declaration).to_owned());
        }
        let ty = item.ty.as_deref()?;
        Some(format!("type {} = {ty}", self.type_title(item)))
    }
}

/// The badges a member gets: what it is, where it runs, whether it yields.
pub fn badges(item: &Item) -> Vec<&'static str> {
    let mut out = Vec::new();
    if item.kind == Kind::Property {
        let signal = item.ty.as_deref().is_some_and(|ty| ty == "Signal" || ty.starts_with("Signal<"));
        out.push(if signal { "signal" } else { "property" });
    }
    for realm in &item.attrs.realm {
        out.push(match realm {
            Realm::Server => "server",
            Realm::Client => "client",
            Realm::Plugin => "plugin",
        });
    }
    if item.attrs.yields {
        out.push("yields");
    }
    if item.attrs.deprecated.is_some() {
        out.push("deprecated");
    }
    out
}

/// Groups members by [`Member::group`], groups in order of first appearance.
pub fn group<'a, 'm>(members: &'a [Member<'m>]) -> Vec<(&'a str, Vec<&'a Member<'m>>)> {
    let mut groups: Vec<(&str, Vec<&Member>)> = Vec::new();
    for member in members {
        match groups.iter_mut().find(|(name, _)| *name == member.group) {
            Some((_, list)) => list.push(member),
            None => groups.push((member.group.as_str(), vec![member])),
        }
    }
    groups
}

/// Sort key: docs-folder entries, then doc comments by file and line, then undocumented.
fn doc_position(item: &Item) -> (u8, &str, u32) {
    match &item.doc {
        Some(doc) if doc.form == DocForm::Entry => (0, "", 0),
        Some(doc) => (1, doc.file.as_str(), doc.line),
        None => (2, "", 0),
    }
}

/// The holder at `path` and the members below it moved together to where the first of them is,
/// holder first; a holder with no `@tag` joins the group of the member after it.
fn gather<'m>(members: Vec<Member<'m>>, path: &str) -> Vec<Member<'m>> {
    let below = format!("{path}.");
    let (mut block, mut rest) = (Vec::new(), Vec::new());
    let mut at = None;
    for member in members {
        if member.path == path {
            at.get_or_insert(rest.len());
            block.insert(0, member);
        } else if member.path.starts_with(&below) {
            at.get_or_insert(rest.len());
            block.push(member);
        } else {
            rest.push(member);
        }
    }
    if let [holder, next, ..] = block.as_mut_slice()
        && holder.path == path
        && holder.item.attrs.tags.is_empty()
    {
        holder.group = next.group.clone();
    }
    let at = at.unwrap_or(rest.len());
    rest.splice(at..at, block);
    rest
}

/// The path of a member below its container: its ID without the container's.
fn member_path(container: &Item, item: &Item) -> String {
    for sep in ['.', ':'] {
        if let Some(path) = item.id.strip_prefix(&format!("{}{sep}", container.id))
            && !path.is_empty()
        {
            return path.to_owned();
        }
    }
    item.name.clone()
}

/// The identifiers in type text outside strings, except parameter and field names.
fn words(text: &str) -> Vec<&str> {
    word_ranges(text).into_iter().map(|range| &text[range]).collect()
}

/// The byte ranges of [`words`].
pub(crate) fn word_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'"' || c == b'\'' {
            i += 1;
            while i < bytes.len() && bytes[i] != c {
                i += 1;
            }
            i += 1;
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let rest = text[i..].trim_start();
            if !(rest.starts_with(':') && !rest.starts_with("::")) {
                out.push(start..i);
            }
            continue;
        }
        i += 1;
    }
    out
}

/// `folder/<name>.md`, or `<name>-2.md` when that is taken.
fn unique(taken: &mut BTreeSet<String>, folder: &str, name: &str) -> String {
    let name = if name.is_empty() { "page" } else { name };
    let mut candidate = format!("{folder}/{name}.md");
    let mut n = 2;
    while !taken.insert(candidate.clone()) {
        candidate = format!("{folder}/{name}-{n}.md");
        n += 1;
    }
    candidate
}

/// Containers held by another container's property and with no docs of their own, shown on its
/// page. The property's docs speak for such a container without moving it.
fn inlined_containers(model: &PackageModel) -> BTreeMap<&str, (&str, &str)> {
    let mut out = BTreeMap::new();
    for (alias, target) in &model.aliases {
        let (Some(property), Some(container)) = (model.get(alias), model.get(target)) else {
            continue;
        };
        let Some(host) = property.parent.as_deref() else { continue };
        if !container.is_container()
            || model.own_docs(container).is_some()
            || host == target
            || out.contains_key(target.as_str())
        {
            continue;
        }
        if model.get(host).is_none_or(|host| !host.is_container()) {
            continue;
        }
        out.insert(target.as_str(), (host, property.name.as_str()));
    }
    // A cycle would hide both containers; give each its own page instead.
    let cyclic: Vec<&str> = out
        .keys()
        .copied()
        .filter(|start| {
            let mut current = *start;
            for _ in 0..16 {
                match out.get(current) {
                    Some((host, _)) if *host == *start => return true,
                    Some((host, _)) => current = host,
                    None => return false,
                }
            }
            true
        })
        .collect();
    for id in cyclic {
        out.remove(id);
    }
    out
}

/// The types the Types page shows: documented ones in docs order, then the rest in code order.
fn types_on_page(model: &PackageModel) -> Vec<&Item> {
    let backing: BTreeSet<&str> = model.class_types.values().map(String::as_str).collect();
    let mut types: Vec<&Item> = model
        .items
        .values()
        .filter(|item| item.kind.is_type())
        .filter(|item| !backing.contains(item.id.as_str()))
        .filter(|item| !is_hidden(model, item))
        .filter(|item| item.parent.as_deref().and_then(|parent| model.get(parent)).is_none_or(|parent| !parent.kind.is_type()))
        .filter(|item| item.public_path.is_some() || item.is_documented())
        .collect();
    types.sort_by_cached_key(|item| {
        let (file, line) = item
            .doc
            .as_ref()
            .map(|doc| (doc.file.as_str(), doc.line))
            .or_else(|| item.code.as_ref().map(|code| (code.file.as_str(), code.line)))
            .unwrap_or(("~", 0));
        (item.doc.is_none(), file.to_lowercase(), line, item.id.clone())
    });
    types
}

/// Whether an item, or a container above it, is private, `@ignore`d or named `_x` (not `__x`).
pub fn is_hidden(model: &PackageModel, item: &Item) -> bool {
    let own = |item: &Item| {
        item.attrs.private
            || (item.name.starts_with('_') && !item.name.starts_with("__"))
            || item.doc.as_ref().is_some_and(|doc| doc.block.is_ignored())
    };
    if own(item) {
        return true;
    }
    let mut current = item.parent.as_deref().and_then(|parent| model.get(parent));
    for _ in 0..16 {
        let Some(container) = current else { return false };
        if own(container) {
            return true;
        }
        current = container.parent.as_deref().and_then(|parent| model.get(parent));
    }
    false
}

/// The source file an item's page is edited in: its doc comment's file, else its code's.
pub fn source_of(item: &Item) -> Option<&str> {
    item.doc
        .as_ref()
        .map(|doc| doc.file.as_str())
        .or_else(|| item.code.as_ref().map(|code| code.file.as_str()))
}

/// A symbol link's display text, with `:` for a method linked as `Class.Method`.
pub fn link_display(written: &str, target: &Item) -> String {
    let mut text = written.trim();
    if text.len() >= 2 && text.starts_with('`') && text.ends_with('`') {
        text = &text[1..text.len() - 1];
    }
    let text = text.strip_prefix("type ").unwrap_or(text);
    if target.kind == Kind::Method
        && let Some(at) = text.rfind(['.', ':'])
        && &text[at..at + 1] == "."
    {
        return format!("{}:{}", &text[..at], &text[at + 1..]);
    }
    text.to_owned()
}

#[cfg(test)]
mod tests {
    use super::words;

    #[test]
    fn words_skip_names_of_parameters_and_fields() {
        assert_eq!(
            words(r#"(player: Player, fn: (data: { Path: Path, [Key]: "Value" }) -> ()): (boolean, Path?)"#),
            ["Player", "Path", "Key", "boolean", "Path"]
        );
    }
}
