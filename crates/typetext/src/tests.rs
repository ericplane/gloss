use super::*;

/// Parses, prints, and checks that the print parses back to the same tree.
fn reprint(text: &str) -> String {
    let tree = parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
    let printed = tree.to_string();
    let again = parse(&printed).unwrap_or_else(|e| panic!("{printed}: {e}"));
    assert_eq!(again, tree, "reparse of {printed}");
    printed
}

#[track_caller]
fn same(text: &str) {
    assert_eq!(reprint(text), text);
}

#[test]
fn reprints_never_forms() {
    for text in [
        "boolean",
        "Net.Connection",
        "Codec<number>",
        "Foo<A, B...>",
        "Guard<A...>",
        "Signal<>",
        "() -> ()",
        "(string) -> ()",
        "() -> (Player, string)",
        "(string, ...any) -> (...any)",
        "<T>((...any) -> T) -> T",
        "<A, B...>(A, B...) -> (B...)",
        "((number) -> ()) -> () -> ()",
        "() -> \"Degraded\" | \"Healthy\" | \"Outage\"",
        "() -> (number | string)?",
        "((Player) -> boolean)?",
        "(Player | {Player}, string) -> ()",
        "{ read Connected: boolean, Destroy: ({ read Connected: boolean }) -> () }",
        "{ [string]: { Qty: number } }",
        "{{ Score: number, Zone: string }}",
        "{ write X: number, read X: number | string }",
        "setmetatable<{string}, { __scribeSet: true }>",
        "(({ read Currency: string? } & ~string) | boolean)?",
        "~(number | string)",
        "{ [\"has space\"]: number, normal: string }",
        "(Player, string?, {}?) -> ()",
        "t1 where t1 = { Next: t1? }",
        "((t1) -> ()) -> () -> () where t1 = setmetatable<{ Add: (t1, number | string | t1) -> t1 }, { __unm: (t1) -> t1 }>",
        "t1 where t1 = { A: t2 } ; t2 = { B: t1 }",
        "(t1) -> t1 & ((number) -> string)",
        "*error-type*",
        "{ A: *error-type* }",
        "\"it\\'s\" | \"say \\\"hi\\\"\" | \"a\\nb\"",
        "typeof(script.Parent)",
        "(A, B)",
        "()",
        "unknown | never | any | nil",
        "~string?",
        "(A?) & B",
        "true | false",
    ] {
        same(text);
    }
}

#[test]
fn normalizes_other_forms() {
    // `--annotate` forms first, then Luau's other spellings.
    assert_eq!(
        reprint("(player:Player,options:{Force:boolean?,Timeout:number?}?)->(boolean)"),
        "(player: Player, options: { Force: boolean?, Timeout: number? }?) -> boolean"
    );
    assert_eq!(
        reprint("(x:{A:string}&negate<string>)->()"),
        "(x: { A: string } & ~string) -> ()"
    );
    assert_eq!(
        reprint("{Flow:'Source'|'Sink'?}"),
        "{ Flow: \"Source\" | \"Sink\"? }"
    );
    assert_eq!(reprint("()->(()->())"), "() -> () -> ()");
    assert_eq!(
        reprint("(...E&(''|string))->(Codec<E>)"),
        "(...E & (\"\" | string)) -> Codec<E>"
    );
    assert_eq!(
        reprint("{Add:(<Cycle>,<Cycle>|number)->(<Cycle>)}"),
        "{ Add: (<Cycle>, <Cycle> | number) -> <Cycle> }"
    );
    assert_eq!(reprint("{  }"), "{}");
    assert_eq!(
        reprint("{ @metatable { __index: T }, { x: number } }"),
        "setmetatable<{ x: number }, { __index: T }>"
    );
    assert_eq!(
        reprint("{ a: number; b: string, }"),
        "{ a: number, b: string }"
    );
    assert_eq!(reprint("| \"a\" | \"b\""), "\"a\" | \"b\"");
    assert_eq!(reprint("{ [number]: string }"), "{string}");
    assert_eq!(reprint("Foo<()>"), "Foo<>");
    assert_eq!(reprint("(...: number) -> ()"), "(...number) -> ()");
    assert_eq!(reprint("() -> (x: number)"), "() -> number");
    assert_eq!(reprint("Foo<(x: A, B)>"), "Foo<(A, B)>");
    assert_eq!(
        reprint("{\n    read A: (x: number) -> (),\n    B: string\n}"),
        "{ read A: (x: number) -> (), B: string }"
    );
}

