//! Tests for the lowered view (`gloss_syntax::lower`).

use gloss_syntax::*;

fn lower_src(source: &str) -> FileSyntax {
    let source = source.to_string();
    with_large_stack(move || parse_and_lower("test.luau", source)).expect("worker thread")
}

fn decl_named<'a>(file: &'a FileSyntax, name: &str) -> &'a Decl {
    file.decls
        .iter()
        .find(|decl| match &decl.kind {
            DeclKind::Function(f) => f.display_path() == name,
            DeclKind::Local(l) => l.name == name,
            DeclKind::Assign(a) => a.target.to_string() == name,
            DeclKind::TypeAlias(t) => t.name == name,
            DeclKind::TypeFunction(t) => t.name == name,
            DeclKind::SetMetatable(_) => false,
        })
        .unwrap_or_else(|| panic!("no decl named {name}"))
}

fn function<'a>(file: &'a FileSyntax, name: &str) -> &'a FunctionDecl {
    match &decl_named(file, name).kind {
        DeclKind::Function(f) => f,
        other => panic!("{name} is a {}", other.label()),
    }
}

fn local_value<'a>(file: &'a FileSyntax, name: &str) -> &'a Value {
    match &decl_named(file, name).kind {
        DeclKind::Local(l) => l.value.as_ref().expect("value"),
        other => panic!("{name} is a {}", other.label()),
    }
}

fn alias<'a>(file: &'a FileSyntax, name: &str) -> &'a TypeAliasDecl {
    match &decl_named(file, name).kind {
        DeclKind::TypeAlias(t) => t,
        other => panic!("{name} is a {}", other.label()),
    }
}

#[test]
fn comment_kinds_and_text() {
    let file = lower_src(
        "--[=[\n\t@class Net\n]=]\n--[[ plain ]]\n--- triple\n-- double\n---- rule\nlocal x = 1 -- trailing\n",
    );
    let kinds: Vec<CommentKind> = file.comments.iter().map(|c| c.kind).collect();
    assert_eq!(
        kinds,
        vec![
            CommentKind::Block { level: 1 },
            CommentKind::Block { level: 0 },
            CommentKind::TripleDash,
            CommentKind::DoubleDash,
            CommentKind::DoubleDash,
            CommentKind::DoubleDash,
        ]
    );
    assert_eq!(file.comments[0].text, "\n\t@class Net\n");
    assert_eq!((file.comments[0].start_line, file.comments[0].end_line), (1, 3));
    assert_eq!(file.comments[1].text, " plain ");
    assert_eq!(file.comments[2].text, " triple");
    assert_eq!(file.comments[3].text, " double");
    assert_eq!(file.comments[4].text, "-- rule");
    assert!(file.comments[5].trailing);
    assert!(!file.comments[0].trailing);
}

#[test]
fn crlf_comments_are_normalized() {
    let file = lower_src("--[[ a\r\nb ]]\r\n-- c\r\nlocal x = 1\r\n");
    assert_eq!(file.comments[0].text, " a\nb ");
    assert_eq!(file.comments[1].text, " c");
    assert_eq!(file.leading_comments(0).len(), 2);
}

#[test]
fn leading_run_captures_block_and_one_liner() {
    let file = lower_src(
        "local a = 1 -- not part of the run\n--[=[\n\tDoc.\n]=]\n-- Hover line.\nfunction Net.Define() end\n",
    );
    let decl = decl_named(&file, "Net.Define");
    let run = file.comments_of(&decl.leading);
    assert_eq!(run.len(), 2);
    assert_eq!(run[0].kind, CommentKind::Block { level: 1 });
    assert_eq!(run[1].text, " Hover line.");
    assert!(!decl.leading.blank_line_after);
    assert!(!decl.leading.blank_line_inside);
}

#[test]
fn leading_run_blank_lines() {
    let file = lower_src("--[=[ one ]=]\n\n-- two\n\nlocal x = 1\nlocal y = 2\n");
    let x = decl_named(&file, "x");
    assert_eq!(file.comments_of(&x.leading).len(), 2);
    assert!(x.leading.blank_line_inside);
    assert!(x.leading.blank_line_after);
    let y = decl_named(&file, "y");
    assert!(y.leading.is_empty());
}

