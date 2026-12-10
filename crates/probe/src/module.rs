//! The probe module: its text, and what each of its lines asks.

use std::collections::{BTreeSet, HashMap};

use gloss_syntax::full_moon::ast::{Stmt, Var};
use gloss_syntax::full_moon::tokenizer::TokenReference;
use gloss_syntax::parse_source;

/// The identity type function: its result has no alias name, so `Id<Net.Connection>` expands.
const ID_FUNCTION: &str = "type function Id(t: type): type return t end";

/// What a line of the probe module asks; indexes are 0-based, so `_p1` is `Never(0)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Line {
    /// `local _pN: never = <expr>`: the type, from the type error.
    Never(usize),
    /// `local _qN = <expr>`: the parameter names, from the `--annotate` reprint.
    Named(usize),
    /// `local _aN: never = (nil :: any) :: Id<Root.Alias>`: an alias's expansion.
    Alias(usize),
    /// `local _dN: never = <expr>`: the type a display name stands for.
    Display(usize),
    /// `type T = <type>` in check block N: a placeholder the shown type uses.
    Placeholder(usize),
    /// `local _cN: <shown type> = <expr>`: whether the real type fits the shown one.
    Fits(usize),
    /// `local function _rN(f: <shown type>) local _x: typeof(<expr>) = f end`: whether the
    /// shown type fits the real one.
    FitsBack(usize),
}

/// A shown type to check against the type of a probed expression, both ways.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheckBlock {
    /// Placeholders the shown type uses, as `(name, type)`: `("T", "typeof(node.Coins.Get())")`.
    pub aliases: Vec<(String, String)>,
    /// The shown type, with its names resolved.
    pub shown: String,
    /// The probed expression.
    pub expr: String,
}

impl CheckBlock {
    /// The block's lines for check `index` (0-based), with what each asks.
    fn lines(&self, index: usize) -> Vec<(String, Option<Line>)> {
        let n = index + 1;
        let mut lines = vec![("do".to_owned(), None)];
        for (name, ty) in &self.aliases {
            lines.push((format!("    type {name} = {ty}"), Some(Line::Placeholder(index))));
        }
        let CheckBlock { shown, expr, .. } = self;
        lines.push((format!("    local _c{n}: {shown} = {expr}"), Some(Line::Fits(index))));
        lines.push((
            format!("    local function _r{n}(f: {shown}) local _x: typeof({expr}) = f end"),
            Some(Line::FitsBack(index)),
        ));
        lines.push(("end".to_owned(), None));
        lines
    }

    /// Whether the block parses as one `do` block, so a broken shown type cannot spill over.
    pub fn validate(&self) -> Result<(), String> {
        let text: String = self
            .lines(0)
            .into_iter()
            .map(|(line, _)| line + "\n")
            .collect();
        let parsed = parse_source("probe.luau", text);
        if let Some(error) = parsed.errors.first() {
            return Err(error.message.clone());
        }
        let nodes = parsed.ast.nodes();
        let inner = match nodes.stmts().next() {
            Some(Stmt::Do(block)) if nodes.stmts().count() == 1 && nodes.last_stmt().is_none() => {
                block.block().stmts().count() + usize::from(block.block().last_stmt().is_some())
            }
            _ => 0,
        };
        if inner != self.aliases.len() + 2 {
            return Err("this is more than one type".to_owned());
        }
        Ok(())
    }
}

/// The generated module.
#[derive(Debug, Clone)]
pub(crate) struct Source {
    pub text: String,
    /// What each 1-based line asks.
    pub lines: HashMap<u32, Line>,
    /// The last line of the header: `--!strict`, the prelude and `Id`.
    pub header: u32,
}

