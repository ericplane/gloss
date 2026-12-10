//! Declarations as written: finding the function a reference or comment
//! points at, filling [`CodeSource`], and building the display
//! [`Signature`].

use std::collections::BTreeMap;

use gloss_doc::DocBlock;
use gloss_resolve::{DeclRef, FieldRef};
use gloss_syntax::{
    CallbackType, DeclKind, FileSyntax, FunctionSig, Owner, TypeAliasDecl, TypeField, TypeFieldKey, Value,
};

use super::comments::{decl_value, table_field};
use crate::types::{fills_any, fills_in, without_value_name};
use crate::{CodeParam, CodeSource, Kind, Param, Return, Signature};

/// A function declaration or function value, with what [`CodeSource`] needs.
pub(super) struct FnView<'a> {
    pub sig: &'a FunctionSig,
    /// The function's own name (`Connect` for `function Signal.Connect`).
    pub name: String,
    /// The declaration on one line.
    pub declaration: String,
    pub is_method: bool,
    pub attributes: &'a [String],
    pub line: u32,
    pub end_line: u32,
}

/// The function a reference points at: a `function` statement, or a variable or field holding one.
pub(super) fn fn_at_ref<'a>(file: &'a FileSyntax, r: &DeclRef) -> Option<FnView<'a>> {
    let decl_id = r.decl?;
    match &r.field {
        None => fn_at_decl(file, decl_id),
        Some(FieldRef::Table(path)) => {
            let value = decl_value(file, decl_id)?;
            let field = table_field(value, path)?;
            let name = match &field.key {
                gloss_syntax::FieldKey::Name(name) => name.clone(),
                _ => return None,
            };
            fn_value(file, &field.value, &name, field.line)
        }
        Some(FieldRef::Type(_)) => None,
    }
}

/// The function a comment gap sits above.
pub(super) fn fn_at_owner<'a>(file: &'a FileSyntax, owner: &Owner) -> Option<FnView<'a>> {
    match owner {
        Owner::Decl(id) => fn_at_decl(file, *id),
        Owner::TableField { decl, path } => {
            let value = decl_value(file, *decl)?;
            let field = table_field(value, path)?;
            let gloss_syntax::FieldKey::Name(name) = &field.key else { return None };
            fn_value(file, &field.value, name, field.line)
        }
        Owner::ReturnField { scope, ret, value, path } => {
            let value = file.scopes.get(*scope)?.returns.get(*ret)?.values.get(*value)?;
            let field = table_field(value, path)?;
            let gloss_syntax::FieldKey::Name(name) = &field.key else { return None };
            fn_value(file, &field.value, name, field.line)
        }
        Owner::TypeField { .. } => None,
    }
}

fn fn_at_decl(file: &FileSyntax, id: usize) -> Option<FnView<'_>> {
    let decl = file.decls.get(id)?;
    match &decl.kind {
        DeclKind::Function(function) => Some(FnView {
            sig: &function.sig,
            name: function.path.last().to_string(),
            declaration: function.signature_text.clone(),
            is_method: function.is_method,
            attributes: &function.attributes,
            line: decl.span.start_line,
            end_line: decl.span.end_line,
        }),
        DeclKind::Local(local) => {
            let mut view = fn_value(file, local.value.as_ref()?, &local.name, decl.span.start_line)?;
            view.declaration = view.sig.render(&format!("local function {}", local.name));
            view.end_line = view.end_line.max(decl.span.end_line);
            Some(view)
        }
        DeclKind::Assign(assign) => {
            let target = assign.target.to_string();
            let mut view = fn_value(file, assign.value.as_ref()?, assign.target.last(), decl.span.start_line)?;
            view.declaration = view.sig.render(&format!("function {target}"));
            view.end_line = view.end_line.max(decl.span.end_line);
            Some(view)
        }
        _ => None,
    }
}

/// A function value (`function(...) ... end`, behind casts).
fn fn_value<'a>(file: &'a FileSyntax, value: &'a Value, name: &str, line: u32) -> Option<FnView<'a>> {
    let Value::Function(sig) = value.uncast() else { return None };
    let end_line = file.scopes.get(sig.body_scope).map_or(line, |scope| scope.span.end_line);
    Some(FnView {
        sig,
        name: name.to_string(),
        declaration: sig.render(&format!("function {name}")),
        is_method: false,
        attributes: &[],
        line: if sig.line > 0 { sig.line } else { line },
        end_line: end_line.max(line),
    })
}