#[test]
fn function_forms_and_signatures() {
    let file = lower_src(
        r#"
function A.b.c(x: number, -- the x
    ...: string): boolean
end
function A:m<T, U...>(value: T): (U...)
end
local function helper(a, b) end
@native function Fast.run() end
"#,
    );
    let c = function(&file, "A.b.c");
    assert_eq!(c.path.to_string(), "A.b.c");
    assert!(!c.is_method && !c.is_local);
    assert_eq!(c.sig.params, vec![Param { name: "x".into(), type_text: Some("number".into()) }]);
    assert_eq!(c.sig.varargs, Some(VarArgs { type_text: Some("string".into()) }));
    assert_eq!(c.sig.return_type.as_deref(), Some("boolean"));
    assert_eq!(c.signature_text, "function A.b.c(x: number, ...: string): boolean");

    let m = function(&file, "A:m");
    assert!(m.is_method);
    assert_eq!(m.path.to_string(), "A.m");
    assert_eq!(m.sig.generics.len(), 2);
    assert!(m.sig.generics[1].pack);
    assert_eq!(m.signature_text, "function A:m<T, U...>(value: T): (U...)");
    // The implicit self is a parameter of the body scope.
    assert_eq!(file.scopes[m.sig.body_scope].params, vec!["self", "value"]);

    let helper = function(&file, "helper");
    assert!(helper.is_local);
    assert_eq!(helper.signature_text, "local function helper(a, b)");

    let fast = function(&file, "Fast.run");
    assert_eq!(fast.attributes, vec!["native"]);
}

#[test]
fn self_as_first_parameter() {
    let file = lower_src("function Signal.Connect(self: any, fn: (...any) -> ()): any end");
    let connect = function(&file, "Signal.Connect");
    assert!(!connect.is_method);
    assert!(connect.sig.takes_self());
    assert_eq!(connect.signature_text, "function Signal.Connect(self: any, fn: (...any) -> ()): any");
}