#[test]
fn keeps_precedence() {
    // A return runs to the end; `?` binds tighter than `|`, and `~` tighter than `?`.
    let ty = parse("(A) -> B | C").unwrap();
    assert!(matches!(&ty, Type::Function(f) if matches!(f.returns.types[..], [Type::Union(_)])));
    let ty = parse("((A) -> B) | C").unwrap();
    assert!(matches!(&ty, Type::Union(m) if matches!(m[0], Type::Function(_))));
    let ty = parse("A | B?").unwrap();
    assert!(matches!(&ty, Type::Union(m) if matches!(m[1], Type::Optional(_))));
    let ty = parse("~A?").unwrap();
    assert!(matches!(&ty, Type::Optional(inner) if matches!(**inner, Type::Negation(_))));
    same("A | (B | C)");
}

#[test]
fn reads_packs_and_names() {
    let ty = parse("<T, U...>(self: Foo, name: string, ...number) -> (T, U...)").unwrap();
    let f = ty.as_function().unwrap();
    assert_eq!(f.generics, ["T", "U..."]);
    assert_eq!(f.params[0].name.as_deref(), Some("self"));
    assert_eq!(f.params[1].name.as_deref(), Some("name"));
    assert_eq!(
        f.variadic,
        Some(Tail::Variadic(Box::new(Type::name("number"))))
    );
    assert_eq!(f.returns.types, [Type::name("T")]);
    assert_eq!(f.returns.tail, Some(Tail::Generic("U".to_owned())));
    let ty = parse("Foo<(A, B), C...>").unwrap();
    let Type::Name { args, .. } = &ty else {
        panic!()
    };
    assert!(matches!(&args[0], Type::Pack(p) if p.types.len() == 2));
    assert!(matches!(&args[1], Type::Pack(p) if p.tail == Some(Tail::Generic("C".to_owned()))));
}

#[test]
fn reads_truncated_text() {
    let ty = parse("{ A: number, B: ... *TRUNCATED*").unwrap();
    assert_eq!(ty.to_string(), "{ A: number, B: ... *TRUNCATED* }");
    assert!(ty.has_placeholder());
    let ty = parse("(Player, { read Name: string, X: boolean... *TRUNCATED*").unwrap();
    assert!(matches!(ty, Type::Truncated(_)));
    assert_eq!(
        ty.to_string(),
        "(Player, { read Name: string, X: boolean })... *TRUNCATED*"
    );
    let ty = parse("\"a\" | \"b\"... *TRUNCATED*").unwrap();
    assert_eq!(reprint(&ty.to_string()), "\"a\" | \"b\"... *TRUNCATED*");
}

#[test]
fn rejects_broken_text() {
    for text in [
        "",
        "(",
        "{ A: }",
        "number number",
        "(A, B) | C",
        "Foo<A",
        "\"open",
        "<T>(T)",
        "123",
    ] {
        assert!(parse(text).is_err(), "{text}");
    }
    let deep = format!("{}number{}", "{".repeat(400), "}".repeat(400));
    assert!(parse(&deep).is_err());
}

