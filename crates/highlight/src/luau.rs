//! Luau and Lua: full_moon's tokenizer, then one pass over the tokens with a stack of open
//! brackets, blocks and types that tells types, function names, properties and contextual
//! keywords apart. Types are best effort: they start after `:` in parameters, locals and return
//! types, after `::`, and in `type` declarations, and end at the first token that can't go on.

use full_moon::LuaVersion;
use full_moon::tokenizer::{InterpolatedStringKind, Lexer, LexerResult, Symbol, TokenType};

use crate::{Class, Spans};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Name,
    Symbol(Symbol),
    Str,
    /// A piece of an interpolated string: `` `a{ ``, `}b{`, `` }c` `` or `` `d` ``.
    Interp(InterpolatedStringKind),
    Number,
    Comment,
}

struct Token {
    start: usize,
    end: usize,
    kind: Kind,
}

pub(crate) fn spans(code: &str) -> Spans {
    let tokens = tokens(code);
    let classes = Pass::new(code, &tokens).run();
    let mut spans = Spans::default();
    for (token, class) in tokens.iter().zip(classes) {
        let Some(class) = class else { continue };
        let Kind::Interp(kind) = token.kind else {
            spans.push(token.start, token.end, class);
            continue;
        };
        // The braces around the code in an interpolated string are punctuation.
        let (mut start, mut end) = (token.start, token.end);
        if code.as_bytes().get(start) == Some(&b'}') {
            spans.push(start, start + 1, Class::Punctuation);
            start += 1;
        }
        let open = matches!(kind, InterpolatedStringKind::Begin | InterpolatedStringKind::Middle)
            && end > start
            && code.as_bytes().get(end - 1) == Some(&b'{');
        if open {
            end -= 1;
        }
        spans.push(start, end, Class::String);
        if open {
            spans.push(end, end + 1, Class::Punctuation);
        }
    }
    spans
}

/// The tokens of `code` without whitespace. What full_moon can't lex is left out (and shows as
/// plain text); a shebang line is read here, since only full_moon's parser looks for one.
fn tokens(code: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut offset = 0;
    if code.starts_with("#!") {
        offset = code.find('\n').unwrap_or(code.len());
        out.push(Token { start: 0, end: offset, kind: Kind::Comment });
    }
    let mut lexer = Lexer::new_lazy(&code[offset..], LuaVersion::luau());
    while let Some(result) = lexer.process_next() {
        let token = match result {
            LexerResult::Ok(token) | LexerResult::Recovered(token, _) => token,
            LexerResult::Fatal(_) => continue,
        };
        let kind = match token.token_type() {
            TokenType::Eof => break,
            TokenType::Identifier { .. } => Kind::Name,
            TokenType::Symbol { symbol } => Kind::Symbol(*symbol),
            TokenType::Number { .. } => Kind::Number,
            TokenType::StringLiteral { .. } => Kind::Str,
            TokenType::InterpolatedString { kind, .. } => Kind::Interp(*kind),
            TokenType::SingleLineComment { .. } | TokenType::MultiLineComment { .. } | TokenType::Shebang { .. } => {
                Kind::Comment
            }
            _ => continue,
        };
        let (start, end) = (offset + token.start_position().bytes(), offset + token.end_position().bytes());
        out.push(Token { start, end, kind });
    }
    out
}

/// What a bracket, block or type on the stack is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Open {
    Paren,
    /// A function's parameter list.
    Params,
    Bracket,
    /// `@[` attributes `]`.
    Attributes,
    /// A table constructor.
    Table,
    /// `function`, `do`, `then` or `repeat`, until its `end` or `until`.
    Block,
    /// A type in code, such as after `local x:`; it ends at the first token that can't go on.
    Type,
    TypeParen,
    TypeBracket,
    TypeTable,
    TypeAngle,
    /// The `(` of `typeof(` in a type: code until its `)`.
    Typeof,
}

/// The `local`, `for`, `type` and `function` statement being read, which a type pauses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Statement {
    binding: Binding,
    declaration: Declaration,
    /// After `function`: its name, generics or parameters come next.
    header: bool,
}

/// Where in `local a: T, b = ...` or `for a, b in ...` the pass is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Binding {
    #[default]
    None,
    /// A name comes next.
    Name,
    /// After a name: `,`, `:`, `=` or `in`.
    After,
}

/// Where in `type Name<T> = ...` the pass is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Declaration {
    #[default]
    None,
    Name,
    /// After the name: generics or `=`.
    Body,
}