#[test]
fn value_summaries() {
    let file = lower_src(
        r#"
local Types = require(script.Parent.Types)
local Other = require("./Other")
local Waited = require(script:WaitForChild("Thing"))
local RS = game:GetService("ReplicatedStorage")
local Frozen = table.freeze({ a = 1, b = function(x) end, [1] = true, "pos" })
local Class = setmetatable({}, { __index = Base })
local Cast = (Api.Debug :: any) :: Types.DebugApi
local Pick = if flag then A else B
local Text = "hello"
local Count = 1 + 2
local Field = make().field
"#,
    );
    match local_value(&file, "Types") {
        Value::Require(arg) => assert_eq!(arg.as_path().unwrap().to_string(), "script.Parent.Types"),
        other => panic!("{other:?}"),
    }
    match local_value(&file, "Other") {
        Value::Require(arg) => assert!(matches!(arg.as_ref(), Value::String(s) if s == "./Other")),
        other => panic!("{other:?}"),
    }
    match local_value(&file, "Waited") {
        Value::Require(arg) => match arg.as_ref() {
            Value::Call(call) => {
                assert_eq!(call.method.as_deref(), Some("WaitForChild"));
                assert!(matches!(&call.args[0], Value::String(s) if s == "Thing"));
            }
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
    match local_value(&file, "RS") {
        Value::Call(call) => {
            assert_eq!(call.callee.as_path().unwrap().to_string(), "game");
            assert_eq!(call.method.as_deref(), Some("GetService"));
        }
        other => panic!("{other:?}"),
    }
    match local_value(&file, "Frozen") {
        Value::Call(call) => {
            assert_eq!(call.callee_path().as_deref(), Some("table.freeze"));
            let Value::Table(fields) = &call.args[0] else { panic!() };
            let keys: Vec<&FieldKey> = fields.iter().map(|f| &f.key).collect();
            assert_eq!(
                keys,
                vec![
                    &FieldKey::Name("a".into()),
                    &FieldKey::Name("b".into()),
                    &FieldKey::Expr("1".into()),
                    &FieldKey::Positional(1)
                ]
            );
            assert!(matches!(fields[1].value, Value::Function(_)));
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(local_value(&file, "Class"), Value::SetMetatable { .. }));
    match local_value(&file, "Cast") {
        Value::Cast { value, type_text } => {
            assert_eq!(type_text, "Types.DebugApi");
            assert!(matches!(value.as_ref(), Value::Cast { type_text, .. } if type_text == "any"));
            assert_eq!(local_value(&file, "Cast").as_path().unwrap().to_string(), "Api.Debug");
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(local_value(&file, "Pick"), Value::Choice(b) if b.len() == 2));
    assert!(matches!(local_value(&file, "Text"), Value::String(s) if s == "hello"));
    assert!(matches!(local_value(&file, "Count"), Value::Other("operator")));
    assert!(matches!(local_value(&file, "Field"), Value::Index { field, .. } if field == "field"));
}

#[test]
fn wrappers_are_looked_through() {
    let file = lower_src(
        "local A = table.freeze({ x = 1 })
         local B = setmetatable({ y = 2, z = 3 }, {}) :: any
         local C = (table.clone({}) :: T) :: U
         local D = f({ w = 1 })
",
    );
    assert_eq!(local_value(&file, "A").table_fields().map(<[TableField]>::len), Some(1));
    assert_eq!(local_value(&file, "B").table_fields().map(<[TableField]>::len), Some(2));
    assert_eq!(local_value(&file, "C").table_fields().map(<[TableField]>::len), Some(0));
    assert!(local_value(&file, "D").table_fields().is_none(), "other calls are not wrappers");
    assert!(matches!(local_value(&file, "B").unwrapped(), Value::Table(_)));
}

#[test]
fn comment_owners() {
    let file = lower_src(
        "--[=[ header ]=]
         print(1)
         --- the table
         local T = {
         	--- a field
         	A = {
         		--- nested
         		B = 1,
         	},
         }
         export type X = {
         	--- a type field
         	f: number,
         }
         return {
         	--- returned
         	R = T,
         }
         --[=[ trailing ]=]
",
    );
    let owners = file.owners();
    let owner_of = |text: &str| {
        let index = file.comments.iter().position(|c| c.text.contains(text)).expect("comment");
        owners.iter().find(|(range, _)| range.contains(&index)).map(|(_, owner)| owner.clone())
    };
    let t = file.decls.iter().position(|d| matches!(&d.kind, DeclKind::Local(l) if l.name == "T")).unwrap();
    let x = file.decls.iter().position(|d| matches!(&d.kind, DeclKind::TypeAlias(a) if a.name == "X")).unwrap();
    assert_eq!(owner_of("header"), None, "a block above an expression statement is standalone");
    assert_eq!(owner_of("the table"), Some(Owner::Decl(t)));
    assert_eq!(owner_of("a field"), Some(Owner::TableField { decl: t, path: vec![0] }));
    assert_eq!(owner_of("nested"), Some(Owner::TableField { decl: t, path: vec![0, 0] }));
    assert_eq!(owner_of("a type field"), Some(Owner::TypeField { decl: x, index: 0 }));
    assert_eq!(owner_of("returned"), Some(Owner::ReturnField { scope: 0, ret: 0, value: 0, path: vec![0] }));
    assert_eq!(owner_of("trailing"), None, "nothing follows the last block");
}

#[test]
fn multiple_results() {
    let file = lower_src("local Data, ctx = Server.build(options)\nlocal a, b = 1\n");
    let DeclKind::Local(ctx) = &decl_named(&file, "ctx").kind else { panic!() };
    assert_eq!(ctx.result_index, 1);
    assert!(matches!(ctx.value, Some(Value::Call(_))));
    let DeclKind::Local(b) = &decl_named(&file, "b").kind else { panic!() };
    assert!(b.value.is_none());
}

#[test]
fn assignments_and_setmetatable_statements() {
    let file = lower_src(
        "Net.Server = table.freeze(Server)\nX.__index = X\nT[\"key\"] = 1\nt[i] = 2\nsetmetatable(Scribe :: any, { __call = function(_, o) end })\n",
    );
    let targets: Vec<String> = file
        .decls
        .iter()
        .filter_map(|d| match &d.kind {
            DeclKind::Assign(a) => Some(a.target.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(targets, vec!["Net.Server", "X.__index", "T.key"]);
    let set = file
        .decls
        .iter()
        .find_map(|d| match &d.kind {
            DeclKind::SetMetatable(s) => Some(s),
            _ => None,
        })
        .expect("setmetatable statement");
    assert_eq!(set.target.as_path().unwrap().to_string(), "Scribe");
    let Value::Table(fields) = &set.metatable else { panic!() };
    assert_eq!(fields[0].key, FieldKey::Name("__call".into()));
    let Value::Function(sig) = &fields[0].value else { panic!() };
    assert_eq!(
        file.scopes[sig.body_scope].kind,
        ScopeKind::Function { name: "__call".into() }
    );
}

#[test]
fn type_alias_fields_and_references() {
    let file = lower_src(
        r#"
export type Connection = {
	--[=[ Stops it. ]=]
	Disconnect: (self: ConnectionSelf) -> (),
	read Connected: boolean,
	write Sink: number,
	[string]: any,
}
export type Ticket<D = any> = Types.Ticket<D>
export type Pack<T...> = Types.Pack<T...>
export type Narrow = Types.Codec<number>
type Local = string | -- comment inside
	number
"#,
    );
    let connection = alias(&file, "Connection");
    assert!(connection.exported);
    let fields = connection.fields.as_ref().expect("table fields");
    assert_eq!(fields.len(), 4);
    assert_eq!(fields[0].key, TypeFieldKey::Name("Disconnect".into()));
    assert_eq!(file.comments_of(&fields[0].leading).len(), 1);
    assert!(fields[0].callback.as_ref().unwrap().takes_self());
    assert_eq!(fields[1].access, Some(Access::Read));
    assert_eq!(fields[2].access, Some(Access::Write));
    assert_eq!(fields[3].key, TypeFieldKey::Index("string".into()));
    assert_eq!(
        connection.type_text,
        "{ Disconnect: (self: ConnectionSelf) -> (), read Connected: boolean, write Sink: number, [string]: any }"
    );

    let ticket = alias(&file, "Ticket");
    assert_eq!(ticket.generics[0].default.as_deref(), Some("any"));
    assert_eq!(ticket.declaration_text(), "export type Ticket<D = any> = Types.Ticket<D>");
    assert!(ticket.is_forwarding());
    let reference = ticket.reference.as_ref().unwrap();
    assert_eq!((reference.module.as_deref(), reference.name.as_str()), (Some("Types"), "Ticket"));
    assert!(alias(&file, "Pack").is_forwarding());
    assert!(!alias(&file, "Narrow").is_forwarding());

    let local = alias(&file, "Local");
    assert!(!local.exported);
    assert_eq!(local.type_text, "string | number");
}

#[test]
fn type_functions() {
    let file = lower_src("export type function NetValue(schema: type, mode: type): type\n\treturn schema\nend\n");
    let DeclKind::TypeFunction(tf) = &decl_named(&file, "NetValue").kind else { panic!() };
    assert!(tf.exported);
    assert_eq!(tf.signature_text, "export type function NetValue(schema: type, mode: type): type");
}

#[test]
fn nested_declarations_depth_and_enclosing() {
    let file = lower_src(
        r#"
function Server.build(options)
	local Data = {} :: any
	--[=[ @within Server ]=]
	function Data.Get(player: Player)
		if player then
			local inner = 1
		end
	end
	Data.Exchange = {
		Attempt = function(a, b) local deep = true end,
	}
	pcall(function()
		local inCallback = 1
	end)
	return Data, ctx
end
"#,
    );
    let get = decl_named(&file, "Data.Get");
    assert_eq!(get.depth, 1);
    assert_eq!(get.enclosing, vec!["Server.build"]);
    assert_eq!(file.comments_of(&get.leading).len(), 1);
    let inner = decl_named(&file, "inner");
    assert_eq!(inner.depth, 3);
    assert_eq!(inner.enclosing, vec!["Server.build", "Data.Get"]);
    let deep = decl_named(&file, "deep");
    assert_eq!(deep.enclosing, vec!["Server.build", "Data.Exchange.Attempt"]);
    let in_callback = decl_named(&file, "inCallback");
    assert_eq!(in_callback.enclosing, vec!["Server.build", "function@13"]);
    // Declarations come in source order: the function before its body.
    let order: Vec<usize> = ["Server.build", "Data", "Data.Get", "inner", "Data.Exchange", "deep"]
        .iter()
        .map(|n| file.decls.iter().position(|d| std::ptr::eq(d, decl_named(&file, n))).unwrap())
        .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
    let build = function(&file, "Server.build");
    let returns = &file.scopes[build.sig.body_scope].returns;
    assert_eq!(returns.len(), 1);
    assert_eq!(returns[0].values.len(), 2);
    assert!(file.module_return.is_none());
}

#[test]
fn name_resolution() {
    let source = r#"
local Net = {}
local function helper() return helper end
function Net.f(Net)
	local x = Net
end
do
	local Net = 2
	print(Net)
end
"#;
    let file = lower_src(source);
    let net = file.decls.iter().position(|d| matches!(&d.kind, DeclKind::Local(l) if l.name == "Net")).unwrap();
    let end = source.len();
    assert_eq!(file.resolve_name(0, "Net", end), Binding::Local(net));
    assert_eq!(file.resolve_name(0, "game", end), Binding::Global);
    let f = function(&file, "Net.f");
    assert!(matches!(file.resolve_name(f.sig.body_scope, "Net", end), Binding::Param(_)));
    let helper = function(&file, "helper");
    let helper_id = file.decls.iter().position(|d| matches!(&d.kind, DeclKind::Function(f) if f.path.root == "helper")).unwrap();
    let inside = source.find("return helper").unwrap();
    assert_eq!(file.resolve_name(helper.sig.body_scope, "helper", inside), Binding::Local(helper_id));
    // A local is not visible before its statement ends.
    assert_eq!(file.resolve_name(0, "Net", 3), Binding::Global);
}

#[test]
fn module_return_and_table_field_comments() {
    let file = lower_src(
        r#"
local T = {
	--[=[ @prop U8 ]=]
	U8 = Node.Leaf("U8") :: Codec<number>,
	Raw = {
		-- nested
		F32 = 1,
	},
}
return T
"#,
    );
    let ret = file.module_return.as_ref().expect("return");
    assert_eq!(ret.values[0].as_path().unwrap().to_string(), "T");
    let Value::Table(fields) = local_value(&file, "T") else { panic!() };
    assert_eq!(file.comments_of(&fields[0].leading).len(), 1);
    assert_eq!(fields[0].value.cast_type(), Some("Codec<number>"));
    let Value::Table(raw) = &fields[1].value else { panic!() };
    assert_eq!(file.comments_of(&raw[0].leading)[0].text, " nested");
}

#[test]
fn never_panics_on_bad_input() {
    let mut inputs: Vec<String> = vec![
        String::new(),
        "local".into(),
        "function (".into(),
        "export type = {".into(),
        "type function".into(),
        "local x = {[".into(),
        "--[[ unclosed".into(),
        "\"unclosed string".into(),
        "return return return".into(),
        "if then else end end end".into(),
        "local x: { read : } = ".into(),
        "@ @ @".into(),
        "\u{feff}local x = 1".into(),
        "x = `a{`".into(),
        "local function f<T...(".into(),
        "(".repeat(3000),
        "do ".repeat(3000),
    ];
    let snippet = "function A.b(x: number, ...: string): (boolean, { read a: T }) local t = { a = function() end } return t end";
    for cut in 0..snippet.len() {
        if snippet.is_char_boundary(cut) {
            inputs.push(snippet[..cut].to_string());
        }
    }
    let mut seed = 0x2545F4914F6CDD1Du64;
    for _ in 0..200 {
        let mut text = String::new();
        for _ in 0..64 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let pieces = ["local ", "function", "(", ")", "{", "}", "::", "type ", "=", "x", ".", ":", "\n", "--", "[[", "]]", "end ", "return ", ",", "<", ">", "?", "|", "\"", "@", "...", "export ", "read ", "1"];
            text.push_str(pieces[(seed % pieces.len() as u64) as usize]);
        }
        inputs.push(text);
    }
    let count = inputs.len();
    let done = with_large_stack(move || {
        for input in inputs {
            let file = parse_and_lower("bad.luau", input);
            // Every comment range is valid.
            for decl in &file.decls {
                let _ = file.comments_of(&decl.leading);
            }
        }
        true
    });
    assert_eq!(done, Some(true), "lowering {count} inputs");
}

#[test]
fn errors_are_reported() {
    let file = lower_src("local x = \nfunction f() end");
    assert!(!file.errors.is_empty());
}
