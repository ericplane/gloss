//! Code highlighting for the site: the code, escaped, with `<span class="hl-...">` around tokens.
//! Luau goes through full_moon's tokenizer; the other languages have small lexers of their own.
//! Every lexer moves forward through the code a token at a time, so any input takes linear time.

mod diff;
mod json;
mod luau;
mod script;
mod shell;
mod toml;
#[cfg(test)]
mod tests;

/// What a token is; the CSS class is `hl-` and its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Keyword,
    String,
    Number,
    Comment,
    Type,
    Builtin,
    Function,
    Operator,
    Constant,
    Attribute,
    Property,
    Punctuation,
}

impl Class {
    fn css(self) -> &'static str {
        match self {
            Class::Keyword => "hl-keyword",
            Class::String => "hl-string",
            Class::Number => "hl-number",
            Class::Comment => "hl-comment",
            Class::Type => "hl-type",
            Class::Builtin => "hl-builtin",
            Class::Function => "hl-function",
            Class::Operator => "hl-operator",
            Class::Constant => "hl-constant",
            Class::Attribute => "hl-attribute",
            Class::Property => "hl-property",
            Class::Punctuation => "hl-punctuation",
        }
    }
}

/// A highlighted byte range of the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    start: usize,
    end: usize,
    class: Class,
}

/// The spans of a code block, in order, as the lexers push them.
#[derive(Debug, Default)]
struct Spans(Vec<Span>);

impl Spans {
    fn push(&mut self, start: usize, end: usize, class: Class) {
        if start < end {
            self.0.push(Span { start, end, class });
        }
    }
}

type Lexer = fn(&str) -> Spans;

/// The lexer for a code block's language, by any of its usual names.
fn lexer(lang: &str) -> Option<Lexer> {
    Some(match lang.trim().to_ascii_lowercase().as_str() {
        "luau" | "lua" => luau::spans,
        "ts" | "typescript" | "tsx" | "js" | "javascript" | "jsx" | "mjs" | "cjs" => script::spans,
        "json" | "jsonc" | "json5" => json::spans,
        "toml" => toml::spans,
        "sh" | "bash" | "shell" | "zsh" => |code| shell::spans(code, false),
        "console" | "shell-session" => |code| shell::spans(code, true),
        "diff" | "patch" => diff::spans,
        _ => return None,
    })
}

/// Highlighted HTML for a code block, or `None` for a language it doesn't know.
pub fn highlight(lang: &str, code: &str) -> Option<String> {
    let lexer = lexer(lang)?;
    // The lexers don't panic; if one ever does, the block shows without highlighting.
    let spans = std::panic::catch_unwind(|| lexer(code)).unwrap_or_default();
    Some(render(code, &spans.0))
}

/// The code, escaped, with a span around each highlighted range. Touching ranges of one class
/// share a span; a range out of order or off a character boundary is left plain.
fn render(code: &str, spans: &[Span]) -> String {
    let mut out = String::with_capacity(code.len() + code.len() / 2);
    let mut at = 0;
    let mut index = 0;
    while index < spans.len() {
        let Span { start, mut end, class } = spans[index];
        index += 1;
        if start < at || end > code.len() || !code.is_char_boundary(start) || !code.is_char_boundary(end) {
            continue;
        }
        while let Some(next) = spans.get(index)
            && next.start == end
            && next.class == class
            && next.end <= code.len()
            && code.is_char_boundary(next.end)
        {
            end = next.end;
            index += 1;
        }
        escape(&mut out, &code[at..start]);
        out.push_str("<span class=\"");
        out.push_str(class.css());
        out.push_str("\">");
        escape(&mut out, &code[start..end]);
        out.push_str("</span>");
        at = end;
    }
    escape(&mut out, &code[at..]);
    out
}

/// Escapes `&`, `<` and `>`, which is all the text of a `<pre>` needs.
fn escape(out: &mut String, text: &str) {
    let mut rest = text;
    while let Some(index) = rest.find(['&', '<', '>']) {
        out.push_str(&rest[..index]);
        out.push_str(match rest.as_bytes()[index] {
            b'&' => "&amp;",
            b'<' => "&lt;",
            _ => "&gt;",
        });
        rest = &rest[index + 1..];
    }
    out.push_str(rest);
}

/// The globals Roblox scripts start with: Luau's own, its libraries and Roblox's.
fn roblox_global(name: &str) -> bool {
    matches!(
        name,
        "_G" | "_VERSION"
            | "assert"
            | "collectgarbage"
            | "error"
            | "gcinfo"
            | "getfenv"
            | "getmetatable"
            | "ipairs"
            | "loadstring"
            | "newproxy"
            | "next"
            | "pairs"
            | "pcall"
            | "print"
            | "rawequal"
            | "rawget"
            | "rawlen"
            | "rawset"
            | "require"
            | "select"
            | "setfenv"
            | "setmetatable"
            | "tonumber"
            | "tostring"
            | "type"
            | "typeof"
            | "unpack"
            | "xpcall"
            | "bit32"
            | "buffer"
            | "coroutine"
            | "debug"
            | "math"
            | "os"
            | "string"
            | "table"
            | "utf8"
            | "vector"
            | "game"
            | "workspace"
            | "script"
            | "plugin"
            | "shared"
            | "task"
            | "delay"
            | "spawn"
            | "wait"
            | "tick"
            | "time"
            | "elapsedTime"
            | "settings"
            | "UserSettings"
            | "version"
            | "warn"
            | "stats"
            | "Enum"
            | "Instance"
            | "Axes"
            | "BrickColor"
            | "CatalogSearchParams"
            | "CFrame"
            | "Color3"
            | "ColorSequence"
            | "ColorSequenceKeypoint"
            | "Content"
            | "DateTime"
            | "DockWidgetPluginGuiInfo"
            | "Faces"
            | "FloatCurveKey"
            | "Font"
            | "NumberRange"
            | "NumberSequence"
            | "NumberSequenceKeypoint"
            | "OverlapParams"
            | "Path2DControlPoint"
            | "PathWaypoint"
            | "PhysicalProperties"
            | "Random"
            | "Ray"
            | "RaycastParams"
            | "Rect"
            | "Region3"
            | "Region3int16"
            | "RotationCurveKey"
            | "SharedTable"
            | "TweenInfo"
            | "UDim"
            | "UDim2"
            | "Vector2"
            | "Vector2int16"
            | "Vector3"
            | "Vector3int16"
    )
}
