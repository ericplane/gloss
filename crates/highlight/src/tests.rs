use super::*;

/// The HTML with its tags stripped and its text unescaped.
fn plain(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(index) = rest.find(['<', '&']) {
        out.push_str(&rest[..index]);
        rest = &rest[index..];
        if rest.starts_with('<') {
            rest = &rest[rest.find('>').expect("tag ends") + 1..];
        } else {
            let (entity, text) = [("&amp;", "&"), ("&lt;", "<"), ("&gt;", ">")]
                .into_iter()
                .find(|(entity, _)| rest.starts_with(entity))
                .expect("known entity");
            out.push_str(text);
            rest = &rest[entity.len()..];
        }
    }
    out.push_str(rest);
    out
}

/// Each highlighted piece of text with its class name, in order.
fn pieces(html: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(index) = rest.find("<span class=\"hl-") {
        rest = &rest[index + "<span class=\"hl-".len()..];
        let class_end = rest.find('"').unwrap();
        let class = rest[..class_end].to_owned();
        rest = &rest[class_end + 2..];
        let end = rest.find("</span>").unwrap();
        out.push((plain(&rest[..end]), class));
        rest = &rest[end + "</span>".len()..];
    }
    out
}

/// Highlights without the panic guard, so a panic fails the test, and checks the invariants:
/// the text comes back unchanged, and spans are flat and use only the known classes.
fn strict(lang: &str, code: &str) -> String {
    let lexer = lexer(lang).expect("known language");
    let html = render(code, &lexer(code).0);
    assert_eq!(plain(&html), code, "stripping the tags must give back the code ({lang})");
    let mut rest = html.as_str();
    while let Some(index) = rest.find('<') {
        rest = &rest[index..];
        let tag = &rest[..rest.find('>').unwrap() + 1];
        assert!(tag.starts_with("<span class=\"hl-") || tag == "</span>", "unexpected tag {tag}");
        if tag != "</span>" {
            let class = &tag["<span class=\"".len()..tag.len() - 2];
            assert!(CLASSES.contains(&class), "unknown class {class}");
            let after = &rest[tag.len()..];
            assert!(after.find("</span>") < after.find("<span").or(Some(usize::MAX)), "nested span in {lang}");
        }
        rest = &rest[tag.len()..];
    }
    html
}

const CLASSES: [&str; 12] = [
    "hl-keyword",
    "hl-string",
    "hl-number",
    "hl-comment",
    "hl-type",
    "hl-builtin",
    "hl-function",
    "hl-operator",
    "hl-constant",
    "hl-attribute",
    "hl-property",
    "hl-punctuation",
];

#[track_caller]
fn has(lang: &str, code: &str, expected: &[(&str, &str)]) {
    let html = strict(lang, code);
    let found = pieces(&html);
    for (text, class) in expected {
        assert!(
            found.iter().any(|(t, c)| t == text && c == class),
            "{lang}: expected `{text}` as hl-{class} in {code:?}\nfound: {found:?}"
        );
    }
}

#[track_caller]
fn plain_text(lang: &str, code: &str, words: &[&str]) {
    let html = strict(lang, code);
    let found = pieces(&html);
    for word in words {
        assert!(
            !found.iter().any(|(t, _)| t == word),
            "{lang}: expected `{word}` unhighlighted in {code:?}\nfound: {found:?}"
        );
    }
}

#[test]
fn unknown_languages_get_none() {
    assert_eq!(highlight("text", "x"), None);
    assert_eq!(highlight("", "x"), None);
    assert!(highlight(" Luau ", "local x").is_some());
    for lang in ["lua", "ts", "typescript", "js", "javascript", "tsx", "json", "jsonc", "toml", "sh", "bash", "shell", "console", "diff"] {
        assert!(highlight(lang, "x").is_some(), "{lang}");
    }
}

