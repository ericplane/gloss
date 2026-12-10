use crate::*;

fn block_at(text: &str, first_line: usize) -> DocBlock {
    parse(&RawComment {
        kind: CommentKind::Block { level: 1 },
        text,
        first_line,
    })
}

/// A tab-indented `--[=[` block on line 1: body line `i` is file line `i + 2`.
fn tabbed(lines: &[&str]) -> DocBlock {
    let mut text = String::from("\n");
    for line in lines {
        if !line.is_empty() {
            text.push('\t');
            text.push_str(line);
        }
        text.push('\n');
    }
    block_at(&text, 1)
}

/// The single tag on a one-line block body.
fn tag(line: &str) -> TagKind {
    let parsed = tabbed(&[line]);
    assert_eq!(parsed.tags.len(), 1, "{line}: {parsed:#?}");
    parsed.tags[0].kind.clone()
}

fn line_comment(kind: CommentKind, text: &str, first_line: usize) -> DocBlock {
    parse(&RawComment {
        kind,
        text,
        first_line,
    })
}

fn kinds(block: &DocBlock) -> Vec<ProblemKind> {
    block.problems.iter().map(|problem| problem.kind).collect()
}

fn lines_of(block: &DocBlock) -> Vec<usize> {
    block.tags.iter().map(|tag| tag.line).collect()
}

fn s(text: &str) -> String {
    text.to_owned()
}

fn some(text: &str) -> Option<String> {
    Some(text.to_owned())
}

fn param(name: &str, ty: Option<&str>, desc: Option<&str>) -> TagKind {
    TagKind::Param {
        name: s(name),
        ty: ty.map(s),
        desc: desc.map(s),
    }
}

#[test]
fn marker_tags() {
    for (text, kind) in [
        ("@yields", TagKind::Yields),
        ("@server", TagKind::Server),
        ("@client", TagKind::Client),
        ("@plugin", TagKind::Plugin),
        ("@private", TagKind::Private),
        ("@ignore", TagKind::Ignore),
        ("@readonly", TagKind::Readonly),
        ("@unreleased", TagKind::Unreleased),
    ] {
        assert_eq!(tag(text), kind);
        assert!(tabbed(&[text]).problems.is_empty(), "{text}");
    }
}

#[test]
fn marker_text_is_ignored_and_reported() {
    let parsed = tabbed(&["@yields until the player loads"]);
    assert_eq!(parsed.tags[0].kind, TagKind::Yields);
    assert_eq!(kinds(&parsed), [ProblemKind::IgnoredText]);
    assert_eq!(parsed.problems[0].line, 2);
}

#[test]
fn tags_whose_argument_is_the_whole_line() {
    assert_eq!(tag("@class Signal"), TagKind::Class(s("Signal")));
    assert_eq!(tag("@within Server"), TagKind::Within(s("Server")));
    assert_eq!(tag("@function Define"), TagKind::Function(s("Define")));
    assert_eq!(tag("@method Connect"), TagKind::Method(s("Connect")));
    assert_eq!(tag("@interface Bundle"), TagKind::Interface(s("Bundle")));
    assert_eq!(tag("@since v1.2.3"), TagKind::Since(s("v1.2.3")));
    assert_eq!(
        tag("@tag Declarator options"),
        TagKind::Tag(s("Declarator options"))
    );
    assert_eq!(tag("@__index prototype"), TagKind::Index(s("prototype")));
    assert_eq!(tag("@class My Class"), TagKind::Class(s("My Class")));
    assert_eq!(tag("@within   Server  "), TagKind::Within(s("Server")));
}

