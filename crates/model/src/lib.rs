//! The docs model: a package's public API merged from code, doc comments and docs-folder
//! entries ([`build`]), and its versioned JSON form ([`Model`]).

mod build;
mod entries;
pub mod types;

pub use build::{build, build_with_docs};

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Version of the JSON model. Bumped on any breaking change.
pub const SCHEMA_VERSION: u32 = 1;

/// A stable symbol ID from the public path: `Server#2`, `Signal:Connect`, `type Net.Group`.
pub type Id = String;

/// Everything gloss produced for one project.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Model {
    pub schema_version: u32,
    /// `gloss <version>`.
    pub generator: String,
    pub packages: Vec<PackageModel>,
}

impl Model {
    pub fn new(packages: Vec<PackageModel>) -> Self {
        Model {
            schema_version: SCHEMA_VERSION,
            generator: format!("gloss {}", env!("CARGO_PKG_VERSION")),
            packages,
        }
    }
}

/// The documented API of one package.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PackageModel {
    /// The package name from its manifest (`ericplane/signet`).
    pub name: String,
    pub version: Option<String>,
    /// Entry module, relative to the project root, with `/` separators.
    pub entry: String,
    /// The name the package's public value is known by (`Net`, `Scribe`).
    pub root: String,
    /// Container IDs in page order.
    pub containers: Vec<Id>,
    /// Every item, keyed by ID.
    pub items: BTreeMap<Id, Item>,
    /// What the resolver could not follow.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved: Vec<Note>,
    /// Files that failed to parse; they are skipped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parse_errors: Vec<Note>,
    /// Problems found while merging docs into the model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<Issue>,
    /// Items that stand for another item, by ID: a property holding a container, or a second name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub aliases: BTreeMap<Id, Id>,
    /// The type each class was made from or named after, by container ID.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub class_types: BTreeMap<Id, Id>,
}

impl PackageModel {
    pub fn get(&self, id: &str) -> Option<&Item> {
        self.items.get(id)
    }

    /// The items of a container, in order.
    pub fn members<'a>(&'a self, container: &'a Item) -> impl Iterator<Item = &'a Item> + 'a {
        container.members.iter().filter_map(|id| self.items.get(id))
    }

    /// The item whose docs speak for `item`: its [own docs](Self::own_docs), else those of the
    /// container it holds, else those of a property holding it.
    pub fn docs_of<'a>(&'a self, item: &'a Item) -> &'a Item {
        self.own_docs(item)
            .or_else(|| self.held_container(item).and_then(|container| self.own_docs(container)))
            .or_else(|| self.holders(item).find_map(|property| self.own_docs(property)))
            .unwrap_or(item)
    }

    /// The item itself when documented, else an undocumented class's documented type.
    pub fn own_docs<'a>(&'a self, item: &'a Item) -> Option<&'a Item> {
        if item.is_documented() {
            return Some(item);
        }
        self.class_types.get(&item.id).and_then(|ty| self.items.get(ty)).filter(|ty| ty.is_documented())
    }

    /// The container a property holds, unless it is the property's own parent (`Client.Raw`).
    pub fn held_container(&self, property: &Item) -> Option<&Item> {
        let target = self.alias_of(&property.id)?;
        (target.is_container() && property.parent.as_deref() != Some(target.id.as_str())).then_some(target)
    }

    /// The properties holding a container ([`held_container`](Self::held_container)), by ID.
    pub fn holders<'a>(&'a self, container: &'a Item) -> impl Iterator<Item = &'a Item> + 'a {
        self.aliases
            .iter()
            .filter(move |(_, target)| **target == container.id)
            .filter_map(|(property, _)| self.items.get(property))
            .filter(move |property| self.held_container(property).is_some())
    }

    /// Resolves a doc link's text (`Server.WaitReady`, `Signal:Connect`) to an item ID.
    pub fn resolve_link(&self, text: &str) -> Option<&Id> {
        let text = text.trim().trim_matches('`');
        self.resolve_exact(text).or_else(|| self.resolve_loose(text))
    }

    /// Values, then types, with either separator for the last step; then bare type names.
    fn resolve_exact(&self, text: &str) -> Option<&Id> {
        let swapped = swap_last_separator(text);
        let candidates = [
            Some(text.to_string()),
            swapped.clone(),
            Some(format!("type {text}")),
            swapped.map(|s| format!("type {s}")),
        ];
        for candidate in candidates.into_iter().flatten() {
            if let Some((id, _)) = self.items.get_key_value(candidate.as_str()) {
                return Some(id);
            }
        }
        self.items
            .iter()
            .find(|(_, item)| item.kind.is_type() && item.name == text)
            .map(|(id, _)| id)
    }

    /// Fallbacks: without a trailing `()`, as a public path, then through an alias.
    fn resolve_loose(&self, text: &str) -> Option<&Id> {
        let bare = text.strip_suffix("()").unwrap_or(text).trim();
        if bare.is_empty() {
            return None;
        }
        if bare != text
            && let Some(id) = self.resolve_exact(bare)
        {
            return Some(id);
        }
        let swapped = swap_last_separator(bare);
        for (id, item) in &self.items {
            if let Some(path) = item.public_path.as_deref()
                && (path == bare || swapped.as_deref() == Some(path))
            {
                return Some(id);
            }
        }
        // Replace the longest prefix that names an alias with its target.
        let mut cut = bare.len();
        for _ in 0..16 {
            let Some(at) = bare[..cut].rfind(['.', ':']) else { break };
            cut = at;
            let prefix = &bare[..at];
            let target = self
                .aliases
                .get(prefix)
                .or_else(|| self.resolve_exact(prefix).and_then(|id| self.aliases.get(id)));
            if let Some(target) = target {
                let rest = &bare[at..];
                let rewritten = format!("{target}{rest}");
                if rewritten != bare {
                    return self.resolve_exact(&rewritten);
                }
            }
        }
        None
    }

    /// The item an alias stands for.
    pub fn alias_of(&self, id: &str) -> Option<&Item> {
        self.items.get(self.aliases.get(id)?)
    }

    /// Each non-generic type alias's name mapped to its type; a name two types share is left out.
    pub fn type_aliases(&self) -> BTreeMap<&str, &str> {
        let mut found: BTreeMap<&str, Option<&str>> = BTreeMap::new();
        for item in self.items.values().filter(|item| item.kind == Kind::Type) {
            let code = item.code.as_ref();
            if code.is_some_and(|code| !code.generics.is_empty()) || item.name.contains('<') {
                continue;
            }
            let Some(body) = item.ty.as_deref().or_else(|| code.and_then(|code| code.ty.as_deref())) else {
                continue;
            };
            found
                .entry(item.name.as_str())
                .and_modify(|seen| {
                    if *seen != Some(body) {
                        *seen = None;
                    }
                })
                .or_insert(Some(body));
        }
        found.into_iter().filter_map(|(name, body)| Some((name, body?))).collect()
    }
}