#[test]
fn luau_basics() {
    has(
        "luau",
        "local x = 0x_FF + 0b1010 + 1_000 -- note\nprint(\"hi\", 'there', [==[long]==], nil, true)",
        &[
            ("local", "keyword"),
            ("0x_FF", "number"),
            ("0b1010", "number"),
            ("1_000", "number"),
            ("-- note", "comment"),
            ("print", "builtin"),
            ("\"hi\"", "string"),
            ("'there'", "string"),
            ("[==[long]==]", "string"),
            ("nil", "constant"),
            ("true", "constant"),
            ("=", "operator"),
            ("+", "operator"),
        ],
    );
    has("lua", "#!/usr/bin/env lua\nlocal t = {}", &[("#!/usr/bin/env lua", "comment"), ("local", "keyword")]);
}

#[test]
fn luau_long_strings_and_comments_at_every_level() {
    for level in 0..4 {
        let eq = "=".repeat(level);
        let close = if level == 1 { "]==]" } else { "]=]" };
        let string = format!("[{eq}[a ]] {close} \"q\" \n]{eq}]");
        let comment = format!("--[{eq}[ x ]] {close}\n]{eq}]");
        let code = format!("local s = {string} {comment} y = 1");
        if level > 0 {
            has("luau", &code, &[(&string, "string"), (&comment, "comment")]);
        } else {
            strict("luau", &code);
        }
    }
    has("luau", "local s = [=[unclosed\n", &[("[=[unclosed\n", "string")]);
    has("luau", "--[[ unclosed", &[("--[[ unclosed", "comment")]);
}

#[test]
fn luau_interpolated_strings_highlight_their_code() {
    has(
        "luau",
        "print(`a {x + 1} b {f(`inner {y}`)} c`)",
        &[
            ("`a ", "string"),
            ("{", "punctuation"),
            ("1", "number"),
            ("}", "punctuation"),
            (" b ", "string"),
            ("f", "function"),
            ("`inner ", "string"),
            (" c`", "string"),
        ],
    );
    has("luau", "local s = `plain`", &[("`plain`", "string")]);
    has("luau", "local s = `\\{x}`", &[("`\\{x}`", "string")]);
}

#[test]
fn luau_numbers() {
    has(
        "luau",
        "x = 0xFF_FF + 0B1010_1 + 1_000.5e-3 + .5 + 3",
        &[("0xFF_FF", "number"), ("0B1010_1", "number"), ("1_000.5e-3", "number"), (".5", "number"), ("3", "number")],
    );
}

#[test]
fn luau_contextual_keywords() {
    has("luau", "for i = 1, 2 do if i then continue end end", &[("continue", "keyword")]);
    has(
        "luau",
        "export type Point = { x: number }",
        &[("export", "keyword"), ("type", "keyword"), ("Point", "type"), ("x", "property"), ("number", "type")],
    );
    has("luau", "type function f(t) return t end", &[("type", "keyword"), ("f", "function")]);
    has("luau", "local t: typeof(x) = x", &[("typeof", "keyword")]);
    has("luau", "print(typeof(x), type(x))", &[("typeof", "builtin"), ("type", "builtin")]);
    plain_text("luau", "local continue = 1\nlocal type = 2\nexport = 3", &["continue", "type", "export"]);
    has("luau", "continue(1)", &[("continue", "function")]);
    has("luau", "t.type = t.continue", &[("type", "property"), ("continue", "property")]);
}

#[test]
fn luau_builtins_functions_and_properties() {
    has(
        "luau",
        "local p = game:GetService(\"Players\")\nlocal v = Vector3.new(1, 2, 3)\ntask.wait(1)\nbuffer.create(4)\n\
         local n = math.pi\nfoo(1)\nbar \"x\"\nbaz { 1 }\nlocal w = workspace",
        &[
            ("game", "builtin"),
            ("GetService", "function"),
            ("Vector3", "builtin"),
            ("new", "function"),
            ("task", "builtin"),
            ("wait", "function"),
            ("buffer", "builtin"),
            ("create", "function"),
            ("pi", "property"),
            ("foo", "function"),
            ("bar", "function"),
            ("baz", "function"),
            ("workspace", "builtin"),
        ],
    );
    has("luau", "local function go() end\nfunction M.a.b:c() end", &[("go", "function"), ("b", "property"), ("c", "function")]);
    has("luau", "local t = { name = 1, [k] = 2; other = f() }", &[("name", "property"), ("other", "property"), ("f", "function")]);
    has("luau", "function M:m() self.x = 1 end", &[("self", "builtin"), ("x", "property")]);
    has(
        "luau",
        "@native @checked function f() end\n@[deprecated] local function g() end",
        &[("@native", "attribute"), ("@checked", "attribute"), ("deprecated", "attribute")],
    );
    plain_text("luau", "local a, b = c, d", &["a", "b", "c", "d"]);
    // A table key inside a function inside a table is a statement, not a key.
    plain_text("luau", "local t = { f = function() a = 1; b = 2 end }", &["a", "b"]);
}

