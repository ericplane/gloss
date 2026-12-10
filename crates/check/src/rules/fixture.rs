//! Hand-built models for the rule tests.

use std::collections::BTreeMap;

use gloss_doc::{CommentKind, RawComment};
use gloss_model::{
    Attrs, CodeParam, CodeSource, Declared, DocForm, DocSource, Field, Item, Kind, Link,
    PackageModel, Realm,
};

use crate::{Diagnostic, Rule};

/// The file every fixture item is declared and documented in.
pub(crate) const FILE: &str = "src/init.luau";

/// A package rooted at `Net` holding `items`, each listed in its parent's `members`.
pub(crate) fn package(items: impl IntoIterator<Item = ItemBuilder>) -> PackageModel {
    let mut model = PackageModel {
        name: "ericplane/net".into(),
        entry: FILE.into(),
        root: "Net".into(),
        ..PackageModel::default()
    };
    let items: Vec<Item> = items.into_iter().map(ItemBuilder::build).collect();
    let mut members: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for item in &items {
        if let Some(parent) = &item.parent {
            members
                .entry(parent.clone())
                .or_default()
                .push(item.id.clone());
        }
        if item.is_container() && item.parent.is_none() {
            model.containers.push(item.id.clone());
        }
    }
    for mut item in items {
        if let Some(list) = members.remove(&item.id) {
            item.members = list;
        }
        model.items.insert(item.id.clone(), item);
    }
    model
}

pub(crate) struct ItemBuilder {
    item: Item,
    code_line: Option<u32>,
    params: Vec<CodeParam>,
    returns: Option<String>,
    ty: Option<String>,
    generics: Vec<String>,
    public: bool,
    declaration: bool,
    referenced: bool,
}