/// A function value starting on `line` in any declaration (`__call = function` in `setmetatable`).
pub(super) fn fn_at_line<'a>(file: &'a FileSyntax, line: u32, name: &str) -> Option<FnView<'a>> {
    fn search(value: &Value, line: u32, depth: u32) -> Option<&FunctionSig> {
        if depth > 24 {
            return None;
        }
        match value {
            Value::Function(sig) if sig.line == line => Some(sig),
            Value::Table(fields) => fields.iter().find_map(|field| search(&field.value, line, depth + 1)),
            Value::SetMetatable { target, metatable } => {
                search(target, line, depth + 1).or_else(|| search(metatable, line, depth + 1))
            }
            Value::Call(call) => call.args.iter().find_map(|arg| search(arg, line, depth + 1)),
            Value::Cast { value, .. } => search(value, line, depth + 1),
            Value::Choice(values) => values.iter().find_map(|v| search(v, line, depth + 1)),
            _ => None,
        }
    }
    let sig = file.decls.iter().find_map(|decl| match &decl.kind {
        DeclKind::Local(local) => local.value.as_ref().and_then(|v| search(v, line, 0)),
        DeclKind::Assign(assign) => assign.value.as_ref().and_then(|v| search(v, line, 0)),
        DeclKind::SetMetatable(set) => search(&set.target, line, 0).or_else(|| search(&set.metatable, line, 0)),
        _ => None,
    })?;
    let end_line = file.scopes.get(sig.body_scope).map_or(line, |scope| scope.span.end_line);
    Some(FnView {
        sig,
        name: name.to_string(),
        declaration: sig.render(&format!("function {name}")),
        is_method: false,
        attributes: &[],
        line,
        end_line: end_line.max(line),
    })
}

/// [`CodeSource`] for a function; `file` and `line` are where the item is declared.
pub(super) fn code_from_fn(view: &FnView, file: String, line: u32, end_line: u32, public: bool) -> CodeSource {
    let mut params: Vec<CodeParam> = view
        .sig
        .params
        .iter()
        .map(|param| CodeParam { name: param.name.clone(), ty: param.type_text.clone() })
        .collect();
    if let Some(varargs) = &view.sig.varargs {
        params.push(CodeParam { name: "...".into(), ty: varargs.type_text.clone() });
    }
    CodeSource {
        file,
        line,
        end_line: end_line.max(line),
        public,
        declaration: Some(view.declaration.clone()),
        params,
        returns: view.sig.return_type.clone(),
        generics: view.sig.generics.iter().map(ToString::to_string).collect(),
        ty: None,
        is_method: view.is_method,
    }
}

/// The type field `decl.fields[index]` of a type alias reference.
pub(super) fn type_field<'a>(file: &'a FileSyntax, r: &DeclRef) -> Option<&'a TypeField> {
    let Some(FieldRef::Type(index)) = &r.field else { return None };
    match &file.decls.get(r.decl?)?.kind {
        DeclKind::TypeAlias(alias) => alias.fields.as_ref()?.get(*index),
        _ => None,
    }
}

/// [`CodeSource`] for a field of a table type; a function-typed field reads like a function,
/// with no `declaration` when its parameters are unnamed.
pub(super) fn code_from_type_field(field: &TypeField, file: String, public: bool) -> CodeSource {
    let name = match &field.key {
        TypeFieldKey::Name(name) => name.clone(),
        TypeFieldKey::Index(key) => format!("[{key}]"),
    };
    let mut code = CodeSource {
        file,
        line: field.line,
        end_line: field.line,
        public,
        ty: Some(field.type_text.clone()),
        ..CodeSource::default()
    };
    if let Some(callback) = &field.callback {
        let (params, named) = callback_params(callback);
        code.params = params;
        code.returns = Some(callback.return_type.clone());
        code.generics = callback.generics.iter().map(ToString::to_string).collect();
        if named {
            code.declaration = Some(format!("{name}: {}", field.type_text));
        }
    }
    code
}

fn callback_params(callback: &CallbackType) -> (Vec<CodeParam>, bool) {
    let mut named = true;
    let params = callback
        .params
        .iter()
        .map(|param| match &param.name {
            Some(name) => CodeParam { name: name.clone(), ty: Some(param.type_text.clone()) },
            None => match param.type_text.strip_prefix("...") {
                Some(rest) => CodeParam {
                    name: "...".into(),
                    ty: Some(rest.trim()).filter(|t| !t.is_empty()).map(str::to_string),
                },
                None => {
                    named = false;
                    CodeParam { name: String::new(), ty: Some(param.type_text.clone()) }
                }
            },
        })
        .collect();
    (params, named)
}

/// [`CodeSource`] for a type alias declaration.
pub(super) fn code_from_alias(alias: &TypeAliasDecl, file: String, line: u32, end_line: u32) -> CodeSource {
    CodeSource {
        file,
        line,
        end_line: end_line.max(line),
        public: true,
        declaration: Some(alias.declaration_text()),
        generics: alias.generics.iter().map(ToString::to_string).collect(),
        ty: Some(alias.type_text.clone()),
        ..CodeSource::default()
    }
}