#[test]
fn luau_type_annotations() {
    has(
        "luau",
        "local function f<T>(a: number, b: { [string]: T }?, ...: any): (boolean, T...)\n\treturn true\nend",
        &[("f", "function"), ("T", "type"), ("number", "type"), ("string", "type"), ("any", "type"), ("boolean", "type"), ("true", "constant")],
    );
    has("luau", "local x: Signal.Signal<string> = nil", &[("Signal", "type"), ("string", "type"), ("nil", "constant")]);
    has("luau", "local y = (x :: any) :: Foo", &[("any", "type"), ("Foo", "type")]);
    has(
        "luau",
        "type Cb = (player: Player, value: number) -> ()\ntype G = <T>(T) -> T\ntype U = \"a\" | \"b\" | nil",
        &[("Cb", "type"), ("Player", "type"), ("number", "type"), ("G", "type"), ("T", "type"), ("U", "type"), ("\"a\"", "string"), ("nil", "constant")],
    );
    plain_text("luau", "type Cb = (player: Player) -> ()", &["player"]);
    has(
        "luau",
        "type R = { read x: number, write y: string, Method: (self: R) -> () }",
        &[("read", "keyword"), ("write", "keyword"), ("x", "property"), ("Method", "property"), ("self", "builtin")],
    );
    has(
        "luau",
        "type P<T = string, U... = ...number> = (T, U...) -> ()",
        &[("P", "type"), ("T", "type"), ("U", "type"), ("number", "type")],
    );
    // A type ends where the code goes on.
    has(
        "luau",
        "local a: number = 1\nprint(a)\nfunction g(): string\n\treturn \"\"\nend",
        &[("print", "builtin"), ("string", "type"), ("return", "keyword")],
    );
    has("luau", "for i: number, v: string in pairs(t) do end", &[("number", "type"), ("string", "type"), ("pairs", "builtin")]);
    plain_text("luau", "local a: number, b = 1, 2\nobj:method()", &["a", "b", "obj"]);
    has("luau", "local a\nobj:method()", &[("method", "function")]);
}

#[test]
fn luau_api_signatures() {
    has(
        "luau",
        "Basic.Greet(name: string): string",
        &[("Greet", "function"), ("(", "punctuation"), (":", "punctuation"), ("string", "type"), ("string", "type")],
    );
    plain_text("luau", "Basic.Greet(name: string): string", &["Basic", "name"]);
    has(
        "luau",
        "Server:Start(options: Options?, ...: any): ()",
        &[("Start", "function"), ("Options", "type"), ("?", "operator"), ("any", "type"), ("()", "punctuation")],
    );
    has("luau", "Server.Players: {Player}", &[("Players", "property"), ("Player", "type")]);
    has(
        "luau",
        "Signal.Connect(self, callback: (T...) -> ()): Connection\nServer.Ready: typeof(ready)",
        &[("Connect", "function"), ("self", "builtin"), ("T", "type"), ("Connection", "type"), ("typeof", "keyword")],
    );
    // Method calls stay calls, with any arguments.
    has(
        "luau",
        "obj:Fire(1)\nobj:Fire \"a\"\nobj:Fire { x = 1 }\nprint(`{name:upper()}`)",
        &[("Fire", "function"), ("Fire", "function"), ("Fire", "function"), ("upper", "function")],
    );
}