fn swap_last_separator(text: &str) -> Option<String> {
    let index = text.rfind(['.', ':'])?;
    let mut out = text.to_string();
    let replacement = if &text[index..index + 1] == "." { ":" } else { "." };
    out.replace_range(index..index + 1, replacement);
    Some(out)
}

/// One documented symbol: a container, a member or a type.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub id: Id,
    /// The last segment of the path: `WaitReady`, `Server`, `ReadyInfo`.
    pub name: String,
    pub kind: Kind,
    /// The containing item; `None` for containers, which are all top-level.
    pub parent: Option<Id>,
    /// For containers: member IDs in page order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<Id>,
    /// Whether the item exists in code or was declared by hand in docs.
    pub declared: Declared,
    /// The path a consumer reaches it by (`Net.Server.WaitReady`), when statically public.
    pub public_path: Option<String>,
    /// One line for tooltips, indexes and the top of an entry.
    pub summary: Option<String>,
    /// Long-form Markdown.
    pub description: Option<String>,
    /// For functions, methods and callables.
    pub signature: Option<Signature>,
    /// For properties: the value's type. For types: the type's definition.
    pub ty: Option<String>,
    /// For table types and interfaces.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Field>,
    #[serde(default)]
    pub attrs: Attrs,
    /// `@error` entries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<Described>,
    /// Symbol links found in the summary and description.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
    /// The declaration in code.
    pub code: Option<CodeSource>,
    /// The doc comment or docs-folder entry the docs came from.
    pub doc: Option<DocSource>,
    /// A summary-only comment merged with `doc`: it gives the summary.
    pub summary_comment: Option<DocSource>,
    /// A plain `--` or `--[[ ]]` comment directly above the declaration; never published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<DocSource>,
    /// The type the Luau type checker gives the member; `None` when it was not probed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computed: Option<Computed>,
}

impl Item {
    /// True when the item has any prose.
    pub fn is_documented(&self) -> bool {
        self.summary.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.description.as_deref().is_some_and(|s| !s.trim().is_empty())
    }

    pub fn is_container(&self) -> bool {
        self.kind.is_container()
    }

