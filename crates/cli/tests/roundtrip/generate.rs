//! Seeded Luau library projects with Moonwave-style docs for `roundtrip.rs`, varying each
//! file's line endings, BOM, final newline and indentation, and the docs' form and content. A
//! *canonical* project writes doc blocks as `gloss inline` does, so eject then inline restore it.

use std::collections::BTreeMap;

/// A small deterministic PRNG (SplitMix64).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ 0x9E37_79B9_7F4A_7C15)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0..n`.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n.max(1) as u64) as usize
    }

    /// True `percent` times in 100.
    pub fn chance(&mut self, percent: u64) -> bool {
        self.next_u64() % 100 < percent
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// How a file is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub crlf: bool,
    pub bom: bool,
    pub final_newline: bool,
    /// One level of indentation.
    pub unit: &'static str,
}

impl Style {
    fn random(rng: &mut Rng) -> Style {
        Style {
            crlf: rng.chance(30),
            bom: rng.chance(15),
            final_newline: !rng.chance(15),
            unit: rng.pick(&["\t", "\t", "\t", "    ", "  "]),
        }
    }

    /// `lines` joined in this style.
    fn render(&self, lines: &[String]) -> Vec<u8> {
        let newline = if self.crlf { "\r\n" } else { "\n" };
        let mut text = String::new();
        if self.bom {
            text.push('\u{feff}');
        }
        text.push_str(&lines.join(newline));
        if self.final_newline {
            text.push_str(newline);
        }
        text.into_bytes()
    }
}

/// A generated project.
pub struct Project {
    pub seed: u64,
    /// Every file, by path relative to the project root with `/` separators.
    pub files: BTreeMap<String, Vec<u8>>,
    /// Doc blocks are written the way `gloss inline` writes them.
    pub canonical: bool,
    /// `[docs] mode = "split"`.
    pub split: bool,
    /// The project starts with a docs folder.
    pub docs_folder: bool,
}

const ROOTS: &[&str] = &["Lib", "Net", "Kit"];
const CLASSES: &[&str] = &["Widget", "Queue", "Timer"];
const FUNCTIONS: &[&str] =
    &["Start", "Stop", "Get", "Set", "Find", "Count", "Flush", "Load", "Save", "Connect", "Fire", "Wait", "Ping", "Spawn"];
const METHODS: &[&str] = &["Grow", "Push", "Pop", "Reset", "Size", "Destroy"];
const VALUES: &[(&str, &str, &str)] =
    &[("Version", "string", "\"1.2.0\""), ("MaxSize", "number", "64"), ("Enabled", "boolean", "true"), ("Prefix", "string", "\"gloss\"")];
const PARAMS: &[&str] = &["player", "value", "count", "name", "timeout", "callback", "key", "options", "force"];
const TYPES: &[&str] = &["number", "string", "boolean", "Player", "{ string }", "(number) -> ()", "number?", "any", "{ [string]: number }"];
const TYPE_NAMES: &[&str] = &["Options", "Config", "Entry", "Stats"];
const FIELDS: &[(&str, &str)] =
    &[("Timeout", "number"), ("Name", "string?"), ("Retries", "number"), ("Tags", "{ string }"), ("Enabled", "boolean")];
const GROUPS: &[&str] = &["Lifecycle", "Persistence", "Events"];
const WORDS: &[&str] = &[
    "the", "player", "data", "value", "waits", "for", "a", "server", "client", "signal", "fires", "when", "ready",
    "loads", "saves", "every", "each", "until", "first", "last", "connection", "list", "table", "count", "returns",
    "options", "queue", "timer", "widget", "keeps", "sends", "reads", "writes", "slowly", "now", "later", "again",
];

/// A parameter in code: its name and annotation.
#[derive(Clone)]
struct Param {
    name: String,
    ty: Option<String>,
}

#[derive(Clone)]
enum Shape {
    /// `function Owner.Name(...)`, `function Owner:Name(...)` or `Owner.Name = function(...)`.
    Function { params: Vec<Param>, returns: Vec<String>, method: bool, assigned: bool },
    /// `Owner.Name = value`.
    Value { ty: &'static str, value: &'static str },
    /// `export type Name = ...`: its fields if a table type, each maybe with a comment above it.
    Type {
        fields: Vec<(&'static str, &'static str)>,
        comments: Vec<Option<String>>,
        one_line: bool,
        alias: Option<&'static str>,
    },
}

/// A member of a container.
#[derive(Clone)]
struct Member {
    owner: String,
    name: String,
    shape: Shape,
    doc: Option<Doc>,
    /// Docs for this member live in the docs folder.
    entry: Option<Entry>,
}

impl Member {
    fn link(&self) -> String {
        match &self.shape {
            Shape::Function { method: true, .. } => format!("{}:{}", self.owner, self.name),
            _ => format!("{}.{}", self.owner, self.name),
        }
    }