#[test]
fn luau_survives_broken_code() {
    for code in [
        "local x: {",
        "function f(a: ",
        "type T = ",
        "local t = { [",
        "end end end ) ) } ]",
        "x = `unclosed {y",
        "x = `a {`b {`c",
        "x = \"unclosed\nlocal y = 'also",
        "local é = 1; a ! b ~ c $ d \\ e",
        "\u{feff}print(1)",
        "#!",
        "typeof(typeof(typeof(",
        "@[",
        "type X<T = > = ",
        "function f<T(",
        "0x 0b 1..2 3e",
        "x = `\\u{",
        "x = `\\u{12",
    ] {
        strict("luau", code);
    }
}

#[test]
fn typescript() {
    has(
        "ts",
        "import { Players } from \"@rbxts/services\";\n// note\nexport function make<T>(name: string, opts?: Opts): Remote<T> {\n  \
         const n = 0x1f + 1_000n + .5e3;\n  return console.log(`a ${n} b ${`c ${d}`}`), /re[/]x/g;\n}",
        &[
            ("import", "keyword"),
            ("Players", "type"),
            ("from", "keyword"),
            ("\"@rbxts/services\"", "string"),
            ("// note", "comment"),
            ("export", "keyword"),
            ("make", "function"),
            ("string", "type"),
            ("Opts", "type"),
            ("Remote", "type"),
            ("0x1f", "number"),
            ("1_000n", "number"),
            (".5e3", "number"),
            ("console", "builtin"),
            ("log", "function"),
            ("`a ", "string"),
            ("${", "punctuation"),
            ("`c ", "string"),
            ("/re[/]x/g", "string"),
        ],
    );
    has(
        "typescript",
        "interface Remote<T> {\n\treadonly Name: string;\n\tFire(this: void, value: T): void;\n\tGet: (player: Player) => T | undefined;\n}\n\
         /** doc */ type A = { x: number };",
        &[
            ("interface", "keyword"),
            ("Name", "property"),
            ("Fire", "function"),
            ("this", "keyword"),
            ("void", "type"),
            ("Get", "property"),
            ("undefined", "constant"),
            ("/** doc */", "comment"),
            ("x", "property"),
        ],
    );
    has("js", "const total = a / b / c; @dec class A extends B {}", &[("/", "operator"), ("@dec", "attribute"), ("A", "type"), ("B", "type")]);
    plain_text("js", "f(name, opts)", &["name", "opts"]);
    for code in ["`unclosed ${a", "/* open", "'open\nx", "a ${ } } }", "x = /unclosed\ny", "@", "\u{1F600} é ünïcode", "'\\é'"] {
        strict("ts", code);
    }
}

#[test]
fn json() {
    has(
        "jsonc",
        "{\n  // c\n  \"name\": \"x\", \"n\": -1.5e+3, \"list\": [true, false, null], /* b */ key: 1\n}",
        &[
            ("// c", "comment"),
            ("\"name\"", "property"),
            ("\"x\"", "string"),
            ("-1.5e+3", "number"),
            ("true", "constant"),
            ("null", "constant"),
            ("/* b */", "comment"),
            ("key", "property"),
        ],
    );
    strict("json", "{\"open");
}

#[test]
fn toml() {
    has(
        "toml",
        "# c\n[output.site]\ndir = \"site\" # end\nnav = [{ label = \"A\", link = 'b' }]\nn = 4_000\nf = -1.5e3\n\
         d = 1979-05-27T07:32:00Z\non = true\na.\"b\".c = inf\ns = \"\"\"\nmulti\n\"\"\"\n[[dts.packages]]",
        &[
            ("# c", "comment"),
            ("output.site", "type"),
            ("dir", "property"),
            ("\"site\"", "string"),
            ("# end", "comment"),
            ("label", "property"),
            ("'b'", "string"),
            ("4_000", "number"),
            ("-1.5e3", "number"),
            ("1979-05-27T07:32:00Z", "number"),
            ("true", "constant"),
            ("\"b\"", "property"),
            ("inf", "number"),
            ("\"\"\"\nmulti\n\"\"\"", "string"),
            ("dts.packages", "type"),
            ("[[", "punctuation"),
        ],
    );
    for code in ["[open", "a = \"\"\"open", "a = [1,\n2]\nb = 1", "[[", "= = =", "a = 'open", "a = '''x''''"] {
        strict("toml", code);
    }
}