/// Splits a return annotation into its values: `(boolean, string?)` gives two, `()` none;
/// `(x) -> y`, `(T)?` and packs (`...any`, `T...`) stay whole.
pub(super) fn split_returns(text: &str) -> Vec<String> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    if text.starts_with('(')
        && let Some(close) = matching_paren(text)
        && close + 1 == text.len()
    {
        let inner = &text[1..close];
        return split_top_level(inner);
    }
    vec![text.to_string()]
}

/// Index of the `)` closing the `(` at the start of `text`.
fn matching_paren(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    for (at, c) in text.char_indices() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

/// Splits on commas outside brackets and strings.
fn split_top_level(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut start = 0;
    let mut previous = '\0';
    for (at, c) in text.char_indices() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            previous = c;
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' | '{' | '[' | '<' => depth += 1,
            ')' | '}' | ']' => depth -= 1,
            '>' if previous != '-' => depth -= 1,
            ',' if depth <= 0 => {
                parts.push(text[start..at].trim().to_string());
                start = at + 1;
            }
            _ => {}
        }
        previous = c;
    }
    let last = text[start..].trim();
    if !last.is_empty() || !parts.is_empty() {
        parts.push(last.to_string());
    }
    parts.retain(|part| !part.is_empty());
    parts
}

/// A `@param` name as matched against code: no `?`, and `...` for varargs.
pub(super) fn param_key(name: &str) -> &str {
    let name = name.trim();
    let name = name.strip_suffix('?').unwrap_or(name);
    if name.starts_with("...") { "..." } else { name }
}

/// The display signature: code types, or doc types where the code has none or the doc fills in
/// an `any`/`string` ([`fills_in`]); doc descriptions by name, then position.
pub(super) fn signature(
    head: &str,
    code: Option<&CodeSource>,
    doc: Option<&DocBlock>,
    drop_first: bool,
    aliases: &BTreeMap<&str, &str>,
) -> Signature {
    let known =
        code.filter(|code| code.declaration.is_some() || !code.params.is_empty() || code.returns.is_some());
    // A documented `self` is never a parameter callers pass.
    let doc_params: Vec<_> = doc
        .map(|doc| doc.params().filter(|p| param_key(p.name) != "self").collect())
        .unwrap_or_default();
    let doc_returns: Vec<_> = doc.map(|doc| doc.returns().collect()).unwrap_or_default();

    let mut params: Vec<Param> = Vec::new();
    match known {
        Some(code) => {
            let skip = usize::from(drop_first && !code.params.is_empty());
            let code_params = code.params.get(skip..).unwrap_or(&[]);
            params = code_params
                .iter()
                .map(|param| Param { name: param.name.clone(), ty: param.ty.clone(), desc: None })
                .collect();
            let mut doc_used = vec![false; doc_params.len()];
            let mut code_done = vec![false; params.len()];
            // By name.
            for (index, param) in params.iter_mut().enumerate() {
                if param.name.is_empty() {
                    continue;
                }
                let key = param_key(&param.name);
                if let Some(found) =
                    (0..doc_params.len()).find(|&d| !doc_used[d] && param_key(doc_params[d].name) == key)
                {
                    doc_used[found] = true;
                    code_done[index] = true;
                    fill_param(param, &doc_params[found], aliases);
                }
            }
            // Then by position, among the ones left on both sides.
            let mut left = (0..doc_params.len()).filter(|&d| !doc_used[d]);
            for (index, param) in params.iter_mut().enumerate() {
                if code_done[index] {
                    continue;
                }
                let Some(found) = left.next() else { break };
                fill_param(param, &doc_params[found], aliases);
            }
        }
        None => {
            for doc_param in &doc_params {
                params.push(Param {
                    name: doc_param.name.to_string(),
                    ty: doc_param.ty.map(str::to_string),
                    desc: doc_param.desc.map(str::to_string),
                });
            }
        }
    }

    // `...any` says nothing about the values: typed `@return` tags say what they are.
    let code_returns = known.and_then(|code| code.returns.as_deref()).filter(|text| {
        text.trim() != "...any" || !doc_returns.iter().any(|r| r.ty.is_some_and(|ty| fills_any(ty, "...any")))
    });
    let mut returns: Vec<Return> = match code_returns {
        Some(text) => split_returns(text).into_iter().map(|ty| Return { ty: Some(ty), desc: None }).collect(),
        None => doc_returns.iter().map(|r| Return { ty: r.ty.map(str::to_string), desc: None }).collect(),
    };
    for (ret, doc_return) in returns.iter_mut().zip(&doc_returns) {
        ret.desc = doc_return.desc.map(str::to_string);
        if ret.ty.is_none() {
            ret.ty = doc_return.ty.map(str::to_string);
        }
    }
    // Doc types fill in the code's `any` or `string` per value; a sole `@return (A, B)` is two.
    let mut filled = false;
    if code_returns.is_some() {
        let doc_types: Vec<Option<String>> = match doc_returns.as_slice() {
            [only] if returns.len() > 1 => only
                .ty
                .map(split_returns)
                .filter(|values| values.len() == returns.len())
                .map(|values| values.into_iter().map(Some).collect())
                .unwrap_or_default(),
            _ => doc_returns.iter().map(|r| r.ty.map(str::to_string)).collect(),
        };
        for (ret, doc_ty) in returns.iter_mut().zip(doc_types) {
            // `@return (onCooldown: boolean, ...)` names its values.
            if let (Some(code), Some(ty)) = (&ret.ty, doc_ty.as_deref().map(without_value_name))
                && ty != code.trim()
                && fills_in(ty, code, aliases)
            {
                ret.ty = Some(ty.to_owned());
                filled = true;
            }
        }
    }

    let generics: Vec<String> = known.map(|code| code.generics.clone()).unwrap_or_default();
    let mut text = String::from(head);
    if !generics.is_empty() {
        text.push('<');
        text.push_str(&generics.join(", "));
        text.push('>');
    }
    text.push('(');
    let rendered: Vec<String> = params
        .iter()
        .map(|param| match (&param.ty, param.name.is_empty()) {
            (Some(ty), true) => ty.clone(),
            (Some(ty), false) => format!("{}: {ty}", param.name),
            (None, _) => param.name.clone(),
        })
        .collect();
    text.push_str(&rendered.join(", "));
    text.push(')');
    let return_text = match code_returns {
        Some(text) if !filled && text.trim() != "()" => Some(text.trim().to_string()),
        Some(_) if !filled => None,
        _ => {
            let types: Vec<&str> = returns.iter().filter_map(|r| r.ty.as_deref()).collect();
            match types.len() {
                0 => None,
                1 => Some(one_return(types[0])),
                _ if types.len() == returns.len() => Some(format!("({})", types.join(", "))),
                _ => None,
            }
        }
    };
    if let Some(ret) = return_text {
        text.push_str(": ");
        text.push_str(&ret);
    }
    Signature { text, generics, params, returns }
}

/// A lone return type as a signature shows it: parenthesized when it holds several values.
fn one_return(ty: &str) -> String {
    if split_top_level(ty).len() > 1 { format!("({ty})") } else { ty.to_string() }
}

fn fill_param(param: &mut Param, doc: &gloss_doc::ParamRef, aliases: &BTreeMap<&str, &str>) {
    match (&param.ty, doc.ty) {
        (None, ty) => param.ty = ty.map(str::to_string),
        (Some(code), Some(ty)) if fills_in(ty, code, aliases) => param.ty = Some(ty.to_string()),
        _ => {}
    }
    param.desc = doc.desc.map(str::to_string);
}

/// A method when declared with `:` or taking `self` first, else a function.
pub(super) fn fn_kind(view: &FnView) -> Kind {
    if view.is_method || view.sig.takes_self() { Kind::Method } else { Kind::Function }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_return_tuples_only() {
        assert_eq!(split_returns("(boolean, string?)"), vec!["boolean", "string?"]);
        assert_eq!(split_returns("()"), Vec::<String>::new());
        assert_eq!(split_returns("boolean"), vec!["boolean"]);
        assert_eq!(split_returns("(x: number) -> string"), vec!["(x: number) -> string"]);
        assert_eq!(split_returns("(number)?"), vec!["(number)?"]);
        assert_eq!(split_returns("...any"), vec!["...any"]);
        assert_eq!(split_returns("(number, ...string)"), vec!["number", "...string"]);
        assert_eq!(
            split_returns("({ a: number, b: string }, Map<K, V>, (x) -> ())"),
            vec!["{ a: number, b: string }", "Map<K, V>", "(x) -> ()"]
        );
        assert_eq!(split_returns("(\"a,b\", T...)"), vec!["\"a,b\"", "T..."]);
    }

    #[test]
    fn a_lone_return_of_several_values_is_parenthesized() {
        assert_eq!(
            one_return(r#"("Committed" | "Aborted")?, string?"#),
            r#"(("Committed" | "Aborted")?, string?)"#
        );
        assert_eq!(one_return("(boolean, string)"), "(boolean, string)");
        assert_eq!(one_return("{ [string]: any }"), "{ [string]: any }");
        assert_eq!(one_return("(x: number, y: number) -> ()"), "(x: number, y: number) -> ()");
        assert_eq!(one_return("Map<K, V>"), "Map<K, V>");
    }

    #[test]
    fn param_keys() {
        assert_eq!(param_key("timeout?"), "timeout");
        assert_eq!(param_key("...args"), "...");
        assert_eq!(param_key("..."), "...");
    }
}