    /// The expected text of the item's docs-folder signature block: its declaration, or
    /// `Name: Type` for a property. `None` when the code has neither.
    pub fn signature_block(&self) -> Option<String> {
        if self.declared == Declared::Docs {
            return None;
        }
        let code = self.code.as_ref()?;
        if let Some(declaration) = &code.declaration {
            return Some(declaration.clone());
        }
        match (self.kind, &code.ty) {
            (Kind::Property, Some(ty)) => Some(format!("{}: {ty}", self.name)),
            _ => None,
        }
    }
}

/// Normalizes a signature's whitespace, so reformatting it is no change.
///
/// ```
/// use gloss_model::normalize_signature;
///
/// assert_eq!(
///     normalize_signature("function Net.Flush(\n\tforce: boolean,\n\tlimit: number\n): number"),
///     "function Net.Flush(force: boolean, limit: number): number",
/// );
/// ```
pub fn normalize_signature(text: &str) -> String {
    let spaced = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(spaced.len());
    let mut chars = spaced.chars().peekable();
    while let Some(c) = chars.next() {
        if c == ' '
            && (out.ends_with(['(', '[', '{', '<'])
                || chars.peek().is_some_and(|next| matches!(next, ')' | ']' | '}' | '>' | ',')))
        {
            continue;
        }
        out.push(c);
    }
    out
}

/// Whether type text mentions `any` as a word, leaving the type or part of it open.
///
/// ```
/// use gloss_model::mentions_any;
///
/// assert!(mentions_any("any") && mentions_any("{ [string]: any }") && mentions_any("(...any) -> ()"));
/// assert!(!mentions_any("Company") && !mentions_any("anything") && !mentions_any("{ Many: number }"));
/// ```
pub fn mentions_any(ty: &str) -> bool {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    ty.match_indices("any").any(|(at, _)| {
        !ty[..at].chars().next_back().is_some_and(is_word) && !ty[at + 3..].chars().next().is_some_and(is_word)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A table of functions and nested namespaces.
    Namespace,
    /// A table used as a metatable or holding methods, or an `@class`.
    Class,
    Function,
    Method,
    /// Calling the container itself (`__call`).
    Callable,
    /// A non-function value.
    Property,
    Type,
    TypeFunction,
}

impl Kind {
    pub fn is_container(self) -> bool {
        matches!(self, Kind::Namespace | Kind::Class)
    }

    pub fn is_type(self) -> bool {
        matches!(self, Kind::Type | Kind::TypeFunction)
    }

    pub fn is_callable(self) -> bool {
        matches!(self, Kind::Function | Kind::Method | Kind::Callable)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Declared {
    /// Found in code.
    Code,
    /// Declared by hand in docs only, with no matching code.
    Docs,
}

/// A display signature: the code's types, or the doc's where the code has none or leaves them open.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Signature {
    /// One line: `Server.WaitReady(player: Player, timeout: number?): boolean`.
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub generics: Vec<String>,
    pub params: Vec<Param>,
    pub returns: Vec<Return>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Param {
    /// `...` for varargs.
    pub name: String,
    pub ty: Option<String>,
    pub desc: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Return {
    pub ty: Option<String>,
    pub desc: Option<String>,
}

/// A field of a table type or interface.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    pub ty: Option<String>,
    pub desc: Option<String>,
    /// `read` or `write` when the type says so.
    pub access: Option<String>,
    /// Source line of the field in code, or of its doc tag.
    pub line: Option<u32>,
    /// A plain comment directly above the field, as for [`Item::note`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<DocSource>,
    /// The type the Luau type checker gives the field; `None` when it was not probed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computed: Option<Computed>,
}

/// A member's type as the Luau type checker computes it on the probe fixture: an example instance.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Computed {
    /// The type in Luau syntax; set when every variant that found the member agrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ty: Option<String>,
    /// For a function type, the signature in [`Signature::text`] style; set like `ty`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// The type checker types the member `any`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub any: bool,
    /// No expression found the member: it is not on the real type.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missing: bool,
    /// Why no type could be read, when the probe failed for another reason than a missing member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The expression probed, when there was one: `Data.Server.Flush`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expr: Option<String>,
    /// One entry per expression, when there were several.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<ComputedVariant>,
    /// How the shown type compares with this one; with several expressions, the worst variant's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<DocCheck>,
}

/// What one probe expression gave for a member; see [`Computed`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputedVariant {
    /// The expression: `node.Music.Toggle`.
    pub expr: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ty: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub any: bool,
    /// The member does not exist on this instance, which is expected for some variants.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// How the shown type compares with this variant's type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<DocCheck>,
}

/// How a member's shown type compares with its computed type.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocCheck {
    pub verdict: Verdict,
    /// The shown type as checked, in Luau syntax with its names resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<String>,
    /// What the type checker said against the docs, or why it could not check them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The part of the type the first complaint is about, when it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<TypePart>,
    /// Shown parameter names that differ from the names in the real type.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<NameDiff>,
    /// With several expressions: the ones the verdict and note came from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exprs: Vec<String>,
}

/// How a shown type compares with a computed one, ordered best to worst, then `Unchecked`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    /// Each type fits the other.
    #[default]
    Equivalent,
    /// The real type fits the shown one but not the other way: the docs are looser than the code.
    Imprecise,
    /// The shown type fits the real one but not the other way: the docs promise too much.
    DocsWrong,
    /// Neither type fits the other.
    Unrelated,
    /// The shown type could not be checked; [`DocCheck::note`] says why.
    Unchecked,
}