#[test]
fn shell() {
    has(
        "sh",
        "# setup\nFOO=1 cargo test -p gloss --release && echo \"done $HOME\" | grep -v x > out.txt 2>&1\n\
         if [ -f x ]; then cd \"$DIR\"; fi\nsudo rokit add owner/tool",
        &[
            ("# setup", "comment"),
            ("FOO", "constant"),
            ("cargo", "function"),
            ("-p", "attribute"),
            ("--release", "attribute"),
            ("&&", "operator"),
            ("echo", "builtin"),
            ("\"done $HOME\"", "string"),
            ("grep", "function"),
            ("2", "number"),
            ("if", "keyword"),
            ("[", "builtin"),
            ("then", "keyword"),
            ("cd", "builtin"),
            ("fi", "keyword"),
            ("sudo", "function"),
            ("rokit", "function"),
        ],
    );
    plain_text("bash", "gloss serve site", &["serve", "site"]);
    has(
        "console",
        "$ gloss emit --check\nwrote 3 files\n$ echo 'a\nb'\n> next",
        &[("$ ", "punctuation"), ("gloss", "function"), ("--check", "attribute"), ("'a\nb'", "string"), ("> ", "punctuation"), ("next", "function")],
    );
    plain_text("console", "$ gloss emit\nwrote 3 files", &["wrote", "3", "files"]);
    for code in ["echo \"open", "a \\", "$", "${", "x=$(cat \\é)", "a \\\r\n b"] {
        strict("sh", code);
        strict("console", &format!("$ {code}"));
    }
}

#[test]
fn diff() {
    has(
        "diff",
        "diff --git a/x b/x\nindex 1..2\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n context\n--- removed comment\n+added\r\n\\ No newline at end of file",
        &[
            ("diff --git a/x b/x", "comment"),
            ("--- a/x", "comment"),
            ("+++ b/x", "comment"),
            ("@@ -1,2 +1,2 @@", "function"),
            ("--- removed comment", "keyword"),
            ("+added", "string"),
            ("\\ No newline at end of file", "comment"),
        ],
    );
    plain_text("diff", " context", &[" context"]);
}

#[test]
fn html_is_escaped() {
    let html = highlight("luau", "if a < b and c > d then x = \"<&>\" end").unwrap();
    assert!(html.contains("&lt;") && html.contains("&gt;") && html.contains("&amp;"));
    assert!(!html.contains("<&>"));
    assert_eq!(highlight("diff", "+<b>").unwrap(), "<span class=\"hl-string\">+&lt;b&gt;</span>");
}

#[test]
fn touching_spans_of_one_class_merge() {
    assert_eq!(highlight("luau", "f()").unwrap(), "<span class=\"hl-function\">f</span><span class=\"hl-punctuation\">()</span>");
}

/// A small xorshift generator, so the fuzz cases are the same on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[(self.next() % items.len() as u64) as usize]
    }
}

#[test]
fn random_input_never_breaks_the_invariant() {
    let pieces = [
        "local", "function", "end", "type", "export", "typeof", "continue", "read", "(", ")", "{", "}", "[", "]", "<", ">", "<<", ">>",
        ":", "::", "->", "=>", ",", ";", ".", "...", "=", "==", "|", "&", "?", "@", "#", "\"", "'", "`", "${", "[[", "]]", "[=[", "]=]",
        "--", "--[[", "/*", "*/", "//", "/", "\\", "\n", "\r\n", " ", "\t", "x", "Foo", "self", "0x", "1e", "1_0", ".5", "é", "😀",
        "\u{0}", "$", "$(", "#!", "+", "-", "@@", "+++", "---", "[x]", "a = ", "\"\"\"", "'''", "true", "nil", "null", "if", "then", "do",
        "for", "in", "\\u{", "$ ", "> ",
    ];
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for lang in ["luau", "ts", "json", "toml", "sh", "console", "diff"] {
        for _ in 0..1500 {
            let length = rng.next() % 40;
            let code: String = (0..length).map(|_| rng.pick(&pieces)).collect();
            strict(lang, &code);
        }
    }
}