#[test]
fn prop_and_type() {
    assert_eq!(
        tag("@prop Version string"),
        TagKind::Prop {
            name: s("Version"),
            ty: some("string")
        }
    );
    assert_eq!(
        tag("@type Flags { string }"),
        TagKind::Type {
            name: s("Flags"),
            ty: some("{ string }")
        }
    );
    assert_eq!(
        tag(r#"@type MapKeyType "integer" | "string""#),
        TagKind::Type {
            name: s("MapKeyType"),
            ty: some(r#""integer" | "string""#)
        }
    );
    // A generic name keeps its spaces.
    assert_eq!(
        tag("@type ClientData<T, S = any> BuildClientDataType<T, S>"),
        TagKind::Type {
            name: s("ClientData<T, S = any>"),
            ty: some("BuildClientDataType<T, S>")
        }
    );
    // `@prop` has no description.
    assert_eq!(
        tag("@prop Name string -- the name"),
        TagKind::Prop {
            name: s("Name"),
            ty: some("string -- the name")
        }
    );
}

#[test]
fn prop_and_type_without_a_type_are_kept() {
    for line in ["@type BigValue", "@prop Ready"] {
        let parsed = tabbed(&["@within Scribe", line]);
        assert_eq!(parsed.tags.len(), 2, "{line}");
        assert_eq!(kinds(&parsed), [ProblemKind::NotMoonwave], "{line}");
        assert_eq!(parsed.problems[0].line, 3);
    }
    assert_eq!(
        tag("@type BigValue"),
        TagKind::Type {
            name: s("BigValue"),
            ty: None
        }
    );
}

#[test]
fn param_forms() {
    assert_eq!(
        tag("@param name string"),
        param("name", Some("string"), None)
    );
    assert_eq!(
        tag("@param name string -- The name"),
        param("name", Some("string"), Some("The name"))
    );
    assert_eq!(
        tag("@param name -- Only a description"),
        param("name", None, Some("Only a description"))
    );
    assert_eq!(tag("@param name"), param("name", None, None));
    assert_eq!(
        tag("@param timeout? number"),
        param("timeout?", Some("number"), None)
    );
    assert_eq!(tag("@param ... any"), param("...", Some("any"), None));
    // An empty description is no description.
    assert_eq!(
        tag("@param name string --"),
        param("name", Some("string"), None)
    );
}

#[test]
fn return_forms() {
    assert_eq!(
        tag("@return boolean"),
        TagKind::Return {
            ty: some("boolean"),
            desc: None
        }
    );
    assert_eq!(
        tag("@return boolean -- true once ready"),
        TagKind::Return {
            ty: some("boolean"),
            desc: some("true once ready")
        }
    );
    // A single dash is not a separator.
    assert_eq!(
        tag("@return Module - Returns the new Module!"),
        TagKind::Return {
            ty: some("Module - Returns the new Module!"),
            desc: None
        }
    );
}

#[test]
fn return_with_only_a_description() {
    let parsed = tabbed(&["@return -- the player"]);
    assert_eq!(
        parsed.tags[0].kind,
        TagKind::Return {
            ty: None,
            desc: some("the player")
        }
    );
    assert_eq!(kinds(&parsed), [ProblemKind::NotMoonwave]);
}

#[test]
fn multiple_returns_and_errors_are_kept_in_order() {
    let parsed = tabbed(&[
        "@within Module",
        "@function get",
        "@return number -- Some number",
        "@return number",
        r#"@error "Bad" -- This can error with the text Bad."#,
        "@error Error<F> -- Or with an Error object.",
    ]);
    assert!(parsed.problems.is_empty(), "{:#?}", parsed.problems);
    let returns: Vec<_> = parsed.returns().map(|r| (r.ty, r.desc)).collect();
    assert_eq!(
        returns,
        [
            (Some("number"), Some("Some number")),
            (Some("number"), None)
        ]
    );
    assert_eq!(
        parsed.tags[4].kind,
        TagKind::Error {
            ty: s(r#""Bad""#),
            desc: some("This can error with the text Bad.")
        }
    );
    assert_eq!(
        parsed.tags[5].kind,
        TagKind::Error {
            ty: s("Error<F>"),
            desc: some("Or with an Error object.")
        }
    );
}

#[test]
fn deprecated_forms() {
    let deprecated = |version: Option<&str>, desc: Option<&str>| TagKind::Deprecated {
        version: version.map(s),
        desc: desc.map(s),
    };
    assert_eq!(
        tag("@deprecated v2 -- Use `goodFunction` instead."),
        deprecated(Some("v2"), Some("Use `goodFunction` instead."))
    );
    assert_eq!(tag("@deprecated v1.2"), deprecated(Some("v1.2"), None));
    assert_eq!(tag("@deprecated -- Use x"), deprecated(None, Some("Use x")));
    // Without `--`, all of it is the version.
    assert_eq!(
        tag("@deprecated Use Foo instead"),
        deprecated(Some("Use Foo instead"), None)
    );
    // Moonwave wants text after `@deprecated`.
    let bare = tabbed(&["@deprecated"]);
    assert_eq!(bare.tags[0].kind, deprecated(None, None));
    assert_eq!(kinds(&bare), [ProblemKind::NotMoonwave]);
    assert!(tabbed(&["@deprecated "]).problems.is_empty());
}

#[test]
fn external() {
    assert_eq!(
        tag("@external Promise https://eryn.io/roblox-lua-promise/api/Promise"),
        TagKind::External {
            name: s("Promise"),
            url: s("https://eryn.io/roblox-lua-promise/api/Promise")
        }
    );
}

#[test]
fn unknown_tags_are_kept() {
    assert_eq!(
        tag("@what asdfs"),
        TagKind::Unknown {
            name: s("what"),
            rest: s("asdfs")
        }
    );
    assert_eq!(
        tag("@huh"),
        TagKind::Unknown {
            name: s("huh"),
            rest: s("")
        }
    );
    // Tag names are case-sensitive, and the index tag is `@__index`.
    assert_eq!(tag("@Param x number").name(), "Param");
    assert_eq!(tag("@index proto").name(), "index");
    assert_eq!(tag("@").name(), "");
    assert!(tabbed(&["@huh"]).problems.is_empty());
}

#[test]
fn missing_arguments_drop_the_tag() {
    for line in [
        "@class",
        "@within",
        "@function",
        "@method",
        "@interface",
        "@since",
        "@tag",
        "@__index",
        "@prop",
        "@type",
        "@field",
        "@param",
        "@param -- just a description",
        "@return",
        "@return --",
        "@error",
        "@error -- no type",
        "@external",
        "@external Promise",
    ] {
        let parsed = tabbed(&[line]);
        assert!(parsed.tags.is_empty(), "{line}: {parsed:#?}");
        assert_eq!(kinds(&parsed), [ProblemKind::MissingArgument], "{line}");
        assert_eq!(parsed.problems[0].line, 2, "{line}");
    }
}

#[test]
fn tab_after_a_tag_name() {
    let parsed = tabbed(&["@param\tx number"]);
    assert_eq!(parsed.tags[0].kind, param("x", Some("number"), None));
    assert_eq!(kinds(&parsed), [ProblemKind::NotMoonwave]);
    // Trailing whitespace is not a separator.
    assert!(tabbed(&["@server\t"]).problems.is_empty());
}

#[test]
fn interface_fields() {
    let parsed = tabbed(&[
        "@interface FloatMeta",
        "@within Scribe",
        ".Min number? -- lowest accepted value; a write below it clamps",
        r#".Precision (number | "f32")? -- opt in to a narrower wire form"#,
        "@field ID number -- The @field tag is equivalent to the dot-syntax.",
        ".Types { DefineHash: string }? -- The `<Define>.types` module (`signet types --luau`).",
        "@tag Declarator options",
        "The options table for [Scribe.Number].",
    ]);
    assert!(parsed.problems.is_empty(), "{:#?}", parsed.problems);
    let field = |name: &str, ty: &str, desc: &str| TagKind::Field {
        name: s(name),
        ty: some(ty),
        desc: some(desc),
    };
    assert_eq!(
        parsed.tags[2].kind,
        field(
            "Min",
            "number?",
            "lowest accepted value; a write below it clamps"
        )
    );
    assert_eq!(
        parsed.tags[3].kind,
        field(
            "Precision",
            r#"(number | "f32")?"#,
            "opt in to a narrower wire form"
        )
    );
    assert_eq!(
        parsed.tags[4].kind,
        field(
            "ID",
            "number",
            "The @field tag is equivalent to the dot-syntax."
        )
    );
    assert_eq!(
        parsed.tags[5].kind,
        field(
            "Types",
            "{ DefineHash: string }?",
            "The `<Define>.types` module (`signet types --luau`)."
        )
    );
    assert_eq!(parsed.description, "The options table for [Scribe.Number].");
    assert_eq!(parsed.declared_kind(), Some(DeclaredKind::Interface));
}

#[test]
fn field_without_a_type() {
    let parsed = tabbed(&["@interface I", "@within A", ".Name -- the name"]);
    assert_eq!(
        parsed.tags[2].kind,
        TagKind::Field {
            name: s("Name"),
            ty: None,
            desc: some("the name")
        }
    );
    assert_eq!(kinds(&parsed), [ProblemKind::NotMoonwave]);
}

#[test]
fn dot_lines_that_are_not_fields_are_prose() {
    let parsed = tabbed(&[
        "@within A",
        "...and so on.",
        ".5 seconds by default.",
        ".[number] string",
    ]);
    assert_eq!(parsed.description, "...and so on.\n.5 seconds by default.");
    assert_eq!(
        kinds(&parsed),
        [ProblemKind::NotMoonwave, ProblemKind::NotMoonwave]
    );
    assert_eq!(
        parsed.tags[1].kind,
        TagKind::Field {
            name: s("[number]"),
            ty: some("string"),
            desc: None
        }
    );
}

#[test]
fn description_separator() {
    assert_eq!(
        tag("@param x number--desc"),
        param("x", Some("number"), Some("desc"))
    );
    assert_eq!(
        tag("@param x number -- a -- b"),
        param("x", Some("number"), Some("a -- b"))
    );
    assert_eq!(
        tag("@param x number - not a description"),
        param("x", Some("number - not a description"), None)
    );
    // `->` is not a separator.
    assert_eq!(
        tag("@param fn (number) -> () -- called later"),
        param("fn", Some("(number) -> ()"), Some("called later"))
    );
    assert_eq!(
        tag("@param x string -- the player's -- name"),
        param("x", Some("string"), Some("the player's -- name"))
    );
}

#[test]
fn separator_skips_string_literals() {
    assert_eq!(
        tag(r#"@error "--bad" -- when it is bad"#),
        TagKind::Error {
            ty: s(r#""--bad""#),
            desc: some("when it is bad")
        }
    );
    assert_eq!(
        tag(r#"@param sep '--' | "->" -- the separator"#),
        param("sep", Some(r#"'--' | "->""#), Some("the separator"))
    );
    assert_eq!(
        tag(r#"@param s "a\"--b" -- escaped quote"#),
        param("s", Some(r#""a\"--b""#), Some("escaped quote"))
    );
    // An apostrophe inside a word does not open a literal.
    assert_eq!(
        tag("@param x don't -- desc"),
        param("x", Some("don't"), Some("desc"))
    );
    // An unclosed literal falls back to the first `--`.
    assert_eq!(
        tag(r#"@error "oops -- desc"#),
        TagKind::Error {
            ty: s(r#""oops"#),
            desc: some("desc")
        }
    );
}

#[test]
fn nasty_types() {
    for (line, name, ty) in [
        (
            "@param callback (...any) -> ()",
            "callback",
            "(...any) -> ()",
        ),
        ("@param f <T>(value: T) -> T?", "f", "<T>(value: T) -> T?"),
        (
            "@param map { [string]: (number, string) -> boolean }",
            "map",
            "{ [string]: (number, string) -> boolean }",
        ),
        (
            "@param el Roact.Element<{ oh_no: string -> coroutine }>",
            "el",
            "Roact.Element<{ oh_no: string -> coroutine }>",
        ),
        (
            r#"@param mode "Live" | "Mock" | "NoSave""#,
            "mode",
            r#""Live" | "Mock" | "NoSave""#,
        ),
        (
            "@param r { read Ok: true, read Value: T } | { read Ok: false, read Error: string }",
            "r",
            "{ read Ok: true, read Value: T } | { read Ok: false, read Error: string }",
        ),
        (
            "@param at ((player: Player) -> Vector3?)?",
            "at",
            "((player: Player) -> Vector3?)?",
        ),
        (
            "@param s typeof(Scribe) & <T, S>(options: ScribeOptions<T, S>) -> Bundle<T, S>",
            "s",
            "typeof(Scribe) & <T, S>(options: ScribeOptions<T, S>) -> Bundle<T, S>",
        ),
        (
            "@param pair () -> (number, string)",
            "pair",
            "() -> (number, string)",
        ),
        ("@param rest ...number", "rest", "...number"),
        ("@param a A A A", "a", "A A A"),
    ] {
        assert_eq!(tag(line), param(name, Some(ty), None), "{line}");
    }
    assert_eq!(
        tag("@return (boolean, string?) -- ok, then the reason"),
        TagKind::Return {
            ty: some("(boolean, string?)"),
            desc: some("ok, then the reason")
        }
    );
    assert_eq!(
        tag("@return <D>(player: Player, data: D?) -> Ticket<D> -- a factory"),
        TagKind::Return {
            ty: some("<D>(player: Player, data: D?) -> Ticket<D>"),
            desc: some("a factory")
        }
    );
}

#[test]
fn tags_inside_code_fences_are_text() {
    let parsed = tabbed(&[
        "@within Net",
        "Example:",
        "```lua",
        "@native",
        "@param x number",
        ".field thing",
        "```",
        "@param y string",
    ]);
    assert_eq!(
        parsed
            .tags
            .iter()
            .map(|t| t.kind.name())
            .collect::<Vec<_>>(),
        ["within", "param"]
    );
    assert_eq!(parsed.tags[1].line, 9);
    assert_eq!(
        parsed.description,
        "Example:\n```lua\n@native\n@param x number\n.field thing\n```"
    );
    assert_eq!(
        parsed
            .problems
            .iter()
            .map(|p| (p.line, p.kind))
            .collect::<Vec<_>>(),
        [
            (5, ProblemKind::NotMoonwave),
            (6, ProblemKind::NotMoonwave),
            (7, ProblemKind::NotMoonwave)
        ]
    );
}

#[test]
fn tilde_fences_and_longer_fences() {
    let parsed = tabbed(&["~~~", "@param x number", "~~~~", "@param y number"]);
    assert_eq!(parsed.tags.len(), 1);
    // A ``` line does not close a ```` fence.
    let parsed = tabbed(&[
        "````md",
        "```",
        "@param x number",
        "```",
        "````",
        "@param y number",
    ]);
    assert_eq!(parsed.params().map(|p| p.name).collect::<Vec<_>>(), ["y"]);
    // A ~~~ line does not close a ``` fence.
    let parsed = tabbed(&["```", "~~~", "@param x number", "```"]);
    assert!(parsed.tags.is_empty());
}

#[test]
fn indented_fences_and_inline_code() {
    // A fence opened deeper than the base still hides tags.
    let parsed = tabbed(&["- Item:", "  ```lua", "@param x number", "  ```"]);
    assert!(parsed.tags.is_empty());
    // A backtick in the info string makes this inline code.
    let parsed = tabbed(&["``` `x` ```", "@param x number"]);
    assert_eq!(parsed.tags.len(), 1);
    assert!(parsed.problems.is_empty());
}

#[test]
fn unclosed_fence_does_not_hide_tags() {
    let parsed = tabbed(&["Text", "```lua", "local x = 1", "@param x number"]);
    assert_eq!(parsed.tags.len(), 1);
    assert_eq!(kinds(&parsed), [ProblemKind::UnclosedFence]);
    assert_eq!(parsed.problems[0].line, 3);
}

#[test]
fn dedents_the_corpus_style() {
    let text = "\n\t@within Net\n\t@function Define\n\t@tag Definitions\n\t@param name string\n\t@return Bundle<D>\n\n\tDeclares events.\n\n\t```lua\n\tlocal t = Net.T\n\tif x then\n\t\tdo()\n\t    spaced()\n\tend\n\t```\n";
    let parsed = block_at(text, 127);
    assert!(parsed.problems.is_empty(), "{:#?}", parsed.problems);
    assert_eq!(
        parsed.description,
        "Declares events.\n\n```lua\nlocal t = Net.T\nif x then\n\tdo()\n    spaced()\nend\n```"
    );
    assert_eq!(lines_of(&parsed), [128, 129, 130, 131, 132]);
    assert_eq!(parsed.description_lines, (134..=142).collect::<Vec<_>>());
}

#[test]
fn nested_blocks_dedent_by_their_own_indentation() {
    let parsed = block_at(
        "\n\t\t\t@within t\n\t\t\t@prop Raw.F32 Codec<number>\n\n\t\t\tAn unchecked float.\n\t\t",
        391,
    );
    assert_eq!(parsed.description, "An unchecked float.");
    assert_eq!(parsed.description_lines, [395]);
    assert_eq!(parsed.within(), Some("t"));
    assert_eq!(parsed.declared_name(), Some("Raw.F32"));
}

#[test]
fn spaces_and_no_indentation() {
    let parsed = block_at("\n    @within A\n    Text\n      indented\n", 1);
    assert_eq!(parsed.description, "Text\n  indented");
    let parsed = block_at("\n@within A\nText\n", 1);
    assert_eq!(parsed.description, "Text");
    assert_eq!(parsed.within(), Some("A"));
}

#[test]
fn deeper_lines_are_text_not_tags() {
    let parsed = tabbed(&["@within A", "\t@param x number", "  .field string"]);
    assert_eq!(parsed.tags.len(), 1);
    assert_eq!(parsed.description, "\t@param x number\n  .field string");
    assert!(parsed.problems.is_empty());
}

#[test]
fn mixed_tabs_and_spaces_line_up_by_width() {
    let parsed = block_at("\n\t@within A\n    @param x number\n\tText\n", 1);
    assert_eq!(parsed.tags.len(), 2);
    assert_eq!(parsed.description, "Text");
    assert_eq!(kinds(&parsed), [ProblemKind::NotMoonwave]);
    assert_eq!(parsed.problems[0].line, 3);
    // A tab after two spaces reaches column 4 too.
    let parsed = block_at("\n\t@within A\n  \t@param x number\n", 1);
    assert_eq!(parsed.tags.len(), 2);
}

#[test]
fn text_on_the_opening_line() {
    let parsed = block_at(" Short summary.\n\t@within A\n", 10);
    assert_eq!(parsed.description, "Short summary.");
    assert_eq!(parsed.description_lines, [10]);
    assert_eq!(parsed.tags[0].line, 11);
    assert_eq!(kinds(&parsed), [ProblemKind::NotMoonwave]);
    assert_eq!(parsed.problems[0].line, 10);

    let one_line = block_at(" Short. ", 5);
    assert_eq!(one_line.description, "Short.");
    let tag_on_opener = block_at(" @class Foo\n", 1);
    assert_eq!(tag_on_opener.tags[0].kind, TagKind::Class(s("Foo")));
}

#[test]
fn blank_lines() {
    // Leading and trailing blank lines go; inner ones stay.
    let parsed = block_at("\n\n\tFirst.\n\t\n\n\tSecond.\n\t\t\n\n\t@class C\n\n\n", 1);
    assert_eq!(parsed.description, "First.\n\n\nSecond.");
    assert_eq!(parsed.description_lines, [3, 4, 5, 6]);
    let empty = block_at("\n\t@class C\n", 1);
    assert_eq!(empty.description, "");
    assert!(empty.description_lines.is_empty());
    assert_eq!(empty.description_line(), None);
}

#[test]
fn description_lines_around_tags() {
    let text = "\n\t@within Net\n\tBefore the tags.\n\t@function Define\n\n\tBetween.\n\t@return Bundle\n\tAfter.\n";
    let parsed = block_at(text, 20);
    assert_eq!(parsed.description, "Before the tags.\n\nBetween.\nAfter.");
    assert_eq!(parsed.description_lines, [22, 24, 25, 27]);
    assert_eq!(parsed.description_line(), Some(22));
    assert_eq!(lines_of(&parsed), [21, 23, 26]);
}

#[test]
fn crlf_line_endings() {
    let parsed = block_at(
        "\r\n\t@within A\r\n\t@param x number -- desc\r\n\tText\r\n",
        1,
    );
    assert_eq!(parsed.description, "Text");
    assert_eq!(
        parsed.tags[1].kind,
        param("x", Some("number"), Some("desc"))
    );
    assert_eq!(lines_of(&parsed), [2, 3]);
}

#[test]
fn a_tag_never_continues_onto_the_next_line() {
    let parsed = tabbed(&[
        "@param x number -- The first half of this",
        "sentence ends up in the description.",
    ]);
    assert_eq!(
        parsed.tags[0].kind,
        param("x", Some("number"), Some("The first half of this"))
    );
    assert_eq!(parsed.description, "sentence ends up in the description.");
}

#[test]
fn triple_dash_group() {
    let parsed = line_comment(
        CommentKind::TripleDash,
        " Yields until the player completes the handshake.\n @yields\n @tag Lifecycle",
        148,
    );
    assert_eq!(
        parsed.description,
        "Yields until the player completes the handshake."
    );
    assert_eq!(parsed.description_lines, [148]);
    assert_eq!(lines_of(&parsed), [149, 150]);
    assert_eq!(parsed.tags[1].kind, TagKind::Tag(s("Lifecycle")));
    assert!(parsed.problems.is_empty());
}

#[test]
fn triple_dash_blank_lines_keep_paragraphs() {
    let parsed = line_comment(
        CommentKind::TripleDash,
        " Replace the suffix table.\n\n Overridable because the conventions diverge.",
        10,
    );
    assert_eq!(
        parsed.description,
        "Replace the suffix table.\n\nOverridable because the conventions diverge."
    );
    assert_eq!(parsed.description_lines, [10, 11, 12]);
    assert_eq!(parsed.summary(), "Replace the suffix table.");
}

#[test]
fn triple_dash_with_and_without_a_space() {
    let parsed = line_comment(
        CommentKind::TripleDash,
        "@param x number\n @return string\n\tText",
        1,
    );
    assert_eq!(parsed.tags.len(), 2);
    assert_eq!(parsed.description, "Text");
}

#[test]
fn triple_dash_code_keeps_its_indentation() {
    let parsed = line_comment(
        CommentKind::TripleDash,
        " Example:\n ```lua\n local x = foo()\n     bar()\n ```\n @param x number",
        1,
    );
    assert_eq!(
        parsed.description,
        "Example:\n```lua\nlocal x = foo()\n    bar()\n```"
    );
    assert_eq!(parsed.tags[0].line, 6);
}

#[test]
fn triple_dash_separators_and_module_lines_are_skipped() {
    let parsed = line_comment(
        CommentKind::TripleDash,
        "------\n Text\n @module Foo\n ---\n @within A",
        1,
    );
    assert_eq!(parsed.description, "Text");
    assert_eq!(parsed.description_lines, [2]);
    assert_eq!(lines_of(&parsed), [5]);
    assert!(parsed.problems.is_empty());
}

#[test]
fn double_dash_summary() {
    let parsed = line_comment(
        CommentKind::DoubleDash,
        " Defines an event that clients send to the server.",
        161,
    );
    assert_eq!(
        parsed.description,
        "Defines an event that clients send to the server."
    );
    assert_eq!(parsed.description_line(), Some(161));
    assert_eq!(parsed.first_sentence(), parsed.description);
    assert!(parsed.tags.is_empty() && parsed.problems.is_empty());
}

#[test]
fn moonwave_problems_only_for_comments_moonwave_reads() {
    for kind in [
        CommentKind::DoubleDash,
        CommentKind::Block { level: 0 },
        CommentKind::Block { level: 2 },
    ] {
        let parsed = line_comment(kind, " text\n @prop Ready\n ```\n @param x\n ```", 1);
        assert_eq!(parsed.tags.len(), 1, "{kind:?}");
        assert!(
            parsed.problems.is_empty(),
            "{kind:?}: {:#?}",
            parsed.problems
        );
    }
    let parsed = line_comment(CommentKind::TripleDash, " @prop Ready", 1);
    assert_eq!(
        kinds(&parsed),
        [ProblemKind::NotMoonwave, ProblemKind::NotMoonwave]
    );
}

#[test]
fn single_use_tags() {
    let parsed = tabbed(&["@within A", "@within B"]);
    assert_eq!(kinds(&parsed), [ProblemKind::Conflict]);
    assert_eq!(parsed.problems[0].line, 3);
    assert_eq!(parsed.within(), Some("A"));

    let parsed = tabbed(&["@function f", "@method g", "@within A"]);
    assert_eq!(kinds(&parsed), [ProblemKind::Conflict]);
    assert!(parsed.problems[0].message.contains("@function and @method"));
}

#[test]
fn repeatable_tags() {
    let parsed = tabbed(&[
        "@function f",
        "@within A",
        "@param a number",
        "@param b number",
        "@return x",
        "@return y",
        "@tag one",
        "@tag two",
        "@error e",
        "@error f",
        "@external A https://a",
        "@external B https://b",
    ]);
    assert!(parsed.problems.is_empty(), "{:#?}", parsed.problems);
}

#[test]
fn exclusive_tags() {
    let parsed = tabbed(&[
        "@class Foobar",
        "@yields",
        "@error E -- This",
        "@return string -- a string",
        "",
        "@unreleased",
        "@since v0.1.0",
        "@deprecated v1.0.0",
    ]);
    assert_eq!(
        parsed
            .problems
            .iter()
            .map(|p| (p.line, p.kind))
            .collect::<Vec<_>>(),
        [3, 4, 5, 8, 9].map(|line| (line, ProblemKind::Conflict))
    );
}

#[test]
fn tags_that_do_not_apply_to_the_declared_kind() {
    let parsed = tabbed(&["@interface Opts", "@within A", "@server", ".x number"]);
    assert_eq!(
        parsed
            .problems
            .iter()
            .map(|p| (p.line, p.kind))
            .collect::<Vec<_>>(),
        [(4, ProblemKind::Conflict)]
    );
    let parsed = tabbed(&["@function f", "@within A", ".x number"]);
    assert_eq!(kinds(&parsed), [ProblemKind::Conflict]);
    let parsed = tabbed(&[
        "@prop p number",
        "@within A",
        "@readonly",
        "@server",
        "@tag T",
    ]);
    assert!(parsed.problems.is_empty(), "{:#?}", parsed.problems);
    // Without a kind tag, nothing is checked.
    assert!(
        tabbed(&["@within A", ".x number", "@server"])
            .problems
            .is_empty()
    );
}

#[test]
fn declarations_moonwave_cannot_place() {
    let parsed = tabbed(&["@function TheFunction"]);
    assert_eq!(kinds(&parsed), [ProblemKind::NotMoonwave]);
    for placed in [
        &["@function Signal.new"][..],
        &["@function f", "@within A"],
        &["@class C"],
    ] {
        assert!(tabbed(placed).problems.is_empty(), "{placed:?}");
    }
}

#[test]
fn a_description_indented_deeper_than_every_tag_is_flagged() {
    let deeper = block_at("\n@param x number\n\tDoes a thing.\n", 1);
    assert_eq!(deeper.description, "\tDoes a thing.");
    assert!(deeper.description_indented);
    assert!(!tabbed(&["Does a thing.", "@param x number"]).description_indented);
    assert!(!tabbed(&["@param x number"]).description_indented, "no description");
    // Code indented deeper next to prose at the base is fine.
    assert!(!tabbed(&["Does:", "", "\tcode()", "@param x number"]).description_indented);
}

#[test]
fn summary_and_first_sentence() {
    let with = |description: &str| DocBlock {
        description: description.to_owned(),
        ..DocBlock::default()
    };
    let cases = [
        (
            "Yields until ready. Returns false on timeout.\nMore  here.\n\nSecond paragraph.",
            "Yields until ready. Returns false on timeout. More here.",
            "Yields until ready.",
        ),
        (
            "Use `Foo.bar()` here. Then",
            "Use `Foo.bar()` here. Then",
            "Use `Foo.bar()` here.",
        ),
        (
            "See [Server.WaitReady] and [the guide](../a.md). Next.",
            "See [Server.WaitReady] and [the guide](../a.md). Next.",
            "See [Server.WaitReady] and [the guide](../a.md).",
        ),
        (
            "Takes e.g. strings. Next",
            "Takes e.g. strings. Next",
            "Takes e.g. strings.",
        ),
        (
            "Version 1.5 is out",
            "Version 1.5 is out",
            "Version 1.5 is out",
        ),
        ("Wow! Next", "Wow! Next", "Wow!"),
        ("Done?", "Done?", "Done?"),
        (
            "Fenced first:\n```lua\ncode()\n```",
            "Fenced first:",
            "Fenced first:",
        ),
        (
            "```lua\ncode()\n```\n\nThen prose.",
            "Then prose.",
            "Then prose.",
        ),
        ("Intro:\n- one\n- two", "Intro:", "Intro:"),
        ("Steps:\n1. one\n2. two", "Steps:", "Steps:"),
        (
            "Counts to\n2. Then stops.",
            "Counts to 2. Then stops.",
            "Counts to 2.",
        ),
        ("- one\n- two", "- one", "- one"),
        ("# Signal\nFires events.", "Fires events.", "Fires events."),
        (
            "Fires events.\n## Usage\nMore.",
            "Fires events.",
            "Fires events.",
        ),
        (
            "#hashtag is prose",
            "#hashtag is prose",
            "#hashtag is prose",
        ),
        (
            ":::warning\nDeprecated.\n:::\n\nMore.",
            "Deprecated.",
            "Deprecated.",
        ),
        ("", "", ""),
    ];
    for (description, summary, sentence) in cases {
        let block = with(description);
        assert_eq!(block.summary(), summary, "{description:?}");
        assert_eq!(block.first_sentence(), sentence, "{description:?}");
    }
}

#[test]
fn within_and_declarations() {
    let check = |lines: &[&str], within, kind, name| {
        let parsed = tabbed(lines);
        assert_eq!(parsed.within(), within, "{lines:?}");
        assert_eq!(parsed.declared_kind(), kind, "{lines:?}");
        assert_eq!(parsed.declared_name(), name, "{lines:?}");
    };
    check(
        &["@within Net", "@function Define"],
        Some("Net"),
        Some(DeclaredKind::Function),
        Some("Define"),
    );
    check(
        &["@method Connect", "@within Signal"],
        Some("Signal"),
        Some(DeclaredKind::Method),
        Some("Connect"),
    );
    // Qualified names stand in for @within.
    check(
        &["@function Signal.new"],
        Some("Signal"),
        Some(DeclaredKind::Function),
        Some("new"),
    );
    check(
        &["@prop QualifiedNames.lots.of.dots number"],
        Some("QualifiedNames"),
        Some(DeclaredKind::Prop),
        Some("lots.of.dots"),
    );
    check(
        &[
            "@prop QualifiedNames.differentClass number",
            "@within ExplicitWithin",
        ],
        Some("ExplicitWithin"),
        Some(DeclaredKind::Prop),
        Some("QualifiedNames.differentClass"),
    );
    check(
        &["@class Foo.Bar"],
        None,
        Some(DeclaredKind::Class),
        Some("Foo.Bar"),
    );
    check(
        &["@type T number", "@within A"],
        Some("A"),
        Some(DeclaredKind::Type),
        Some("T"),
    );
    check(
        &["@interface I"],
        None,
        Some(DeclaredKind::Interface),
        Some("I"),
    );
    check(
        &["@method Signal:Connect"],
        None,
        Some(DeclaredKind::Method),
        Some("Signal:Connect"),
    );
    check(&["@within A", "@tag T"], Some("A"), None, None);
    // The first kind tag wins.
    check(
        &["@interface I", "@type T x"],
        None,
        Some(DeclaredKind::Interface),
        Some("I"),
    );
}

#[test]
fn docs_folder_entry() {
    let text = "```luau signature\nfunction Server.WaitReady(player: Player, timeout: number?): boolean\n```\nYields until the player completes the handshake.\n\n@yields\n@param timeout -- Seconds to wait. Omit to wait forever.\n";
    let parsed = parse_entry(text, 40);
    assert_eq!(
        parsed.tags[0],
        Tag {
            line: 45,
            kind: TagKind::Yields
        }
    );
    assert_eq!(
        parsed.tags[1],
        Tag {
            line: 46,
            kind: param(
                "timeout",
                None,
                Some("Seconds to wait. Omit to wait forever.")
            )
        }
    );
    assert_eq!(parsed.description_lines, [40, 41, 42, 43]);
    assert_eq!(
        parsed.summary(),
        "Yields until the player completes the handshake."
    );
    assert!(parsed.problems.is_empty());
    // Without `--`, the words after the name are a type.
    let parsed = parse_entry("@param timeout Seconds to wait.", 1);
    assert_eq!(
        parsed.tags[0].kind,
        param("timeout", Some("Seconds to wait."), None)
    );
}

#[test]
fn moonwave_all_tags_fixture() {
    let parsed = tabbed(&[
        "@function new",
        "@within Foo",
        "@param a A A A -- param a",
        "@param promise Promise -- external param",
        "@return a -- return a",
        "@return Promise -- return external type",
        "@server",
        "@client",
        "@private",
        "@ignore",
        "@yields",
        "@deprecated v1.5 -- Use something else",
        "@since v1.23",
        "@tag uno",
        "@error c -- this errors sometimes. shrug",
        "@external Promise https://eryn.io/roblox-lua-promise/api/Promise",
        "",
        "This function creates a new Foo",
    ]);
    assert!(parsed.problems.is_empty(), "{:#?}", parsed.problems);
    assert_eq!(parsed.tags.len(), 16);
    assert_eq!(parsed.description, "This function creates a new Foo");
    assert_eq!(
        parsed.tags[2].kind,
        param("a", Some("A A A"), Some("param a"))
    );
    assert_eq!(
        parsed.tags[11].kind,
        TagKind::Deprecated {
            version: some("v1.5"),
            desc: some("Use something else")
        }
    );
    assert_eq!(parsed.within(), Some("Foo"));
    assert_eq!(parsed.declared_name(), Some("new"));
}

fn exercise(block: &DocBlock) {
    let _ = block.summary();
    let _ = block.first_sentence();
    let _ = (block.within(), block.declared_kind(), block.declared_name());
    let _ = (block.params().count(), block.returns().count());
    let _ = (
        block.is_ignored(),
        block.is_private(),
        block.description_line(),
    );
    let lines = if block.description.is_empty() {
        0
    } else {
        block.description.split('\n').count()
    };
    assert_eq!(lines, block.description_lines.len(), "{block:#?}");
    assert!(block.problems.windows(2).all(|w| w[0].line <= w[1].line));
    assert!(!block.description.starts_with('\n') && !block.description.ends_with('\n'));
}

fn parse_every_way(text: &str) {
    for kind in [
        CommentKind::Block { level: 0 },
        CommentKind::Block { level: 1 },
        CommentKind::TripleDash,
        CommentKind::DoubleDash,
    ] {
        for first_line in [0, 1, usize::MAX] {
            exercise(&parse(&RawComment {
                kind,
                text,
                first_line,
            }));
        }
    }
    exercise(&parse_entry(text, 1));
}

#[test]
fn never_panics_on_generated_input() {
    let pieces = [
        "@",
        ".",
        "-",
        "--",
        "->",
        "---",
        "`",
        "```",
        "~~~",
        "\t",
        " ",
        "  ",
        "\n",
        "\n",
        "\r\n",
        "\r",
        "\"",
        "'",
        "\\",
        "<",
        ">",
        "(",
        ")",
        "[",
        "]",
        "{",
        "}",
        "é",
        "😀",
        "\u{a0}",
        "\u{3000}",
        "param",
        "return",
        "deprecated",
        "field",
        "__index",
        "external",
        "type",
        "prop",
        "x",
        "?",
        "=",
        ":::",
        "#",
        "- ",
        "1. ",
        "e.g.",
        "a. b",
        "--[=[",
        "]=]",
        "@module",
        "\u{0}",
    ];
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as usize
    };
    for _ in 0..3000 {
        let len = next() % 48;
        let text: String = (0..len).map(|_| pieces[next() % pieces.len()]).collect();
        parse_every_way(&text);
    }
}

#[test]
fn never_panics_on_any_slice_of_a_nasty_comment() {
    let nasty = "--[=[ é\n\t@param\t😀 \"--\" -- é\n  @deprecated\n\t```\n.\n@\n\t\t~~~~\n\u{a0}@type Map<K, V {\r\n.[ x\n@return -- \n@external\n:::warn\n- a\n]=]";
    let boundaries: Vec<usize> = (0..=nasty.len())
        .filter(|&i| nasty.is_char_boundary(i))
        .collect();
    for &start in &boundaries {
        for &end in boundaries.iter().filter(|&&end| end >= start) {
            parse_every_way(&nasty[start..end]);
        }
    }
}