impl Verdict {
    /// Whether the types disagree in a way worth a warning.
    pub fn is_mismatch(self) -> bool {
        matches!(self, Verdict::DocsWrong | Verdict::Unrelated)
    }
}

/// The part of a member's type a [`DocCheck`] complaint is about.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TypePart {
    /// The parameter with this shown name (the empty string when it has none).
    Param(String),
    /// The return type.
    Return,
}

/// A shown parameter name that differs from the real one, by position.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameDiff {
    /// The name the docs (or the code) show: `opts`.
    pub documented: String,
    /// The name in the computed type: `options`.
    pub real: String,
    /// With several expressions: the ones where the names differ.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exprs: Vec<String>,
}

/// Facts code cannot state, from tags (or inherited from the container).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Attrs {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub realm: Vec<Realm>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub yields: bool,
    pub deprecated: Option<Deprecated>,
    pub since: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unreleased: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub readonly: bool,
    /// `@tag` groups, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Realm {
    Server,
    Client,
    Plugin,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Deprecated {
    pub version: Option<String>,
    pub desc: Option<String>,
}

/// A type with an optional description (`@error`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Described {
    pub ty: String,
    pub desc: Option<String>,
}

/// A symbol link in prose: `[Server.WaitReady]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Link {
    /// The text between the brackets.
    pub text: String,
    /// The resolved item, `None` when nothing matched.
    pub target: Option<Id>,
    /// Source line of the link.
    pub line: Option<u32>,
    /// The file the link is written in, relative to the project root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

/// The declaration in code, as written.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CodeSource {
    /// Relative to the project root, `/` separators.
    pub file: String,
    pub line: u32,
    pub end_line: u32,
    /// Reachable from the entry module; `false` when found only through a doc comment above it.
    pub public: bool,
    /// The declaration on one line: a function signature or a type declaration.
    pub declaration: Option<String>,
    /// Parameters as written, without the implicit `self` of a `:` method.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<CodeParam>,
    /// The return annotation as written: `boolean`, `(boolean, string?)`.
    pub returns: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub generics: Vec<String>,
    /// The declared type of a value, or the body of a type.
    pub ty: Option<String>,
    /// Declared with `:`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_method: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CodeParam {
    /// `...` for varargs.
    pub name: String,
    pub ty: Option<String>,
}

/// Where docs came from.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocSource {
    /// Relative to the project root, `/` separators.
    pub file: String,
    /// First and last line of the comment.
    pub line: u32,
    pub end_line: u32,
    pub form: DocForm,
    /// Directly above the code declaration (no blank line).
    pub attached: bool,
    /// The parsed comment, kept for checks. Not part of the JSON contract.
    #[serde(skip)]
    pub block: gloss_doc::DocBlock,
    /// For a docs-folder entry: the text of its signature block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// For a docs-folder entry: the old signature its review marker records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
    /// For a docs-folder entry: the line of its signature block's opening fence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_line: Option<u32>,
    /// For a docs-folder entry: the line of its review marker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_line: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocForm {
    /// `--[=[ ]=]` or `--[[ ]]`.
    Block,
    /// `---` lines.
    TripleDash,
    /// Plain `--` lines.
    DoubleDash,
    /// An entry in a docs-folder Markdown file.
    Entry,
}

/// A location with a message, for things that could not be read or followed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Note {
    pub file: String,
    pub line: u32,
    pub message: String,
    /// The public path left incomplete, if any.
    pub path: Option<String>,
}