#[derive(Debug, Clone, Copy)]
struct Frame {
    open: Open,
    /// In a type: an operand (a name, a string, `{`, `(`, ...) comes next.
    expect: bool,
    /// In a table type: a field comes next.
    field: bool,
    /// The `<...>` of a generic function type: its parameters come after the `>`.
    generic: bool,
    /// For [`Open::Type`]: the statement it paused.
    paused: Statement,
}

impl Frame {
    fn new(open: Open) -> Frame {
        Frame { open, expect: false, field: false, generic: false, paused: Statement::default() }
    }

    fn typed(open: Open, expect: bool) -> Frame {
        Frame { expect, field: open == Open::TypeTable, ..Frame::new(open) }
    }
}

struct Pass<'a> {
    code: &'a str,
    tokens: &'a [Token],
    /// The tokens that are not comments, by index.
    significant: Vec<usize>,
    classes: Vec<Option<Class>>,
    stack: Vec<Frame>,
    statement: Statement,
    /// A `)` just closed a parameter list, so a `:` starts the return type.
    params_closed: bool,
    /// `typeof` in a type: the `(` after it holds code.
    typeof_next: bool,
}

impl<'a> Pass<'a> {
    fn new(code: &'a str, tokens: &'a [Token]) -> Pass<'a> {
        let classes = tokens.iter().map(|token| default_class(token.kind)).collect();
        let significant = (0..tokens.len()).filter(|&index| tokens[index].kind != Kind::Comment).collect();
        Pass {
            code,
            tokens,
            significant,
            classes,
            stack: Vec::new(),
            statement: Statement::default(),
            params_closed: false,
            typeof_next: false,
        }
    }

    fn run(mut self) -> Vec<Option<Class>> {
        let mut at = 0;
        while at < self.significant.len() {
            if self.in_type() {
                // A type that ends at this token gives it back to the code around it.
                if self.type_token(at) {
                    at += 1;
                }
            } else {
                self.code_token(at);
                at += 1;
            }
        }
        self.classes
    }

    fn kind(&self, at: usize) -> Option<Kind> {
        self.significant.get(at).map(|&index| self.tokens[index].kind)
    }

    fn before(&self, at: usize) -> Option<Kind> {
        at.checked_sub(1).and_then(|at| self.kind(at))
    }

    fn text(&self, at: usize) -> &'a str {
        let token = &self.tokens[self.significant[at]];
        self.code.get(token.start..token.end).unwrap_or("")
    }

    /// Whether the token after `at` starts where it ends, with no space or comment between.
    fn touches_next(&self, at: usize) -> bool {
        match (self.significant.get(at), self.significant.get(at + 1)) {
            (Some(&this), Some(&next)) => self.tokens[this].end == self.tokens[next].start,
            _ => false,
        }
    }

    fn set(&mut self, at: usize, class: Option<Class>) {
        self.classes[self.significant[at]] = class;
    }

    fn top(&self) -> Option<Open> {
        self.stack.last().map(|frame| frame.open)
    }

    fn in_type(&self) -> bool {
        matches!(
            self.top(),
            Some(Open::Type | Open::TypeParen | Open::TypeBracket | Open::TypeTable | Open::TypeAngle)
        )
    }

    /// Starts a type, pausing the statement around it.
    fn start_type(&mut self, expect: bool) {
        let paused = std::mem::take(&mut self.statement);
        self.stack.push(Frame { paused, ..Frame::typed(Open::Type, expect) });
    }

    /// Pops frames up to and including the innermost `open`, if there is one.
    fn close(&mut self, open: Open) {
        if let Some(index) = self.stack.iter().rposition(|frame| frame.open == open) {
            self.stack.truncate(index);
        }
    }

    fn code_token(&mut self, at: usize) {
        let statement = std::mem::take(&mut self.statement);
        let params_closed = std::mem::take(&mut self.params_closed);
        match self.kind(at) {
            Some(Kind::Name) => self.code_name(at, statement),
            Some(Kind::Symbol(symbol)) => self.code_symbol(at, symbol, statement, params_closed),
            _ => {}
        }
    }

    fn code_name(&mut self, at: usize, statement: Statement) {
        let text = self.text(at);
        let before = self.before(at);
        let next = self.kind(at + 1);
        let after_dot = is(before, Symbol::Dot) || is(before, Symbol::Colon);
        let class = if is(before, Symbol::AtSign) || self.top() == Some(Open::Attributes) {
            Some(Class::Attribute)
        } else if statement.header {
            // `function a.b:c`: the last name is the function's.
            self.statement.header = true;
            if is(next, Symbol::Dot) || is(next, Symbol::Colon) {
                if after_dot { Some(Class::Property) } else { global(text) }
            } else {
                Some(Class::Function)
            }
        } else if statement.binding == Binding::Name {
            self.statement.binding = Binding::After;
            None
        } else if statement.declaration == Declaration::Name {
            self.statement.declaration = Declaration::Body;
            Some(Class::Type)
        } else if after_dot {
            Some(if calls(next) { Class::Function } else { Class::Property })
        } else if self.top() == Some(Open::Params) {
            (text == "self").then_some(Class::Builtin)
        } else if self.top() == Some(Open::Table)
            && (is(before, Symbol::LeftBrace) || is(before, Symbol::Comma) || is(before, Symbol::Semicolon))
            && is(next, Symbol::Equal)
        {
            Some(Class::Property)
        } else if let Some(class) = self.contextual(at, text, before, next) {
            Some(class)
        } else if let Some(class) = global(text) {
            Some(class)
        } else {
            calls(next).then_some(Class::Function)
        };
        self.set(at, class);
    }

    /// `continue`, `export`, `type` and `typeof` where they act as keywords.
    fn contextual(&mut self, at: usize, text: &str, before: Option<Kind>, next: Option<Kind>) -> Option<Class> {
        let after_local = is(before, Symbol::Local);
        match text {
            "continue" if !after_local && !continues_expression(next) => Some(Class::Keyword),
            "export" if next == Some(Kind::Name) && self.text(at + 1) == "type" => Some(Class::Keyword),
            "type" if !after_local && next == Some(Kind::Name) => {
                self.statement.declaration = Declaration::Name;
                Some(Class::Keyword)
            }
            "type" if !after_local && is(next, Symbol::Function) => Some(Class::Keyword),
            _ => None,
        }
    }

    fn code_symbol(&mut self, at: usize, symbol: Symbol, statement: Statement, params_closed: bool) {
        let before = self.before(at);
        match symbol {
            Symbol::Function => {
                self.stack.push(Frame::new(Open::Block));
                self.statement.header = true;
            }
            Symbol::Do | Symbol::Then | Symbol::Repeat => self.stack.push(Frame::new(Open::Block)),
            Symbol::End | Symbol::Until | Symbol::ElseIf => self.close(Open::Block),
            Symbol::Local if !is(self.kind(at + 1), Symbol::Function) => self.statement.binding = Binding::Name,
            Symbol::For => self.statement.binding = Binding::Name,
            Symbol::LeftParen => {
                self.stack.push(Frame::new(if statement.header { Open::Params } else { Open::Paren }));
            }
            Symbol::RightParen => match self.top() {
                Some(Open::Params) => {
                    self.stack.pop();
                    self.params_closed = true;
                }
                Some(Open::Paren) => {
                    self.stack.pop();
                }
                Some(Open::Typeof) => {
                    // Back in the type after `typeof(...)`.
                    self.stack.pop();
                    if let Some(frame) = self.stack.last_mut() {
                        frame.expect = false;
                    }
                }
                _ => {}
            },
            Symbol::LeftBracket => {
                let open = if is(before, Symbol::AtSign) { Open::Attributes } else { Open::Bracket };
                self.stack.push(Frame::new(open));
            }
            Symbol::RightBracket => {
                if matches!(self.top(), Some(Open::Bracket | Open::Attributes)) {
                    self.stack.pop();
                }
            }
            Symbol::LeftBrace => self.stack.push(Frame::new(Open::Table)),
            Symbol::RightBrace => {
                if self.top() == Some(Open::Table) {
                    self.stack.pop();
                }
            }
            Symbol::Dot if statement.header => self.statement.header = true,
            Symbol::Colon if statement.header => self.statement.header = true,
            Symbol::Colon => {
                let parameter = self.top() == Some(Open::Params)
                    && (before == Some(Kind::Name) || is(before, Symbol::Ellipsis));
                // `a:b(...)` calls a method; any other `:` starts a type, as in API signatures.
                let method = self.kind(at + 1) == Some(Kind::Name) && self.touches_next(at) && calls(self.kind(at + 2));
                if params_closed || parameter || statement.binding == Binding::After || !method {
                    self.statement.binding = statement.binding;
                    self.start_type(true);
                }
            }
            Symbol::Comma if statement.binding == Binding::After => self.statement.binding = Binding::Name,
            Symbol::LessThan if statement.header || statement.declaration == Declaration::Body => {
                // Generic parameters: `function f<T>(` or `type F<T> =`.
                self.statement = statement;
                self.set(at, Some(Class::Punctuation));
                self.start_type(false);
                self.stack.push(Frame::typed(Open::TypeAngle, true));
            }
            Symbol::Equal if statement.declaration == Declaration::Body => self.start_type(true),
            Symbol::TwoColons | Symbol::ThinArrow => self.start_type(true),
            _ => {}
        }
    }

    /// Reads a token of a type; `false` when the type ended before it.
    fn type_token(&mut self, at: usize) -> bool {
        let Some(frame) = self.stack.last().copied() else { return false };
        let next = self.kind(at + 1);
        let open = frame.open;
        let consumed = match self.kind(at) {
            Some(Kind::Name) => self.type_name(at, frame, next),
            Some(Kind::Str | Kind::Interp(_)) if frame.expect => self.operand(),
            Some(Kind::Symbol(symbol)) => match symbol {
                Symbol::Nil | Symbol::True | Symbol::False if frame.expect => self.operand(),
                // `Module.Type`
                Symbol::Dot if !frame.expect && self.before(at) == Some(Kind::Name) => self.expect(),
                Symbol::Ellipsis => true,
                Symbol::Pipe | Symbol::Ampersand | Symbol::ThinArrow => self.expect(),
                Symbol::QuestionMark => !frame.expect,
                Symbol::LessThan => {
                    // `Foo<T>`, or the generics of a function type: `<T>(T) -> T`.
                    self.set(at, Some(Class::Punctuation));
                    self.stack.push(Frame { generic: frame.expect, ..Frame::typed(Open::TypeAngle, true) });
                    true
                }
                Symbol::GreaterThan if open == Open::TypeAngle => {
                    self.set(at, Some(Class::Punctuation));
                    self.stack.pop();
                    self.top_frame().expect = frame.generic;
                    true
                }
                Symbol::LeftParen if self.typeof_next => {
                    self.typeof_next = false;
                    self.stack.push(Frame::new(Open::Typeof));
                    true
                }
                Symbol::LeftParen if frame.expect => {
                    self.stack.push(Frame::typed(Open::TypeParen, true));
                    true
                }
                Symbol::LeftBrace if frame.expect => {
                    self.stack.push(Frame::typed(Open::TypeTable, true));
                    true
                }
                Symbol::LeftBracket if open == Open::TypeTable && frame.field => {
                    // An indexer: `{ [K]: V }`.
                    self.top_frame().field = false;
                    self.stack.push(Frame::typed(Open::TypeBracket, true));
                    true
                }
                Symbol::RightParen if open == Open::TypeParen => self.close_operand(),
                Symbol::RightBrace if open == Open::TypeTable => self.close_operand(),
                Symbol::RightBracket if open == Open::TypeBracket => {
                    self.stack.pop();
                    true
                }
                Symbol::Colon if matches!(open, Open::TypeTable | Open::TypeParen) => self.expect(),
                Symbol::Comma if matches!(open, Open::TypeParen | Open::TypeAngle | Open::TypeTable) => {
                    let top = self.top_frame();
                    top.expect = true;
                    top.field = open == Open::TypeTable;
                    true
                }
                Symbol::Semicolon if open == Open::TypeTable => {
                    let top = self.top_frame();
                    top.expect = true;
                    top.field = true;
                    true
                }
                // A default: `<T = number>`.
                Symbol::Equal if open == Open::TypeAngle => self.expect(),
                _ => false,
            },
            _ => false,
        };
        if !consumed {
            // The type ends here; brackets left open in it are dropped.
            self.typeof_next = false;
            while let Some(frame) = self.stack.pop() {
                if frame.open == Open::Type {
                    self.statement = frame.paused;
                    break;
                }
            }
        }
        consumed
    }

    fn type_name(&mut self, at: usize, frame: Frame, next: Option<Kind>) -> bool {
        let text = self.text(at);
        if frame.open == Open::TypeTable && frame.field {
            if (text == "read" || text == "write") && matches!(next, Some(Kind::Name | Kind::Symbol(Symbol::LeftBracket))) {
                self.set(at, Some(Class::Keyword));
            } else if is(next, Symbol::Colon) {
                self.set(at, Some(Class::Property));
                self.top_frame().field = false;
            } else {
                // `{ T }`, an array.
                self.set(at, Some(Class::Type));
                let top = self.top_frame();
                top.field = false;
                top.expect = false;
            }
            return true;
        }
        if !frame.expect {
            return false;
        }
        if frame.open == Open::TypeParen && is(next, Symbol::Colon) {
            // A parameter name: `(name: T) -> U`.
            self.set(at, (text == "self").then_some(Class::Builtin));
        } else if text == "typeof" && is(next, Symbol::LeftParen) {
            self.set(at, Some(Class::Keyword));
            self.typeof_next = true;
        } else {
            self.set(at, Some(Class::Type));
            self.top_frame().expect = false;
        }
        true
    }

    fn top_frame(&mut self) -> &mut Frame {
        // Only called while a type frame is open; the dummy keeps this panic-free regardless.
        if self.stack.is_empty() {
            self.stack.push(Frame::new(Open::Block));
        }
        let last = self.stack.len() - 1;
        &mut self.stack[last]
    }

    /// An operand of the type was read.
    fn operand(&mut self) -> bool {
        self.top_frame().expect = false;
        true
    }

    /// An operand comes next.
    fn expect(&mut self) -> bool {
        self.top_frame().expect = true;
        true
    }

    /// Closes a `(...)` or `{...}` of the type, which is then an operand.
    fn close_operand(&mut self) -> bool {
        self.stack.pop();
        self.operand()
    }
}