#[test]
fn time_grows_linearly() {
    let unit = "local function f<T>(a: { [string]: T }?, ...: any): (boolean) return typeof(x) end\n\
                x = `a {b} c` .. [==[s]==] -- c\n((({{{[[[<<<\"'`${/*";
    let time = |copies: usize, lang: &str| {
        let code = unit.repeat(copies);
        let start = std::time::Instant::now();
        strict(lang, &code);
        start.elapsed()
    };
    for lang in ["luau", "ts", "json", "toml", "sh", "diff"] {
        let small = time(200, lang);
        let large = time(1600, lang);
        assert!(large < small * 24 + std::time::Duration::from_millis(50), "{lang}: 8x the input took {large:?} against {small:?}");
    }
}

/// Every `.luau` file and every guide code block in the user's two libraries, when they sit
/// next to this repository; skipped elsewhere.
#[test]
fn whole_repos_round_trip() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let folders = [
        "Scribe/src",
        "Scribe/addons",
        "Scribe/docgen/guides",
        "RblxNetworkingLib/src",
        "RblxNetworkingLib/guards",
        "RblxNetworkingLib/codecs",
        "RblxNetworkingLib/promise",
        "RblxNetworkingLib/testkit",
        "RblxNetworkingLib/docs/guide",
    ];
    let mut files = Vec::new();
    for folder in folders {
        collect(&root.join(folder), &mut files);
    }
    if files.is_empty() {
        eprintln!("skipped: Scribe and RblxNetworkingLib are not next to this repository");
        return;
    }
    let (mut luau, mut blocks, mut bytes) = (0, 0, 0);
    let mut elapsed = std::time::Duration::ZERO;
    for file in &files {
        let Ok(text) = std::fs::read_to_string(file) else { continue };
        let name = file.to_string_lossy();
        if name.ends_with(".luau") || name.ends_with(".lua") {
            let start = std::time::Instant::now();
            strict("luau", &text);
            elapsed += start.elapsed();
            luau += 1;
            bytes += text.len();
        } else if name.ends_with(".md") || name.ends_with(".mdx") {
            for (lang, code) in fences(&text) {
                if lexer(&lang).is_some() {
                    strict(&lang, &code);
                    blocks += 1;
                } else {
                    assert!(highlight(&lang, &code).is_none());
                }
            }
        }
    }
    eprintln!("highlighted {luau} Luau files ({bytes} bytes) in {elapsed:?}, and {blocks} guide code blocks");
    assert!(luau > 50, "found only {luau} Luau files");
}

fn collect(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            if !matches!(entry.file_name().to_str(), Some("node_modules" | ".git" | ".cache" | "dist")) {
                collect(&path, out);
            }
        } else {
            out.push(path);
        }
    }
}

/// The fenced code blocks of a Markdown file: the language and the code.
fn fences(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut open: Option<(String, String, String)> = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        match &mut open {
            None => {
                let fence: String = trimmed.chars().take_while(|&c| c == '`' || c == '~').collect();
                let first = fence.chars().next();
                if fence.len() >= 3 && fence.chars().all(|c| Some(c) == first) {
                    let lang = trimmed[fence.len()..].split_whitespace().next().unwrap_or("").to_owned();
                    open = Some((fence, lang, String::new()));
                }
            }
            Some((fence, lang, code)) => {
                if trimmed.starts_with(fence.as_str()) && trimmed.trim_end().chars().all(|c| c == '`' || c == '~') {
                    out.push((std::mem::take(lang), std::mem::take(code)));
                    open = None;
                } else {
                    code.push_str(line);
                    code.push('\n');
                }
            }
        }
    }
    out
}