/// The module probing `exprs`, `aliases` (`Net.Connection`), `displays` and `checks`.
/// Each check must already pass [`CheckBlock::validate`].
pub(crate) fn build(
    prelude: &[String],
    exprs: &[String],
    aliases: &[String],
    displays: &[String],
    checks: &[CheckBlock],
) -> Source {
    let mut text = String::from("--!strict\n");
    let mut count = 1u32;
    for line in prelude.iter().flat_map(|entry| entry.lines()) {
        text.push_str(line);
        text.push('\n');
        count += 1;
    }
    text.push_str(ID_FUNCTION);
    text.push_str("\n\n");
    count += 2;
    let header = count;
    let mut lines = HashMap::new();
    let mut push = |statement: String, line: Option<Line>| {
        text.push_str(&statement);
        text.push('\n');
        count += 1;
        if let Some(line) = line {
            lines.insert(count, line);
        }
    };
    for (i, expr) in exprs.iter().enumerate() {
        push(format!("local _p{}: never = {expr}", i + 1), Some(Line::Never(i)));
        push(format!("local _q{} = {expr}", i + 1), Some(Line::Named(i)));
    }
    for (i, reference) in aliases.iter().enumerate() {
        push(
            format!("local _a{}: never = (nil :: any) :: Id<{reference}>", i + 1),
            Some(Line::Alias(i)),
        );
    }
    for (i, expr) in displays.iter().enumerate() {
        push(
            format!("local _d{}: never = {expr}", i + 1),
            Some(Line::Display(i)),
        );
    }
    for (i, check) in checks.iter().enumerate() {
        for (statement, line) in check.lines(i) {
            push(statement, line);
        }
    }
    Source {
        text,
        lines,
        header,
    }
}

/// An expression from the config or a public path, on one line and trimmed.
pub(crate) fn one_line(expr: &str) -> String {
    expr.replace("\r\n", " ")
        .replace(['\r', '\n'], " ")
        .trim()
        .to_owned()
}

/// Whether `expr` is one Luau expression; a broken one would swallow the next line.
pub(crate) fn check_expression(expr: &str) -> Result<(), String> {
    let parsed = parse_source("probe.luau", format!("local _ = {expr}\n"));
    if let Some(error) = parsed.errors.first() {
        return Err(error.message.clone());
    }
    let nodes = parsed.ast.nodes();
    if nodes.stmts().count() != 1 || nodes.last_stmt().is_some() {
        return Err("this is more than one expression".to_owned());
    }
    Ok(())
}

/// Whether `ty` is one Luau type.
pub(crate) fn check_type(ty: &str) -> Result<(), String> {
    let parsed = parse_source("probe.luau", format!("type _ = {ty}\n"));
    if let Some(error) = parsed.errors.first() {
        return Err(error.message.clone());
    }
    let nodes = parsed.ast.nodes();
    if nodes.stmts().count() != 1 || nodes.last_stmt().is_some() {
        return Err("this is more than one type".to_owned());
    }
    Ok(())
}