fn is(kind: Option<Kind>, symbol: Symbol) -> bool {
    kind == Some(Kind::Symbol(symbol))
}

/// Whether a name followed by `next` is called: `f(x)`, `f "x"`, `f { x }`.
fn calls(next: Option<Kind>) -> bool {
    matches!(
        next,
        Some(Kind::Str | Kind::Symbol(Symbol::LeftParen | Symbol::LeftBrace))
    )
}

/// Whether `next` makes the name before it part of an expression, so `continue` is a name.
fn continues_expression(next: Option<Kind>) -> bool {
    match next {
        Some(Kind::Str | Kind::Interp(_)) => true,
        Some(Kind::Symbol(symbol)) => matches!(
            symbol,
            Symbol::LeftParen
                | Symbol::LeftBrace
                | Symbol::LeftBracket
                | Symbol::Dot
                | Symbol::Colon
                | Symbol::TwoColons
                | Symbol::Comma
                | Symbol::Equal
                | Symbol::PlusEqual
                | Symbol::MinusEqual
                | Symbol::StarEqual
                | Symbol::SlashEqual
                | Symbol::DoubleSlashEqual
                | Symbol::PercentEqual
                | Symbol::CaretEqual
                | Symbol::TwoDotsEqual
        ),
        _ => false,
    }
}