/// An item of `kind` with the name and parent its ID implies, and no code or docs yet.
pub(crate) fn item(id: &str, kind: Kind) -> ItemBuilder {
    let path = id.strip_prefix("type ").unwrap_or(id);
    let (parent, name) = match path.rfind(['.', ':']) {
        Some(at) => (Some(path[..at].to_owned()), path[at + 1..].to_owned()),
        None => (None, path.to_owned()),
    };
    ItemBuilder {
        item: Item {
            id: id.into(),
            name,
            kind,
            parent,
            members: Vec::new(),
            declared: Declared::Code,
            public_path: None,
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
        code_line: None,
        params: Vec::new(),
        returns: None,
        ty: None,
        generics: Vec::new(),
        public: true,
        declaration: true,
        referenced: false,
    }
}

pub(crate) fn container(id: &str, kind: Kind) -> ItemBuilder {
    item(id, kind)
}

/// A function whose code parameters are `params`, each `name` or `name: type`.
pub(crate) fn function(id: &str, params: &[&str]) -> ItemBuilder {
    item(id, Kind::Function).params(params)
}

/// A method; declared with `:` unless its first parameter is an explicit `self`.
pub(crate) fn method(id: &str, params: &[&str]) -> ItemBuilder {
    item(id, Kind::Method).params(params)
}

impl ItemBuilder {
    /// Declares the item in code on `line`, reachable from the entry module.
    pub(crate) fn code(mut self, line: u32) -> Self {
        self.code_line = Some(line);
        self
    }

    pub(crate) fn params(mut self, params: &[&str]) -> Self {
        self.params = params
            .iter()
            .map(|param| match param.split_once(':') {
                Some((name, ty)) => CodeParam {
                    name: name.trim().into(),
                    ty: Some(ty.trim().into()),
                },
                None => CodeParam {
                    name: param.trim().into(),
                    ty: None,
                },
            })
            .collect();
        self
    }

    pub(crate) fn returns(mut self, returns: &str) -> Self {
        self.returns = Some(returns.into());
        self
    }

    /// The code's type: a value's annotation, or a type's body.
    pub(crate) fn ty(mut self, ty: &str) -> Self {
        self.ty = Some(ty.into());
        self
    }

    pub(crate) fn generics(mut self, generics: &[&str]) -> Self {
        self.generics = generics.iter().map(|g| (*g).into()).collect();
        self
    }

    /// Found only through the doc block above it.
    pub(crate) fn not_public(mut self) -> Self {
        self.public = false;
        self
    }

    /// A type the public API names but the entry module does not export.
    pub(crate) fn referenced(mut self) -> Self {
        self.referenced = true;
        self
    }

    /// The code is known but its declaration (and so its parameters) is not.
    pub(crate) fn no_declaration(mut self) -> Self {
        self.declaration = false;
        self
    }

    pub(crate) fn parent(mut self, parent: &str) -> Self {
        self.item.parent = Some(parent.into());
        self
    }

    pub(crate) fn private(mut self) -> Self {
        self.item.attrs.private = true;
        self
    }

    pub(crate) fn realm(mut self, realm: &[Realm]) -> Self {
        self.item.attrs.realm = realm.to_vec();
        self
    }

    /// A `--[=[` block opened on line `first`; body line `i` is file line `first + 1 + i`.
    pub(crate) fn doc(self, first: u32, body: &[&str]) -> Self {
        let mut text = String::from("\n");
        for line in body {
            if !line.is_empty() {
                text.push('\t');
                text.push_str(line);
            }
            text.push('\n');
        }
        let block = gloss_doc::parse(&RawComment {
            kind: CommentKind::Block { level: 1 },
            text: &text,
            first_line: first as usize,
        });
        self.set_doc(DocSource {
            file: FILE.into(),
            line: first,
            end_line: first + body.len() as u32 + 1,
            form: DocForm::Block,
            attached: true,
            block,
            signature: None,
            review: None,
            signature_line: None,
            review_line: None,
        })
    }

    /// A `---` comment attached to the declaration, starting on line `first`.
    pub(crate) fn triple_dash(self, first: u32, body: &[&str]) -> Self {
        let text: Vec<String> = body.iter().map(|line| format!(" {line}")).collect();
        let block = gloss_doc::parse(&RawComment {
            kind: CommentKind::TripleDash,
            text: &text.join("\n"),
            first_line: first as usize,
        });
        self.set_doc(DocSource {
            file: FILE.into(),
            line: first,
            end_line: first + body.len() as u32 - 1,
            form: DocForm::TripleDash,
            attached: true,
            block,
            signature: None,
            review: None,
            signature_line: None,
            review_line: None,
        })
    }

    fn set_doc(mut self, doc: DocSource) -> Self {
        let summary = doc.block.summary();
        if !summary.is_empty() {
            self.item.summary = Some(summary);
        }
        if !doc.block.description.is_empty() {
            self.item.description = Some(doc.block.description.clone());
        }
        self.item.doc = Some(doc);
        self
    }

    /// The doc comment is not directly above the declaration.
    pub(crate) fn detached(mut self) -> Self {
        if let Some(doc) = &mut self.item.doc {
            doc.attached = false;
        }
        self
    }

    /// A one-line `---` summary on `line`, next to the doc comment.
    pub(crate) fn summary_comment(mut self, line: u32, text: &str) -> Self {
        let block = gloss_doc::parse(&RawComment {
            kind: CommentKind::TripleDash,
            text: &format!(" {text}"),
            first_line: line as usize,
        });
        self.item.summary = Some(block.summary());
        self.item.summary_comment = Some(DocSource {
            file: FILE.into(),
            line,
            end_line: line,
            form: DocForm::TripleDash,
            attached: true,
            block,
            signature: None,
            review: None,
            signature_line: None,
            review_line: None,
        });
        self
    }

    /// A `--` note from line `first`, one line per entry of `lines`; it sets no summary.
    pub(crate) fn note(mut self, first: u32, lines: &[&str]) -> Self {
        self.item.note = Some(note_source(first, lines, DocForm::DoubleDash));
        self
    }

    /// A one-line `--[[ ]]` note on `line`.
    pub(crate) fn block_note(mut self, line: u32, text: &str) -> Self {
        self.item.note = Some(note_source(line, &[text], DocForm::Block));
        self
    }

    /// A field of the item's type, or an entry of its data table, declared on `line`.
    pub(crate) fn field(mut self, name: &str, line: u32, desc: Option<&str>) -> Self {
        self.item.fields.push(Field {
            name: name.into(),
            ty: None,
            desc: desc.map(Into::into),
            access: None,
            line: Some(line),
            note: None,
            computed: None,
        });
        self
    }

    /// Gives the last field a one-line `--` note on the line above it.
    pub(crate) fn field_note(mut self, text: &str) -> Self {
        if let Some(field) = self.item.fields.last_mut() {
            let line = field.line.unwrap_or(2).saturating_sub(1);
            field.note = Some(note_source(line, &[text], DocForm::DoubleDash));
        }
        self
    }

    pub(crate) fn description(mut self, text: &str) -> Self {
        self.item.description = Some(text.into());
        self
    }

    /// Declared by hand in docs only, by a block opened on line `first`.
    pub(crate) fn declared_in_docs(self, first: u32, body: &[&str]) -> Self {
        let mut built = self.doc(first, body);
        built.item.declared = Declared::Docs;
        built.code_line = None;
        if let Some(doc) = &mut built.item.doc {
            doc.attached = false;
        }
        built
    }

    /// A link in the item's prose; `target` is what the builder resolved it to.
    pub(crate) fn link(mut self, text: &str, target: Option<&str>, line: Option<u32>) -> Self {
        self.item.links.push(Link {
            text: text.into(),
            target: target.map(Into::into),
            line,
            file: None,
        });
        self
    }

    fn build(mut self) -> Item {
        if self.code_line.is_some() && self.public && !self.referenced {
            let path = self.item.id.strip_prefix("type ").unwrap_or(&self.item.id);
            self.item.public_path = Some(path.to_owned());
        }
        if let Some(line) = self.code_line {
            let is_method = self.item.kind == Kind::Method
                && self.params.first().is_none_or(|param| param.name != "self");
            self.item.code = Some(CodeSource {
                file: FILE.into(),
                line,
                end_line: line,
                public: self.public,
                declaration: self.declaration.then(|| self.declaration_text(is_method)),
                params: self.params,
                returns: self.returns,
                generics: self.generics,
                ty: self.ty,
                is_method,
            });
        }
        self.item
    }

    fn declaration_text(&self, is_method: bool) -> String {
        let id = &self.item.id;
        match self.item.kind {
            Kind::Function | Kind::Method | Kind::Callable => {
                let path = if is_method {
                    id.clone()
                } else {
                    id.replace(':', ".")
                };
                let params: Vec<String> = self
                    .params
                    .iter()
                    .map(|param| match &param.ty {
                        Some(ty) => format!("{}: {ty}", param.name),
                        None => param.name.clone(),
                    })
                    .collect();
                let returns = self
                    .returns
                    .as_ref()
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default();
                format!("function {path}({}){returns}", params.join(", "))
            }
            Kind::Type | Kind::TypeFunction => format!(
                "export type {} = {}",
                self.item.name,
                self.ty.as_deref().unwrap_or("any")
            ),
            Kind::Namespace | Kind::Class => format!("local {} = {{}}", self.item.name),
            Kind::Property => format!("{id} = nil"),
        }
    }
}

/// A plain comment on lines `first..` of [`FILE`]: `--` lines, or one `--[[ ]]` block.
fn note_source(first: u32, lines: &[&str], form: DocForm) -> DocSource {
    let (kind, text) = match form {
        DocForm::Block => (CommentKind::Block { level: 0 }, format!(" {} ", lines.join("\n"))),
        _ => {
            let lines: Vec<String> = lines.iter().map(|line| format!(" {line}")).collect();
            (CommentKind::DoubleDash, lines.join("\n"))
        }
    };
    let block = gloss_doc::parse(&RawComment {
        kind,
        text: &text,
        first_line: first as usize,
    });
    DocSource {
        file: FILE.into(),
        line: first,
        end_line: first + lines.len().max(1) as u32 - 1,
        form,
        attached: true,
        block,
        signature: None,
        review: None,
        signature_line: None,
        review_line: None,
    }
}

/// The findings of `rule`, one string each: `file:line message [symbol]`.
pub(crate) fn lines_of(diagnostics: &[Diagnostic], rule: Rule) -> Vec<String> {
    diagnostics
        .iter()
        .filter(|d| d.rule == rule)
        .map(|d| {
            format!(
                "{} {} [{}]",
                d.location(),
                d.message,
                d.symbol.as_deref().unwrap_or("")
            )
        })
        .collect()
}

/// The findings of `rule` in full.
pub(crate) fn only(diagnostics: Vec<Diagnostic>, rule: Rule) -> Vec<Diagnostic> {
    diagnostics.into_iter().filter(|d| d.rule == rule).collect()
}