/// The names the prelude's top-level statements bind, globals included.
pub(crate) fn bound_names(prelude: &[String]) -> BTreeSet<String> {
    let text = prelude.join("\n");
    let parsed = parse_source("prelude.luau", text);
    let name = |token: &TokenReference| token.token().to_string();
    let mut names = BTreeSet::new();
    for stmt in parsed.ast.nodes().stmts() {
        match stmt {
            Stmt::LocalAssignment(local) => names.extend(local.names().iter().map(name)),
            Stmt::LocalFunction(function) => {
                names.insert(name(function.name()));
            }
            Stmt::FunctionDeclaration(function) => {
                if let Some(first) = function.name().names().iter().next() {
                    names.insert(name(first));
                }
            }
            Stmt::Assignment(assignment) => {
                for var in assignment.variables() {
                    if let Var::Name(token) = var {
                        names.insert(name(token));
                    }
                }
            }
            _ => {}
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_text_and_line_map() {
        let prelude = vec![
            "local ReplicatedStorage = game:GetService(\"ReplicatedStorage\")".to_owned(),
            "local Net = require(ReplicatedStorage.Packages.Signet)\nlocal Bundle = require(ReplicatedStorage.Shared.ProbeFixture)".to_owned(),
        ];
        let checks = [
            CheckBlock {
                aliases: vec![("T".into(), "typeof(Bundle.Server.Hit.Get())".into())],
                shown: "(callback: (data: T) -> ()) -> Net.Connection".into(),
                expr: "Bundle.Server.Hit.On".into(),
            },
            CheckBlock {
                aliases: Vec::new(),
                shown: "(ticket: number) -> boolean".into(),
                expr: "Net.Server.Void".into(),
            },
        ];
        let source = build(
            &prelude,
            &["Bundle.Server.Hit.On".into(), "Net.Server.Void".into()],
            &["Net.Connection".into()],
            &["Bundle.Server.Hit".into()],
            &checks,
        );
        assert_eq!(
            source.text,
            "--!strict\n\
             local ReplicatedStorage = game:GetService(\"ReplicatedStorage\")\n\
             local Net = require(ReplicatedStorage.Packages.Signet)\n\
             local Bundle = require(ReplicatedStorage.Shared.ProbeFixture)\n\
             type function Id(t: type): type return t end\n\
             \n\
             local _p1: never = Bundle.Server.Hit.On\n\
             local _q1 = Bundle.Server.Hit.On\n\
             local _p2: never = Net.Server.Void\n\
             local _q2 = Net.Server.Void\n\
             local _a1: never = (nil :: any) :: Id<Net.Connection>\n\
             local _d1: never = Bundle.Server.Hit\n\
             do\n    type T = typeof(Bundle.Server.Hit.Get())\n    \
             local _c1: (callback: (data: T) -> ()) -> Net.Connection = Bundle.Server.Hit.On\n    \
             local function _r1(f: (callback: (data: T) -> ()) -> Net.Connection) \
             local _x: typeof(Bundle.Server.Hit.On) = f end\n\
             end\n\
             do\n    \
             local _c2: (ticket: number) -> boolean = Net.Server.Void\n    \
             local function _r2(f: (ticket: number) -> boolean) local _x: typeof(Net.Server.Void) = f end\n\
             end\n"
        );
        assert_eq!(source.header, 6);
        let mut lines: Vec<(u32, Line)> = source.lines.into_iter().collect();
        lines.sort_by_key(|(line, _)| *line);
        assert_eq!(
            lines,
            [
                (7, Line::Never(0)),
                (8, Line::Named(0)),
                (9, Line::Never(1)),
                (10, Line::Named(1)),
                (11, Line::Alias(0)),
                (12, Line::Display(0)),
                (14, Line::Placeholder(0)),
                (15, Line::Fits(0)),
                (16, Line::FitsBack(0)),
                (19, Line::Fits(1)),
                (20, Line::FitsBack(1)),
            ]
        );
        assert!(checks.iter().all(|check| check.validate().is_ok()));
    }

    #[test]
    fn check_blocks_must_parse_alone() {
        let block = |shown: &str| CheckBlock {
            aliases: Vec::new(),
            shown: shown.into(),
            expr: "Scribe.OnIssue".into(),
        };
        assert!(block("typeof(Scribe.OnIssue)").validate().is_ok());
        assert!(block("<T>(x: T) -> ...any").validate().is_ok());
        // Doc text that is no Luau type.
        assert!(block("typeof(Scribe.OnIssue)<LogEntry>").validate().is_err());
        assert!(block("number = 1 local y: string").validate().is_err());
        assert!(block("number end do local y: string").validate().is_err());
        assert!(block("{ [string]: number").validate().is_err());
        let alias = CheckBlock {
            aliases: vec![("T".into(), "typeof(".into())],
            ..block("T")
        };
        assert!(alias.validate().is_err());
        assert!(check_type("typeof(root.Get()[(nil :: any)])").is_ok());
        assert!(check_type("number, string").is_err());
    }

    #[test]
    fn expressions_must_parse_alone() {
        assert!(check_expression("Bundle.Server.Hit.On").is_ok());
        assert!(check_expression("Scribe.OnIssue:Connect(function() end).Connected").is_ok());
        assert!(check_expression("Net.Group(\"g\").Name").is_ok());
        assert!(check_expression("node.Coins.").is_err());
        assert!(check_expression("a local b = 1").is_err());
        assert!(check_expression("x --[[ unclosed").is_err());
        assert_eq!(one_line(" a\r\n.b(\"x  y\")\n"), "a .b(\"x  y\")");
    }

    #[test]
    fn prelude_bindings() {
        let names = bound_names(&[
            "local ReplicatedStorage = game:GetService(\"ReplicatedStorage\")".into(),
            "local Scribe, Other: Map<string, number> = require(x), {}".into(),
            "local function helper() end".into(),
            "function Global() end".into(),
            "Data = require(y)".into(),
            "local player: Player = nil :: any".into(),
        ]);
        assert_eq!(
            names.into_iter().collect::<Vec<_>>(),
            [
                "Data",
                "Global",
                "Other",
                "ReplicatedStorage",
                "Scribe",
                "helper",
                "player"
            ]
        );
    }
}