#[test]
fn deep_types_fit_a_small_stack() {
    // 1 MB, the main thread's stack on Windows, in a debug build.
    let nested = |depth: usize| {
        format!(
            "{}number{}",
            "{ a: (".repeat(depth),
            ") -> () }".repeat(depth)
        )
    };
    std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || {
            let text = nested(40);
            assert_eq!(parse(&text).unwrap().to_string(), text);
            assert_eq!(merge_names(&text, &text), text);
            assert!(
                resugar(&text, &aliases(&[("{ a: (number) -> () }", "A")])).contains("(A) -> ()")
            );
            let error = parse(&nested(1000)).unwrap_err();
            assert_eq!(error.message, "the type is nested too deeply");
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn reports_placeholders_and_functions() {
    assert!(parse("{ A: *error-type* }").unwrap().has_placeholder());
    assert!(parse("(<Cycle>) -> ()").unwrap().has_placeholder());
    assert!(!parse("(number) -> ()").unwrap().has_placeholder());
    assert!(parse("() -> () where t1 = {}").unwrap().is_function());
    assert!(!parse("((A) -> B) & ((C) -> D)").unwrap().is_function());
    assert!(!parse("((A) -> B)?").unwrap().is_function());
}

#[test]
fn merges_names() {
    assert_eq!(
        merge_names(
            "(Player, { Force: boolean?, Timeout: number? }?) -> boolean",
            "(player:Player,options:{Force:boolean?,Timeout:number?}?)->(boolean)"
        ),
        "(player: Player, options: { Force: boolean?, Timeout: number? }?) -> boolean"
    );
    assert_eq!(
        merge_names(
            "((Player, { read A: number }, GuardContext) -> boolean) -> Connection",
            "(guard:(player:Player,data:{A:number},context:{Event:string})->(boolean))->({Connected:boolean})"
        ),
        "(guard: (player: Player, data: { read A: number }, context: GuardContext) -> boolean) -> Connection"
    );
    assert_eq!(
        merge_names(
            "(((number) -> ()) | string)?",
            "string|((value:number)->())|nil"
        ),
        "(((value: number) -> ()) | string)?"
    );
    assert_eq!(
        merge_names(
            "{ read Changed: ((number, number) -> ()) -> () -> () }",
            "{Changed:(callback:(newValue:number,oldValue:number)->())->(()->())}"
        ),
        "{ read Changed: (callback: (newValue: number, oldValue: number) -> ()) -> () -> () }"
    );
    assert_eq!(
        merge_names(
            "setmetatable<{ Pow: (any, number) -> any }, { __scribeBig: true }>",
            "{Pow:(self:any,n:number)->(any)}"
        ),
        "setmetatable<{ Pow: (self: any, n: number) -> any }, { __scribeBig: true }>"
    );
    assert_eq!(
        merge_names(
            "((t1) -> ()) -> () -> () where t1 = { Next: t1 }",
            "(callback:(value:{Next:<Cycle>})->())->(()->())"
        ),
        "(callback: (value: t1) -> ()) -> () -> () where t1 = { Next: t1 }"
    );
    assert_eq!(
        merge_names(
            "((Player, Vector3) -> ()) -> ()",
            "(callback:(player:Player,Vector3)->())->()"
        ),
        "(callback: (player: Player, Vector3) -> ()) -> ()"
    );
    assert_eq!(
        merge_names("(number, string) -> ()", "(a:number)->()"),
        "(number, string) -> ()"
    );
    assert_eq!(
        merge_names(
            "(string, ...any) -> (...any)",
            "(name:string,...any)->(...any)"
        ),
        "(name: string, ...any) -> (...any)"
    );
    assert_eq!(
        merge_names("(Player) -> (", "(p:Player)->()"),
        "(Player) -> ("
    );
}

fn aliases(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(e, n)| (e.to_string(), n.to_string()))
        .collect()
}

#[test]
fn resugars_on_trees() {
    let connection = "{ read Connected: boolean, Destroy: ({ read Connected: boolean }) -> (), Disconnect: ({ read Connected: boolean }) -> () }";
    let table = aliases(&[
        (connection, "Connection"),
        (
            "{ read Event: string, read LastAccepted: number, read Now: number }",
            "GuardContext",
        ),
        ("\"Always\" | \"Auto\" | \"Never\"", "BroadcastPolicy"),
        ("number", "Score"),
        ("number | string", "PathSegment"),
    ]);
    let ty = format!(
        "((Player, string, {{ read Event: string, read LastAccepted: number, read Now: number }}) -> boolean) -> {connection}"
    );
    assert_eq!(
        resugar(&ty, &table),
        "((Player, string, GuardContext) -> boolean) -> Connection"
    );
    assert_eq!(
        resugar("(\"Always\" | \"Auto\" | \"Never\")?", &table),
        "BroadcastPolicy?"
    );
    assert_eq!(
        resugar("(number) -> number | string", &table),
        "(number) -> number | string"
    );
    // Members are sorted again, as Luau prints them.
    assert_eq!(
        resugar(&format!("boolean | {connection}"), &table),
        "Connection | boolean"
    );
    let group = format!("{{ Name: string, OnAdded: (() -> ()) -> {connection} }}");
    let table = aliases(&[(&group, "Group"), (connection, "Connection")]);
    assert_eq!(
        resugar(
            "({ Name: string, OnAdded: (() -> ()) -> Connection }) -> ()",
            &table
        ),
        "(Group) -> ()"
    );
    let table = aliases(&[("t1 where t1 = { Next: t1? }", "List")]);
    assert_eq!(
        resugar("(t2) -> t2 where t2 = { Next: t2? }", &table),
        "(List) -> List"
    );
    let table = aliases(&[("{ a: number }", "A")]);
    assert_eq!(resugar("({ a: number }", &table), "(A");
}

#[test]
fn aliases_parse_once_for_many_types() {
    let set = Aliases::new(&aliases(&[
        ("{ read X: number, read Y: number }", "Point"),
        ("t1 where t1 = { Next: t1? }", "List"),
        ("{ broken", "Broken"),
        ("", "Empty"),
    ]));
    assert_eq!(
        set.resugar("({ read X: number, read Y: number }) -> ()"),
        "(Point) -> ()"
    );
    assert_eq!(set.resugar("{ read X: number, read Y: number }?"), "Point?");
    // Expansions that do not parse are replaced as text after the tree is printed.
    assert_eq!(set.resugar("({ broken) -> ()"), "(Broken) -> ()");
    let mut tree =
        parse("(t1) -> { read X: number, read Y: number } where t1 = { Next: t1? }").unwrap();
    set.resugar_tree(&mut tree);
    assert_eq!(tree.to_string(), "(List) -> Point");
    assert_eq!(set.resugar("number"), "number");
}

#[test]
fn resugars_cycles_however_they_are_cut() {
    // Each text binds the cycles of the same type, or of a near miss, differently.
    let set = Aliases::new(&aliases(&[(
        "t1 where t1 = { Add: (t1, number | t1) -> t1, Neg: (t1) -> t1, Value: number }",
        "Big",
    )]));
    let same_names =
        "(t5) -> t5 where t5 = { Add: (t5, number | t5) -> t5, Neg: (t5) -> t5, Value: number }";
    assert_eq!(set.resugar(same_names), "(Big) -> Big");
    assert_eq!(
        set.resugar("t1 where t1 = (t2, number | t2) -> t2 ; t2 = { Add: t1, Neg: (t2) -> t2, Value: number }"),
        "(Big, number | Big) -> Big"
    );
    assert_eq!(
        set.resugar("t2 where t1 = { Add: (t1, number | t1) -> t1, Neg: t2, Value: number } ; t2 = (t1) -> t1"),
        "(Big) -> Big"
    );
    let body = "{ Add: (t1, number | t1) -> t1, Neg: (t1) -> t1, Value: number }";
    assert_eq!(set.resugar(&format!("{body} where t1 = {body}")), "Big");
    for other in [
        "t1 where t1 = { Add: (t1, string | t1) -> t1, Neg: (t1) -> t1, Value: number }",
        "t2 where t1 = { Add: (t1, number | t1) -> t1, Neg: t2, Value: number } ; t2 = (t1, t1) -> t1",
    ] {
        assert_eq!(set.resugar(other), other);
    }

    let set = Aliases::new(&aliases(&[(
        "{ Get: () -> t1, Name: string } where t1 = { Back: t1, Size: number }",
        "Node",
    )]));
    assert_eq!(
        set.resugar(
            "(Player) -> { Get: () -> t2, Name: string } where t2 = { Back: t2, Size: number }"
        ),
        "(Player) -> Node"
    );
    assert_eq!(
        set.resugar(
            "(t1) -> { Get: () -> t1, Name: string } where t1 = { Back: t1, Size: number }"
        ),
        "(t1) -> Node where t1 = { Back: t1, Size: number }"
    );
    let other =
        "t1 where t1 = { Get: () -> t2, Name: string } ; t2 = { Back: t2, Size: number, Up: t1 }";
    assert_eq!(set.resugar(other), other);
}

#[test]
fn matches_whole_unions_only() {
    let set = Aliases::new(&aliases(&[
        ("\"A\" | \"B\"", "AB"),
        ("\"Degraded\" | \"Healthy\" | \"Outage\"", "Status"),
        ("\"Degraded\" | \"Healthy\" | \"Starting\"", "BoardStatus"),
    ]));
    assert_eq!(
        set.resugar("\"A\" | \"B\" | \"C\""),
        "\"A\" | \"B\" | \"C\""
    );
    assert_eq!(set.resugar("(\"A\" | \"B\")?"), "AB?");
    assert_eq!(set.resugar("(\"A\" | \"B\", number)"), "(AB, number)");
    // Aliases that share members stay apart.
    assert_eq!(
        set.resugar(
            "{ read A: \"Degraded\" | \"Healthy\" | \"Outage\", read B: \"Degraded\" | \"Healthy\" | \"Starting\" }"
        ),
        "{ read A: Status, read B: BoardStatus }"
    );
    assert_eq!(
        set.resugar("Signal<\"Degraded\" | \"Healthy\" | \"Outage\", \"Degraded\" | \"Healthy\" | \"Outage\">"),
        "Signal<Status, Status>"
    );
}

#[test]
fn renders_signatures() {
    let sig = |name, ty, drop| signature(name, ty, drop);
    assert_eq!(
        sig(
            "Client.WaitReady",
            "(timeout: number?) -> (boolean, WaitReadyFailure?)",
            false
        )
        .as_deref(),
        Some("Client.WaitReady(timeout: number?): (boolean, WaitReadyFailure?)")
    );
    assert_eq!(
        sig("Guards.Configure", "(options: Settings) -> ()", false).as_deref(),
        Some("Guards.Configure(options: Settings)")
    );
    assert_eq!(
        sig("Guards.All", "<A...>(...Guard<A...>) -> Guard<A...>", false).as_deref(),
        Some("Guards.All<A...>(...: Guard<A...>): Guard<A...>")
    );
    assert_eq!(
        sig("Group:Count", "(self: Group) -> number", true).as_deref(),
        Some("Group:Count(): number")
    );
    assert_eq!(
        sig(
            "Server.FireList",
            "(players: {Player}, string, boolean) -> ()",
            false
        )
        .as_deref(),
        Some("Server.FireList(players: {Player}, string, boolean)")
    );
    assert_eq!(
        sig("F", "(A...) -> (...any)", false).as_deref(),
        Some("F(...: A...): (...any)")
    );
    assert_eq!(
        sig("F", "() -> (number) -> ()", false).as_deref(),
        Some("F(): (number) -> ()")
    );
    assert_eq!(
        sig("V.Get", "() -> t1 where t1 = { Next: t1 }", false).as_deref(),
        Some("V.Get(): t1 where t1 = { Next: t1 }")
    );
    assert_eq!(
        sig(
            "Server.Flush",
            "(player:Player,options:{Force:boolean?}?)->(boolean)",
            false
        )
        .as_deref(),
        Some("Server.Flush(player: Player, options: { Force: boolean? }?): boolean")
    );
    for ty in [
        "number",
        "((A) -> B) & ((C) -> D)",
        "((A) -> B)?",
        "(A) -> (",
        "() -> ()... *TRUNCATED*",
    ] {
        assert_eq!(sig("X", ty, false), None, "{ty}");
    }
}

/// A tiny deterministic generator for random trees (xorshift).
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }

    /// A tree in the form the parser gives: no one-member unions, no one-type packs.
    fn ty(&mut self, depth: u32) -> Type {
        if depth == 0 || self.below(3) == 0 {
            return match self.below(7) {
                0 => Type::String(
                    self.pick(&["Ok", "it's", "a\"b", "", "tab\there", "\u{1}5", "ü"])
                        .to_owned(),
                ),
                1 => Type::Boolean(self.below(2) == 0),
                2 => Type::Placeholder(self.pick(&["*error-type*", "<Cycle>"]).to_owned()),
                3 => Type::Typeof("script.Parent".to_owned()),
                4 => Type::Table(Vec::new()),
                _ => Type::name(self.pick(&[
                    "number",
                    "nil",
                    "Player",
                    "Net.Connection",
                    "t1",
                    "read",
                    "where",
                ])),
            };
        }
        let next = depth - 1;
        match self.below(9) {
            0 => {
                let args = (0..1 + self.below(2)).map(|_| self.arg(next)).collect();
                Type::Name {
                    name: self
                        .pick(&["Codec", "setmetatable", "Net.Signal"])
                        .to_owned(),
                    args,
                }
            }
            1 => Type::Table(
                (0..1 + self.below(3))
                    .map(|_| {
                        let access =
                            [Access::ReadWrite, Access::Read, Access::Write][self.below(3)];
                        if self.below(4) == 0 {
                            // `["x"]: T` is a field, as in Luau, so no string keys here.
                            let key = match self.ty(next) {
                                Type::String(_) => Type::name("string"),
                                key => key,
                            };
                            Entry::Indexer {
                                access,
                                key,
                                value: self.ty(next),
                            }
                        } else {
                            let key = self
                                .pick(&["A", "read", "write", "has space", "", "_x1"])
                                .to_owned();
                            Entry::Prop {
                                access,
                                key,
                                ty: self.ty(next),
                            }
                        }
                    })
                    .collect(),
            ),
            2 | 3 => Type::Function(Box::new(self.function(next))),
            4 => Type::Union((0..2 + self.below(2)).map(|_| self.ty(next)).collect()),
            5 => Type::Intersection((0..2 + self.below(2)).map(|_| self.ty(next)).collect()),
            6 => Type::Optional(Box::new(self.ty(next))),
            7 => Type::Negation(Box::new(self.ty(next))),
            _ => Type::Table(vec![Entry::Indexer {
                access: Access::ReadWrite,
                key: Type::name("number"),
                value: self.ty(next),
            }]),
        }
    }

    fn function(&mut self, depth: u32) -> Function {
        let generics = ["T", "U..."][..self.below(3)]
            .iter()
            .map(|g| g.to_string())
            .collect();
        let params = (0..self.below(4))
            .map(|_| Param {
                name: (self.below(2) == 0)
                    .then(|| self.pick(&["x", "self", "callback"]).to_owned()),
                ty: self.ty(depth),
            })
            .collect();
        let variadic = self.tail(depth);
        let returns = Pack {
            types: (0..self.below(3)).map(|_| self.ty(depth)).collect(),
            tail: self.tail(depth),
        };
        Function {
            generics,
            params,
            variadic,
            returns,
        }
    }

    fn tail(&mut self, depth: u32) -> Option<Tail> {
        match self.below(4) {
            0 => Some(Tail::Variadic(Box::new(self.ty(depth)))),
            1 => Some(Tail::Generic("U".to_owned())),
            _ => None,
        }
    }

    /// A generic argument: a type, or a pack of any shape but one type alone.
    fn arg(&mut self, depth: u32) -> Type {
        if self.below(4) > 0 {
            return self.ty(depth);
        }
        let mut pack = Pack {
            types: (0..self.below(3)).map(|_| self.ty(depth)).collect(),
            tail: self.tail(depth),
        };
        if pack.types.len() == 1 && pack.tail.is_none() {
            pack.types.push(Type::name("number"));
        }
        Type::Pack(pack)
    }
}

#[test]
fn random_trees_print_and_parse_back() {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    for _ in 0..4000 {
        let mut tree = random.ty(4);
        match random.below(8) {
            0 => {
                tree = Type::Cycle {
                    body: Box::new(tree),
                    bindings: vec![("t1".to_owned(), random.ty(3))],
                }
            }
            1 => tree = Type::Truncated(Box::new(tree)),
            _ => {}
        }
        let printed = tree.to_string();
        let parsed = parse(&printed).unwrap_or_else(|e| panic!("{printed}\n{e}\n{tree:?}"));
        assert_eq!(parsed, tree, "{printed}");
    }
}