/// A problem found while merging docs into the model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Issue {
    pub kind: IssueKind,
    /// The item concerned, when there is one.
    pub id: Option<Id>,
    pub file: String,
    pub line: u32,
    pub message: String,
    pub help: Option<String>,
    /// A replacement the issue suggests, for `gloss fix --suggested`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<Suggestion>,
}

/// Text to replace on an issue's line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    /// The text as written on the line.
    pub text: String,
    /// What to write instead.
    pub replacement: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueKind {
    /// Two doc comments describe the same item.
    Duplicate,
    /// A doc comment or entry names something that does not exist and cannot be declared.
    Orphan,
    /// Two sources disagree in a way the merge cannot settle.
    Conflict,
    /// A doc comment with tags that could not be placed on any item.
    Unplaced,
    /// A malformed doc comment ([`gloss_doc::Problem`]).
    DocProblem,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ITEM: &str = r#"{
        "id": "Value.Toggle", "name": "Toggle", "kind": "function", "parent": "Value",
        "declared": "docs", "public_path": null, "summary": null, "description": null,
        "signature": null, "ty": null, "code": null, "doc": null, "summary_comment": null,
        "fields": [{ "name": "Enabled", "ty": "boolean", "desc": null, "access": null, "line": null }]
    }"#;

    #[test]
    fn computed_is_written_only_when_probed() {
        let mut item: Item = serde_json::from_str(ITEM).unwrap();
        assert!(item.computed.is_none() && item.fields[0].computed.is_none());
        let plain = serde_json::to_value(&item).unwrap();
        assert!(plain.get("computed").is_none());
        assert!(plain["fields"][0].get("computed").is_none());

        item.computed = Some(Computed {
            variants: vec![
                ComputedVariant {
                    expr: "node.Music.Toggle".into(),
                    ty: Some("(replicate: boolean?) -> boolean".into()),
                    signature: Some("Value.Toggle(replicate: boolean?): boolean".into()),
                    ..ComputedVariant::default()
                },
                ComputedVariant {
                    expr: "node.Coins.Toggle".into(),
                    missing: true,
                    ..ComputedVariant::default()
                },
            ],
            ..Computed::default()
        });
        item.fields[0].computed = Some(Computed {
            ty: Some("any".into()),
            any: true,
            expr: Some("node.Enabled".into()),
            ..Computed::default()
        });
        let probed = serde_json::to_value(&item).unwrap();
        assert_eq!(
            probed["computed"],
            json!({ "variants": [
                {
                    "expr": "node.Music.Toggle",
                    "ty": "(replicate: boolean?) -> boolean",
                    "signature": "Value.Toggle(replicate: boolean?): boolean"
                },
                { "expr": "node.Coins.Toggle", "missing": true }
            ] })
        );
        assert_eq!(
            probed["fields"][0]["computed"],
            json!({ "ty": "any", "any": true, "expr": "node.Enabled" })
        );

        let back: Item = serde_json::from_value(probed).unwrap();
        assert_eq!(back.computed, item.computed);
        assert_eq!(back.fields[0].computed, item.fields[0].computed);
    }

    #[test]
    fn doc_checks_are_written_only_when_made() {
        let mut computed = Computed {
            ty: Some("(options: { Force: boolean? }?) -> boolean".into()),
            expr: Some("Data.Server.Flush".into()),
            ..Computed::default()
        };
        assert!(serde_json::to_value(&computed).unwrap().get("check").is_none());
        computed.check = Some(DocCheck {
            verdict: Verdict::Imprecise,
            checked: Some("(opts: { Force: boolean? }?) -> boolean".into()),
            part: Some(TypePart::Param("opts".into())),
            names: vec![NameDiff {
                documented: "opts".into(),
                real: "options".into(),
                ..NameDiff::default()
            }],
            ..DocCheck::default()
        });
        let written = serde_json::to_value(&computed).unwrap();
        assert_eq!(
            written["check"],
            json!({
                "verdict": "imprecise",
                "checked": "(opts: { Force: boolean? }?) -> boolean",
                "part": { "param": "opts" },
                "names": [{ "documented": "opts", "real": "options" }]
            })
        );
        let back: Computed = serde_json::from_value(written).unwrap();
        assert_eq!(back, computed);
        assert_eq!(serde_json::to_value(TypePart::Return).unwrap(), json!("return"));
        assert_eq!(serde_json::to_value(Verdict::DocsWrong).unwrap(), json!("docs-wrong"));
        assert!(Verdict::Equivalent < Verdict::Imprecise && Verdict::DocsWrong < Verdict::Unrelated);
        assert!(Verdict::Unrelated.is_mismatch() && !Verdict::Unchecked.is_mismatch());
    }
}