    /// The declaration line `signature_block` gives for a function declared with `function`.
    fn declaration(&self) -> Option<String> {
        let Shape::Function { params, returns, method, assigned: false } = &self.shape else { return None };
        let sep = if *method { ":" } else { "." };
        Some(format!("function {}{sep}{}({}){}", self.owner, self.name, params_text(params), returns_text(returns)))
    }
}

/// The comment forms a doc can take.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Form {
    /// `--[=[ ]=]`.
    Block,
    /// A group of `---` lines.
    Dashes,
    /// One `-- text` line: a note, not docs.
    Note,
    /// `--[[ text ]]`: a note, not docs.
    LongNote,
}

/// One doc comment.
#[derive(Clone)]
struct Doc {
    form: Form,
    /// Placement tags and an only `@tag`, which a canonical block puts first.
    header: Vec<String>,
    /// Description lines; `""` is a blank line.
    description: Vec<String>,
    /// Every other tag line.
    tags: Vec<String>,
    tags_first: bool,
    /// The one-line summary under a block: `-- text` (`--- text` in a canonical project).
    hover: Option<String>,
    /// How a non-canonical block bends the layout.
    quirk: Quirk,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Quirk {
    None,
    /// Header tags after the description.
    HeaderLast,
    /// No blank line between the description and the tags.
    Tight,
    /// Two levels of indentation inside the block.
    DeepIndent,
    /// No indentation inside the block.
    Flush,
    /// `--[==[ ]==]`.
    LevelTwo,
    /// Blank lines inside the block keep the indentation.
    IndentedBlanks,
}

/// A docs-folder entry.
#[derive(Clone)]
struct Entry {
    group: Option<String>,
    /// The body lines (description and tags); empty for a stub.
    body: Vec<String>,
    signature: Option<String>,
}

struct Gen {
    rng: Rng,
    canonical: bool,
    /// Symbols a link may name (no `@ignore`d items).
    linkable: Vec<String>,
}

pub fn project(seed: u64) -> Project {
    let mut rng = Rng::new(seed);
    let canonical = rng.chance(40);
    let split = rng.chance(30);
    let root = (*rng.pick(ROOTS)).to_owned();
    let mut g = Gen { rng, canonical, linkable: vec![root.clone()] };

    let class_kind = g.rng.below(3); // 0: none, 1: in the entry module, 2: a module of its own
    let class = (*g.rng.pick(CLASSES)).to_owned();
    let types_module = g.rng.chance(35);

    let mut members: Vec<Member> = Vec::new();
    let mut used: Vec<String> = Vec::new();
    for _ in 0..1 + g.rng.below(4) {
        let name = (*g.rng.pick(FUNCTIONS)).to_owned();
        if used.contains(&name) {
            continue;
        }
        used.push(name.clone());
        let shape = g.function_shape(false);
        members.push(Member { owner: root.clone(), name, shape, doc: None, entry: None });
    }
    if g.rng.chance(40) {
        let (name, ty, value) = *g.rng.pick(VALUES);
        members.push(Member { owner: root.clone(), name: name.into(), shape: Shape::Value { ty, value }, doc: None, entry: None });
    }
    let mut types: Vec<Member> = Vec::new();
    for _ in 0..g.rng.below(3) {
        let name = (*g.rng.pick(TYPE_NAMES)).to_owned();
        if types.iter().any(|t| t.name == name) {
            continue;
        }
        let shape = g.type_shape();
        types.push(Member { owner: root.clone(), name, shape, doc: None, entry: None });
    }
    let mut methods: Vec<Member> = Vec::new();
    if class_kind > 0 {
        let params = vec![Param { name: "size".into(), ty: Some("number".into()) }];
        let constructor = Shape::Function { params, returns: vec![class.clone()], method: false, assigned: false };
        methods.push(Member { owner: class.clone(), name: "new".into(), shape: constructor, doc: None, entry: None });
        let mut names: Vec<&str> = Vec::new();
        for _ in 0..1 + g.rng.below(3) {
            let name = *g.rng.pick(METHODS);
            if names.contains(&name) {
                continue;
            }
            names.push(name);
            let shape = g.function_shape(true);
            methods.push(Member { owner: class.clone(), name: name.into(), shape, doc: None, entry: None });
        }
    }

    // `@ignore` takes an item out of the model, so links never name one.
    let ignored: Vec<usize> = (0..members.len()).filter(|_| g.rng.chance(4)).collect();
    for (index, member) in members.iter().enumerate() {
        if !ignored.contains(&index) && matches!(member.shape, Shape::Function { .. }) {
            g.linkable.push(member.link());
        }
    }
    if class_kind > 0 {
        g.linkable.push(class.clone());
        g.linkable.extend(methods.iter().map(Member::link));
    }

    let docs_folder = split && g.rng.chance(60);
    let root_doc = g.container_doc(&root, false);
    let class_doc = g.container_doc(&class, true);
    for (index, member) in members.iter_mut().enumerate() {
        member.doc = g.member_doc(member, ignored.contains(&index));
    }
    for member in types.iter_mut().chain(methods.iter_mut()) {
        member.doc = g.member_doc(member, false);
    }
    if docs_folder {
        for member in members.iter_mut().chain(methods.iter_mut()) {
            let summary_only = member.doc.as_ref().is_none_or(|doc| doc.form != Form::Block && doc.is_summary());
            if summary_only && g.rng.chance(60) {
                member.entry = Some(g.entry(member));
            }
        }
    }

    let mut files = BTreeMap::new();
    files.insert("default.project.json".to_owned(), format!("{{\"name\": \"{root}\", \"tree\": {{\"$path\": \"src\"}}}}\n").into_bytes());
    let config = g.config(split);
    if !config.is_empty() {
        files.insert("gloss.toml".to_owned(), config.into_bytes());
    }

    let init_style = Style::random(&mut g.rng);
    let mut lines: Vec<String> = Vec::new();
    if g.rng.chance(20) {
        lines.push("--!strict".into());
    }
    if types_module {
        lines.push("local Types = require(script.Types)".into());
    }
    if class_kind == 2 {
        lines.push(format!("local {class} = require(script.{class})"));
    }
    if lines.last().is_some_and(|line| !line.is_empty()) {
        lines.push(String::new());
    }
    g.emit_doc(&mut lines, root_doc.as_ref(), "", init_style.unit);
    lines.push(format!("local {root} = {{}}"));
    lines.push(String::new());
    if class_kind == 1 {
        g.emit_class(&mut lines, &class, class_doc.as_ref(), &methods, init_style.unit);
    }
    let mut type_lines = Vec::new();
    for member in &types {
        g.emit_type(&mut type_lines, member, types_module, init_style.unit);
    }
    if types_module {
        // The types live in `Types`; canonical docs sit on the definitions (see `emit_type`).
        let types_style = Style::random(&mut g.rng);
        let mut module = Vec::new();
        for member in &types {
            let Shape::Type { fields, comments, one_line, alias } = &member.shape else { continue };
            if canonical {
                g.emit_doc(&mut module, member.doc.as_ref(), "", types_style.unit);
            }
            module.extend(type_declaration(&member.name, fields, comments, *one_line, *alias, types_style.unit));
            module.push(String::new());
        }
        if canonical {
            // An indented line: in a file with none, `inline` indents a block with a tab.
            module.extend(["return {".to_owned(), format!("{}version = 1,", types_style.unit), "}".to_owned()]);
        } else {
            module.push("return {}".into());
        }
        files.insert("src/Types.luau".to_owned(), types_style.render(&module));
    }
    lines.extend(type_lines);
    for member in &members {
        g.emit_member(&mut lines, member, init_style.unit);
    }
    if class_kind > 0 {
        lines.push(format!("{root}.{class} = {class}"));
        if class_kind == 2 {
            lines.push(format!("export type {class} = {class}.{class}"));
        }
        lines.push(String::new());
    }
    if g.rng.chance(15) {
        // A doc comment placed by its tags, for an item with no code.
        let name = "Ghost";
        let mut doc = Doc::block(vec![format!("@within {root}"), format!("@function {name}")]);
        doc.description = vec![g.sentence()];
        g.emit_doc(&mut lines, Some(&doc), "", init_style.unit);
        lines.push(String::new());
    }
    lines.push(format!("return {root}"));
    files.insert("src/init.luau".to_owned(), init_style.render(&lines));

    if class_kind == 2 {
        let style = Style::random(&mut g.rng);
        let mut module = Vec::new();
        g.emit_class(&mut module, &class, class_doc.as_ref(), &methods, style.unit);
        module.push(format!("return {class}"));
        files.insert(format!("src/{class}.luau"), style.render(&module));
    }

    if docs_folder {
        for (container, list, doc) in [(&root, &members, &root_doc), (&class, &methods, &class_doc)] {
            let entries: Vec<&Member> = list.iter().filter(|m| m.entry.is_some()).collect();
            if entries.is_empty() {
                continue;
            }
            let style = Style { unit: "\t", ..Style::random(&mut g.rng) };
            let mut md = vec![format!("# `{container}`"), String::new()];
            // Prose here is the container's description, so its code doc may only be a summary.
            let room = doc.as_ref().is_none_or(|doc| doc.form != Form::Block && doc.is_summary());
            if room && g.rng.chance(50) {
                md.push(g.sentence());
                md.push(String::new());
            }
            let mut group: Option<&str> = None;
            for member in entries {
                let entry = member.entry.as_ref().expect("filtered");
                if entry.group.as_deref() != group {
                    md.push(format!("## {}", entry.group.as_deref().unwrap_or("Unsorted")));
                    md.push(String::new());
                    group = entry.group.as_deref();
                }
                md.push(format!("### `{}`", member.link().replace(':', ".")));
                match &entry.signature {
                    Some(signature) => {
                        md.push("```luau signature".into());
                        md.push(signature.clone());
                        md.push("```".into());
                    }
                    None if !entry.body.is_empty() => md.push(String::new()),
                    None => {}
                }
                md.extend(entry.body.iter().cloned());
                md.push(String::new());
            }
            md.pop();
            files.insert(format!("docs/api/{container}.md"), style.render(&md));
        }
    }

    Project { seed, files, canonical, split, docs_folder }
}

fn params_text(params: &[Param]) -> String {
    params
        .iter()
        .map(|p| match &p.ty {
            Some(ty) if p.name == "..." => format!("...: {ty}"),
            Some(ty) => format!("{}: {ty}", p.name),
            None => p.name.clone(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn returns_text(returns: &[String]) -> String {
    match returns {
        [] => String::new(),
        [one] => format!(": {one}"),
        many => format!(": ({})", many.join(", ")),
    }
}

/// `export type Name = ...` at the top level of a file.
fn type_declaration(
    name: &str,
    fields: &[(&str, &str)],
    comments: &[Option<String>],
    one_line: bool,
    alias: Option<&str>,
    unit: &str,
) -> Vec<String> {
    if let Some(alias) = alias {
        return vec![format!("export type {name} = {alias}")];
    }
    if one_line {
        let inner: Vec<String> = fields.iter().map(|(field, ty)| format!("{field}: {ty}")).collect();
        return vec![format!("export type {name} = {{ {} }}", inner.join(", "))];
    }
    let mut out = vec![format!("export type {name} = {{")];
    for (index, (field, ty)) in fields.iter().enumerate() {
        if let Some(Some(comment)) = comments.get(index) {
            out.push(format!("{unit}{comment}"));
        }
        out.push(format!("{unit}{field}: {ty},"));
    }
    out.push("}".into());
    out
}

impl Doc {
    fn block(header: Vec<String>) -> Doc {
        Doc {
            form: Form::Block,
            header,
            description: Vec::new(),
            tags: Vec::new(),
            tags_first: false,
            hover: None,
            quirk: Quirk::None,
        }
    }

    /// At most one line of prose and placement tags (not `@tag`): what `eject` leaves alone.
    fn is_summary(&self) -> bool {
        self.description.iter().filter(|line| !line.trim().is_empty()).count() <= 1
            && self.tags.is_empty()
            && !self.header.iter().any(|tag| tag.starts_with("@tag "))
    }

    /// The lines between the comment's delimiters (blank ones `""`), in canonical order.
    fn body(&self) -> Vec<String> {
        let mut lines = self.header.clone();
        let (first, second) = if self.tags_first { (&self.tags, &self.description) } else { (&self.description, &self.tags) };
        let mut body: Vec<String> = first.clone();
        if !first.is_empty() && !second.is_empty() {
            body.push(String::new());
        }
        body.extend(second.iter().cloned());
        if !lines.is_empty() && body.first().is_some_and(|line| !line.starts_with('@')) {
            lines.push(String::new());
        }
        lines.extend(body);
        lines
    }

    /// The lines in this doc's quirky order, for a non-canonical block or group.
    fn quirky_body(&self) -> Vec<String> {
        match self.quirk {
            Quirk::HeaderLast if !self.header.is_empty() => {
                let mut lines = self.description.clone();
                if !lines.is_empty() {
                    lines.push(String::new());
                }
                lines.extend(self.tags.iter().cloned());
                lines.extend(self.header.iter().cloned());
                lines
            }
            Quirk::Tight => {
                let mut lines = self.header.clone();
                lines.extend(self.description.iter().cloned());
                lines.extend(self.tags.iter().cloned());
                lines
            }
            _ => self.body(),
        }
    }
}

impl Gen {
    fn word(&mut self) -> &'static str {
        self.rng.pick(WORDS)
    }

    /// A sentence of a few words, maybe with a code span or a link.
    fn sentence(&mut self) -> String {
        let count = 3 + self.rng.below(6);
        let mut words: Vec<String> = (0..count).map(|_| self.word().to_owned()).collect();
        if self.rng.chance(15) {
            let at = 1 + self.rng.below(words.len() - 1);
            let link = self.rng.pick(&self.linkable).clone();
            words.insert(at, format!("[{link}]"));
        } else if self.rng.chance(15) {
            let at = 1 + self.rng.below(words.len() - 1);
            words.insert(at, format!("`{}`", self.word()));
        }
        let mut text = words.join(" ");
        if let Some(first) = text.get(..1) {
            text = format!("{}{}", first.to_uppercase(), &text[1..]);
        }
        text.push('.');
        text
    }

    /// A paragraph: one to three sentences, on one line or broken over two.
    fn paragraph(&mut self) -> Vec<String> {
        let sentences: Vec<String> = (0..1 + self.rng.below(3)).map(|_| self.sentence()).collect();
        if sentences.len() > 1 && self.rng.chance(30) {
            let half = sentences.len() / 2;
            return vec![sentences[..half].join(" "), sentences[half..].join(" ")];
        }
        vec![sentences.join(" ")]
    }

    /// A long first paragraph: more than three lines once wrapped to 100 columns.
    fn long_paragraph(&mut self) -> Vec<String> {
        let sentences: Vec<String> = (0..12).map(|_| self.sentence()).collect();
        vec![sentences.join(" ")]
    }

    /// A description: a summary paragraph, then maybe more paragraphs and a code fence.
    fn description(&mut self, unit: &str) -> Vec<String> {
        let mut lines = if !self.canonical && self.rng.chance(4) { self.long_paragraph() } else { self.paragraph() };
        for _ in 0..self.rng.below(3) {
            lines.push(String::new());
            if self.rng.chance(25) {
                let link = self.rng.pick(&self.linkable).clone();
                lines.push("```lua".into());
                lines.push(format!("local result = {}", link.replace(':', ".")));
                if self.rng.chance(50) {
                    lines.push("if result then".into());
                    lines.push(format!("{unit}print(result)"));
                    lines.push("end".into());
                }
                lines.push("```".into());
            } else if self.rng.chance(15) {
                lines.push(format!("- {}", self.sentence()));
                lines.push(format!("- {}", self.sentence()));
            } else {
                lines.extend(self.paragraph());
            }
        }
        lines
    }

    fn function_shape(&mut self, method: bool) -> Shape {
        let mut params: Vec<Param> = Vec::new();
        for _ in 0..self.rng.below(4) {
            let name = (*self.rng.pick(PARAMS)).to_owned();
            if params.iter().any(|p| p.name == name) {
                continue;
            }
            let ty = (!self.rng.chance(15)).then(|| (*self.rng.pick(TYPES)).to_owned());
            params.push(Param { name, ty });
        }
        if self.rng.chance(8) {
            params.push(Param { name: "...".into(), ty: Some((*self.rng.pick(&["any", "number", "string"])).to_owned()) });
        }
        let returns: Vec<String> = match self.rng.below(5) {
            0 | 1 => Vec::new(),
            2 | 3 => vec![(*self.rng.pick(TYPES)).to_owned()],
            _ => vec![(*self.rng.pick(TYPES)).to_owned(), (*self.rng.pick(TYPES)).to_owned()],
        };
        // A one-element return of a function type needs parentheses to read back.
        let returns = returns
            .into_iter()
            .map(|ty| if ty.contains("->") { format!("({ty})") } else { ty })
            .collect();
        let assigned = !method && self.rng.chance(20);
        Shape::Function { params, returns, method, assigned }
    }

    fn type_shape(&mut self) -> Shape {
        if self.rng.chance(20) {
            let alias = *self.rng.pick(&["string", "number", "(player: Player, value: number) -> ()", "\"A\" | \"B\""]);
            return Shape::Type { fields: Vec::new(), comments: Vec::new(), one_line: true, alias: Some(alias) };
        }
        let mut fields: Vec<(&'static str, &'static str)> = Vec::new();
        for _ in 0..1 + self.rng.below(3) {
            let field = *self.rng.pick(FIELDS);
            if !fields.iter().any(|(name, _)| *name == field.0) {
                fields.push(field);
            }
        }
        let comments = fields
            .iter()
            .map(|_| match self.rng.below(100) {
                0..20 => Some(format!("--- {}", self.sentence())),
                20..28 => Some(format!("-- {}", self.sentence())),
                _ => None,
            })
            .collect();
        Shape::Type { fields, comments, one_line: self.rng.chance(25), alias: None }
    }

    fn config(&mut self, split: bool) -> String {
        let mut out = String::new();
        let field_line = self.rng.chance(30);
        let redundant = self.rng.chance(20);
        if field_line || redundant {
            out.push_str("[check]\n");
            if field_line {
                out.push_str("field-line = \"warn\"\n");
            }
            if redundant {
                out.push_str("redundant-tag = \"warn\"\n");
            }
        }
        if split {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str("[docs]\nmode = \"split\"\n");
        } else if self.rng.chance(20) {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str("[docs]\nmode = \"inline\"\n");
        }
        out
    }

    /// The doc of the root or of a class.
    fn container_doc(&mut self, name: &str, class: bool) -> Option<Doc> {
        if self.rng.chance(20) {
            return None;
        }
        let mut header = Vec::new();
        if class || self.rng.chance(60) {
            header.push(format!("@class {name}"));
        }
        let mut doc = Doc::block(header);
        doc.description = if self.rng.chance(30) { vec![self.sentence()] } else { self.description("\t") };
        if self.rng.chance(15) {
            doc.tags.push(format!("@since {}.{}", 1 + self.rng.below(3), self.rng.below(10)));
        }
        if !self.canonical && self.rng.chance(20) {
            doc.form = Form::Dashes;
        }
        self.quirk(&mut doc);
        Some(doc)
    }

    fn quirk(&mut self, doc: &mut Doc) {
        if self.canonical || !self.rng.chance(35) {
            return;
        }
        doc.quirk = *self.rng.pick(&[
            Quirk::HeaderLast,
            Quirk::Tight,
            Quirk::DeepIndent,
            Quirk::Flush,
            Quirk::LevelTwo,
            Quirk::IndentedBlanks,
        ]);
    }

    /// The doc of a member, or none.
    fn member_doc(&mut self, member: &Member, ignore: bool) -> Option<Doc> {
        let roll = self.rng.below(100);
        if roll < 12 && !ignore {
            return None;
        }
        if roll < 20 && !ignore {
            // A note for maintainers: never docs.
            let form = if self.rng.chance(70) { Form::Note } else { Form::LongNote };
            return Some(Doc { form, description: vec![self.sentence()], ..Doc::block(Vec::new()) });
        }
        if roll < 32 && !ignore {
            let mut doc = Doc { form: Form::Dashes, description: vec![self.sentence()], ..Doc::block(Vec::new()) };
            if self.rng.chance(30) {
                doc.header = self.placement(member);
            }
            return Some(doc);
        }

        let mut doc = Doc::block(Vec::new());
        if !self.canonical && self.rng.chance(25) {
            doc.form = Form::Dashes;
        }
        if self.rng.chance(35) {
            doc.header = self.placement(member);
        }
        let grouped = self.rng.chance(25);
        if grouped {
            let group = (*self.rng.pick(GROUPS)).to_owned();
            doc.header.push(format!("@tag {group}"));
        }
        if !self.rng.chance(8) {
            doc.description = self.description("\t");
        }
        let mut tags = Vec::new();
        match &member.shape {
            Shape::Function { params, returns, .. } => {
                for param in params {
                    if self.rng.chance(40) {
                        continue;
                    }
                    if let Some(tag) = self.param_tag(param) {
                        tags.push(tag);
                    }
                }
                tags.extend(self.return_tags(returns));
                if self.rng.chance(15) {
                    tags.push("@yields".into());
                }
                if self.rng.chance(10) {
                    tags.push(format!("@error \"{}\" -- {}", self.rng.pick(&["NotFound", "Timeout"]), self.sentence()));
                }
            }
            Shape::Value { .. } => {
                if self.rng.chance(30) {
                    tags.push("@readonly".into());
                }
            }
            Shape::Type { fields, alias: None, .. } => {
                if self.rng.chance(50) {
                    doc.header.retain(|tag| !tag.starts_with("@type"));
                    doc.header.insert(0, format!("@interface {}", member.name));
                    for (field, ty) in fields {
                        if self.rng.chance(70) {
                            let desc = if self.rng.chance(85) { format!(" -- {}", self.sentence()) } else { String::new() };
                            tags.push(format!(".{field} {ty}{desc}"));
                        }
                    }
                }
            }
            Shape::Type { .. } => {}
        }
        if self.rng.chance(10) {
            tags.push(format!("@since {}.{}", 1 + self.rng.below(3), self.rng.below(10)));
        }
        if self.rng.chance(8) {
            let link = self.rng.pick(&self.linkable).clone();
            tags.push(format!("@deprecated 2.0 -- Use [{link}] instead."));
        }
        if self.rng.chance(6) {
            tags.push("@private".into());
        }
        if self.rng.chance(5) {
            tags.push(format!("@tag {}", self.rng.pick(GROUPS)));
        }
        if self.rng.chance(5) {
            tags.push((*self.rng.pick(&["@server", "@client"])).to_owned());
        }
        if ignore {
            tags.push("@ignore".into());
        }
        if !self.canonical {
            // Moved freely; in a canonical block an only `@tag` heads it.
            let moved: Vec<String> = doc.header.iter().filter(|tag| tag.starts_with("@tag ")).cloned().collect();
            if !moved.is_empty() && self.rng.chance(40) {
                doc.header.retain(|tag| !tag.starts_with("@tag "));
                tags.extend(moved);
            }
        } else if tags.iter().any(|tag| tag.starts_with("@tag ")) && doc.header.iter().any(|tag| tag.starts_with("@tag ")) {
            // Two `@tag`s stay in the body, the first where it was.
            let first: Vec<String> = doc.header.iter().filter(|tag| tag.starts_with("@tag ")).cloned().collect();
            doc.header.retain(|tag| !tag.starts_with("@tag "));
            for tag in first.into_iter().rev() {
                tags.insert(0, tag);
            }
        } else if let Some(at) = tags.iter().position(|tag| tag.starts_with("@tag ")) {
            // An only `@tag` becomes the entry's group, and `inline` writes it in the header.
            let tag = tags.remove(at);
            doc.header.push(tag);
        }
        if self.canonical
            && let Some(at) = doc.header.iter().position(|tag| tag.starts_with("@prop "))
        {
            // The code gives no type, so the `@prop` stays and `inline` writes it among the tags.
            let prop = doc.header.remove(at);
            tags.insert(0, prop);
        }
        doc.tags = tags;
        doc.tags_first = !doc.tags.is_empty() && self.rng.chance(25);
        if doc.description.is_empty() && doc.tags.is_empty() && doc.header.is_empty() {
            doc.description = vec![self.sentence()];
        }
        if doc.form == Form::Block && !doc.is_summary() && !doc.description.is_empty() && self.rng.chance(20) {
            let hover = self.sentence();
            if doc.description.first() != Some(&hover) {
                doc.hover = Some(hover);
            }
        }
        self.quirk(&mut doc);
        Some(doc)
    }

    /// The placement tags a doc may carry at its code, as written.
    fn placement(&mut self, member: &Member) -> Vec<String> {
        let mut out = Vec::new();
        let within = self.rng.chance(70);
        if within && !matches!(member.shape, Shape::Type { .. }) {
            out.push(format!("@within {}", member.owner));
        }
        match &member.shape {
            Shape::Function { method: true, .. } if self.rng.chance(60) => out.push(format!("@method {}", member.name)),
            Shape::Function { method: false, .. } if self.rng.chance(60) => out.push(format!("@function {}", member.name)),
            Shape::Value { ty, .. } if self.rng.chance(60) => out.push(format!("@prop {} {ty}", member.name)),
            Shape::Type { fields, alias, .. } if self.rng.chance(50) && alias.is_some() == fields.is_empty() => {
                if let Some(alias) = alias {
                    out.push(format!("@type {} {alias}", member.name));
                }
            }
            _ => {}
        }
        out
    }

    /// A `@param` line; a canonical one never restates the code's type, which `eject` drops.
    fn param_tag(&mut self, param: &Param) -> Option<String> {
        let desc = self.rng.chance(70).then(|| self.sentence());
        let name = if param.name == "..." { "...".to_owned() } else { param.name.clone() };
        let ty = match &param.ty {
            None => Some((*self.rng.pick(TYPES)).to_owned()),
            Some(code) if self.canonical => {
                // With no description, the tag would only restate the code.
                desc.as_ref()?;
                // Filling in an `any` is not restating it.
                (code == "any" && self.rng.chance(50)).then(|| "Player".to_owned())
            }
            Some(code) => match self.rng.below(4) {
                0 => None,
                1 => Some((*self.rng.pick(TYPES)).to_owned()),
                _ => Some(code.clone()),
            },
        };
        let mut line = format!("@param {name}");
        if let Some(ty) = ty {
            line.push(' ');
            line.push_str(&ty);
        }
        if let Some(desc) = desc {
            line.push_str(" -- ");
            line.push_str(&desc);
        }
        Some(line)
    }

    /// `@return` lines for a function returning `returns`.
    fn return_tags(&mut self, returns: &[String]) -> Vec<String> {
        if !self.rng.chance(60) {
            return Vec::new();
        }
        let mut out = Vec::new();
        if returns.is_empty() {
            // The code says nothing, so the doc's type is news.
            if self.rng.chance(50) {
                let ty = *self.rng.pick(TYPES);
                let desc = if self.rng.chance(50) { format!(" -- {}", self.sentence()) } else { String::new() };
                out.push(format!("@return {ty}{desc}"));
            }
            return out;
        }
        for ty in returns {
            let desc = self.rng.chance(60).then(|| self.sentence());
            match desc {
                Some(desc) => out.push(format!("@return {ty} -- {desc}")),
                None if !self.canonical => out.push(format!("@return {ty}")),
                None => return Vec::new(),
            }
        }
        out
    }

    fn entry(&mut self, member: &Member) -> Entry {
        let mut entry = Entry { group: None, body: Vec::new(), signature: None };
        if self.rng.chance(70) {
            entry.signature = member.declaration();
            if entry.signature.is_some() && self.rng.chance(15) {
                // Out of date: `sync` marks it for review, and `inline` leaves it.
                entry.signature = Some(format!("function {}.Old()", member.owner));
            }
        }
        if self.rng.chance(25) {
            return entry;
        }
        if self.rng.chance(30) {
            entry.group = Some((*self.rng.pick(GROUPS)).to_owned());
        }
        entry.body = self.description("\t");
        // Only a function yields.
        if matches!(member.shape, Shape::Function { .. }) && self.rng.chance(30) {
            entry.body.push(String::new());
            entry.body.push("@yields".into());
        }
        entry
    }

    /// Writes `doc` (if any) at `indent`.
    fn emit_doc(&mut self, lines: &mut Vec<String>, doc: Option<&Doc>, indent: &str, unit: &str) {
        let Some(doc) = doc else { return };
        match doc.form {
            Form::Note => {
                for line in &doc.description {
                    lines.push(format!("{indent}-- {line}"));
                }
            }
            Form::LongNote => {
                let text = doc.description.join(" ");
                if self.rng.chance(50) {
                    lines.push(format!("{indent}--[[ {text} ]]"));
                } else {
                    lines.push(format!("{indent}--[["));
                    lines.push(format!("{indent}{unit}{text}"));
                    lines.push(format!("{indent}]]"));
                }
            }
            Form::Dashes => {
                let body = if self.canonical { doc.body() } else { doc.quirky_body() };
                for line in body {
                    if line.is_empty() {
                        lines.push(format!("{indent}---"));
                    } else {
                        lines.push(format!("{indent}--- {}", line.replace('\t', unit)));
                    }
                }
            }
            Form::Block => {
                let (open, close) = if doc.quirk == Quirk::LevelTwo { ("--[==[", "]==]") } else { ("--[=[", "]=]") };
                let inner = match doc.quirk {
                    Quirk::DeepIndent => format!("{indent}{unit}{unit}"),
                    Quirk::Flush => indent.to_owned(),
                    _ => format!("{indent}{unit}"),
                };
                let body = if self.canonical { doc.body() } else { doc.quirky_body() };
                lines.push(format!("{indent}{open}"));
                for line in body {
                    if line.is_empty() {
                        lines.push(if doc.quirk == Quirk::IndentedBlanks { inner.clone() } else { String::new() });
                    } else {
                        lines.push(format!("{inner}{}", line.replace('\t', unit)));
                    }
                }
                lines.push(format!("{indent}{close}"));
                if let Some(hover) = &doc.hover {
                    let dashes = if self.canonical { "---" } else { "--" };
                    lines.push(format!("{indent}{dashes} {hover}"));
                }
            }
        }
    }

    fn emit_member(&mut self, lines: &mut Vec<String>, member: &Member, unit: &str) {
        self.emit_doc(lines, member.doc.as_ref(), "", unit);
        match &member.shape {
            Shape::Function { params, returns, method, assigned } => {
                let sep = if *method { ":" } else { "." };
                let (owner, name) = (&member.owner, &member.name);
                let head = if *assigned {
                    format!("{owner}.{name} = function({}){}", params_text(params), returns_text(returns))
                } else {
                    format!("function {owner}{sep}{name}({}){}", params_text(params), returns_text(returns))
                };
                lines.push(head);
                if !returns.is_empty() {
                    let values = vec!["nil :: any"; returns.len()].join(", ");
                    lines.push(format!("{unit}return {values}"));
                } else if self.canonical || self.rng.chance(50) {
                    // Canonical files keep an indented line for `inline` to indent by.
                    lines.push(format!("{unit}local _ = {}", self.rng.below(10)));
                }
                lines.push("end".into());
            }
            Shape::Value { value, .. } => lines.push(format!("{}.{} = {value}", member.owner, member.name)),
            Shape::Type { .. } => unreachable!("types are written by emit_type"),
        }
        lines.push(String::new());
    }

    /// A type in the entry module: its declaration, or an export of the `Types` one. A canonical
    /// doc stays on the `Types` definition, where `inline` puts docs back.
    fn emit_type(&mut self, lines: &mut Vec<String>, member: &Member, from_types: bool, unit: &str) {
        let Shape::Type { fields, comments, one_line, alias } = &member.shape else { return };
        if !(from_types && self.canonical) {
            self.emit_doc(lines, member.doc.as_ref(), "", unit);
        }
        if from_types {
            lines.push(format!("export type {} = Types.{}", member.name, member.name));
        } else {
            lines.extend(type_declaration(&member.name, fields, comments, *one_line, *alias, unit));
        }
        lines.push(String::new());
    }

    fn emit_class(&mut self, lines: &mut Vec<String>, class: &str, doc: Option<&Doc>, methods: &[Member], unit: &str) {
        self.emit_doc(lines, doc, "", unit);
        lines.push(format!("local {class} = {{}}"));
        lines.push(format!("{class}.__index = {class}"));
        lines.push(String::new());
        lines.push(format!("export type {class} = typeof(setmetatable({{}} :: {{ Size: number }}, {class}))"));
        lines.push(String::new());
        for method in methods {
            self.emit_doc(lines, method.doc.as_ref(), "", unit);
            let Shape::Function { params, returns, method: is_method, .. } = &method.shape else { continue };
            let sep = if *is_method { ":" } else { "." };
            lines.push(format!("function {class}{sep}{}({}){}", method.name, params_text(params), returns_text(returns)));
            if method.name == "new" {
                lines.push(format!("{unit}local self = setmetatable({{ Size = size }}, {class})"));
                lines.push(format!("{unit}return self"));
            } else if !returns.is_empty() {
                let values = vec!["nil :: any"; returns.len()].join(", ");
                lines.push(format!("{unit}return {values}"));
            }
            lines.push("end".into());
            lines.push(String::new());
        }
    }
}