/// `self` and the globals Roblox scripts start with.
fn global(name: &str) -> Option<Class> {
    (name == "self" || crate::roblox_global(name) || matches!(name, "io" | "load" | "dofile" | "loadfile" | "package"))
        .then_some(Class::Builtin)
}

fn default_class(kind: Kind) -> Option<Class> {
    Some(match kind {
        Kind::Name => return None,
        Kind::Str | Kind::Interp(_) => Class::String,
        Kind::Number => Class::Number,
        Kind::Comment => Class::Comment,
        Kind::Symbol(symbol) => match symbol {
            Symbol::And
            | Symbol::Break
            | Symbol::Do
            | Symbol::Else
            | Symbol::ElseIf
            | Symbol::End
            | Symbol::For
            | Symbol::Function
            | Symbol::If
            | Symbol::In
            | Symbol::Local
            | Symbol::Not
            | Symbol::Or
            | Symbol::Repeat
            | Symbol::Return
            | Symbol::Then
            | Symbol::Until
            | Symbol::While => Class::Keyword,
            Symbol::True | Symbol::False | Symbol::Nil => Class::Constant,
            Symbol::AtSign => Class::Attribute,
            Symbol::Colon
            | Symbol::Comma
            | Symbol::Dot
            | Symbol::Semicolon
            | Symbol::LeftParen
            | Symbol::RightParen
            | Symbol::LeftBracket
            | Symbol::RightBracket
            | Symbol::LeftBrace
            | Symbol::RightBrace => Class::Punctuation,
            _ => Class::Operator,
        },
    })
}
