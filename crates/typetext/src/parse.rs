//! Linear-time recursive descent over [`crate::lex`] tokens. Precedence, loosest first: `|`, `&`,
//! postfix `?`, prefix `~`; a function's return runs as far right as it can, as in Luau.
//! Error messages are built out of line to keep the recursive stack frames small.

use crate::lex::{Tok, Token, lex};
use crate::{Access, Entry, Function, Pack, Param, ParseError, Tail, Type};

/// Deeper nesting than this is an error rather than a stack overflow.
const MAX_DEPTH: u32 = 96;

pub(crate) fn parse(src: &str) -> Result<Type, ParseError> {
    let tokens = lex(src)?;
    let mut parser = Parser {
        src,
        tokens,
        pos: 0,
        depth: 0,
        truncated: false,
        cut: false,
    };
    parser.top()
}

struct Parser<'a> {
    src: &'a str,
    tokens: Vec<Token>,
    pos: usize,
    depth: u32,
    /// The truncation marker was read: missing closing brackets at the end are fine.
    truncated: bool,
    /// The marker came after a complete type, so the result is [`Type::Truncated`].
    cut: bool,
}

/// What a `(...)` holds: function parameters, a type pack, or one parenthesized type.
#[derive(Default)]
struct Group {
    params: Vec<Param>,
    tail: Option<Tail>,
}

impl Group {
    /// The type inside `(T)` or `(x: T)`, or the group back when it is not one type.
    fn into_single(mut self) -> Result<Type, Group> {
        if self.params.len() == 1 && self.tail.is_none() {
            Ok(self.params.remove(0).ty)
        } else {
            Err(self)
        }
    }

    fn into_pack(self) -> Pack {
        Pack {
            types: self.params.into_iter().map(|p| p.ty).collect(),
            tail: self.tail,
        }
    }
}

impl Parser<'_> {
    fn kind(&self) -> &Tok {
        self.kind_at(0)
    }

    fn kind_at(&self, ahead: usize) -> &Tok {
        let last = self.tokens.len() - 1;
        &self.tokens[(self.pos + ahead).min(last)].kind
    }

    fn text_at(&self, ahead: usize) -> &str {
        let last = self.tokens.len() - 1;
        let token = &self.tokens[(self.pos + ahead).min(last)];
        &self.src[token.start..token.end]
    }

    fn bump(&mut self) {
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
    }

    fn is_punct(&self, c: u8) -> bool {
        *self.kind() == Tok::Punct(c)
    }

    fn is_punct_at(&self, ahead: usize, c: u8) -> bool {
        *self.kind_at(ahead) == Tok::Punct(c)
    }

    fn eat_punct(&mut self, c: u8) -> bool {
        let found = self.is_punct(c);
        if found {
            self.bump();
        }
        found
    }

    fn is_name(&self, ahead: usize, name: &str) -> bool {
        *self.kind_at(ahead) == Tok::Name && self.text_at(ahead) == name
    }

    /// "expected `what`, found ..." at the current token.
    #[cold]
    #[inline(never)]
    fn unexpected(&self, what: &str) -> ParseError {
        let found = match self.kind() {
            Tok::Eof => "the end".to_owned(),
            _ => format!("`{}`", self.text_at(0)),
        };
        ParseError {
            offset: self.tokens[self.pos].start,
            message: format!("expected {what}, found {found}"),
        }
    }

    #[cold]
    #[inline(never)]
    fn error_at(&self, token: usize, message: &str) -> ParseError {
        ParseError {
            offset: self.tokens[token].start,
            message: message.to_owned(),
        }
    }

    fn expect(&mut self, c: u8) -> Result<(), ParseError> {
        if self.eat_punct(c) {
            Ok(())
        } else {
            Err(self.unexpected(punct_name(c)))
        }
    }

    /// A closing bracket, which truncated text may lack.
    fn close(&mut self, c: u8) -> Result<(), ParseError> {
        if self.eat_punct(c) {
            return Ok(());
        }
        if *self.kind() == Tok::Truncated {
            self.bump();
            self.truncated = true;
            self.cut = true;
            return Ok(());
        }
        if self.truncated && *self.kind() == Tok::Eof {
            return Ok(());
        }
        Err(self.unexpected(punct_name(c)))
    }

    fn take_name(&mut self) -> Result<String, ParseError> {
        if *self.kind() != Tok::Name {
            return Err(self.unexpected("a name"));
        }
        let name = self.text_at(0).to_owned();
        self.bump();
        Ok(name)
    }

    fn enter(&mut self) -> Result<(), ParseError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            Err(self.error_at(self.pos, "the type is nested too deeply"))
        } else {
            Ok(())
        }
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    /// The whole text: a type or pack, then cycle bindings (`where t1 = ...`).
    fn top(&mut self) -> Result<Type, ParseError> {
        let mut ty = self.type_or_pack()?;
        if self.is_name(0, "where") && *self.kind_at(1) == Tok::Name && self.is_punct_at(2, b'=') {
            self.bump();
            let mut bindings = Vec::new();
            loop {
                let name = self.take_name()?;
                self.expect(b'=')?;
                bindings.push((name, self.type_or_pack()?));
                if !(self.eat_punct(b';') || self.eat_punct(b',')) {
                    break;
                }
            }
            ty = Type::Cycle {
                body: Box::new(ty),
                bindings,
            };
        }
        if *self.kind() == Tok::Truncated {
            self.bump();
            self.truncated = true;
            self.cut = true;
        }
        if *self.kind() != Tok::Eof {
            return Err(self.unexpected("the end of the type"));
        }
        Ok(if self.cut {
            Type::Truncated(Box::new(ty))
        } else {
            ty
        })
    }

    /// A type, or a type pack where one may stand: a return, a generic argument.
    fn type_or_pack(&mut self) -> Result<Type, ParseError> {
        match self.kind() {
            Tok::Punct(b'(') => {
                self.bump();
                let group = self.group()?;
                if *self.kind() == Tok::Arrow {
                    return self.function(Vec::new(), group);
                }
                match group.into_single() {
                    Ok(ty) => self.type_from(Some(ty)),
                    Err(group) => Ok(Type::Pack(group.into_pack())),
                }
            }
            Tok::Ellipsis => {
                self.bump();
                let ty = self.type_from(None)?;
                Ok(Type::Pack(Pack {
                    types: Vec::new(),
                    tail: Some(Tail::Variadic(Box::new(ty))),
                }))
            }
            Tok::Name if *self.kind_at(1) == Tok::Ellipsis => {
                let name = self.take_name()?;
                self.bump();
                Ok(Type::Pack(Pack {
                    types: Vec::new(),
                    tail: Some(Tail::Generic(name)),
                }))
            }
            _ => self.type_from(None),
        }
    }

    /// A union of intersections; `first` is an operand the caller already read.
    fn type_from(&mut self, mut first: Option<Type>) -> Result<Type, ParseError> {
        self.enter()?;
        if first.is_none() {
            self.eat_punct(b'|');
        }
        let mut union = Vec::new();
        loop {
            if first.is_none() {
                self.eat_punct(b'&');
            }
            let mut intersection = Vec::new();
            loop {
                let operand = match first.take() {
                    Some(ty) => ty,
                    None => self.operand()?,
                };
                intersection.push(self.optional(operand));
                if !self.eat_punct(b'&') {
                    break;
                }
            }
            union.push(collapse(intersection, Type::Intersection));
            if !self.eat_punct(b'|') {
                break;
            }
        }
        self.leave();
        Ok(collapse(union, Type::Union))
    }

    /// Wraps `ty` once for each `?` that follows.
    fn optional(&mut self, mut ty: Type) -> Type {
        while self.eat_punct(b'?') {
            ty = Type::Optional(Box::new(ty));
        }
        ty
    }

    /// An operand of `|` and `&` before its `?`: `~`s, then a simple type.
    fn operand(&mut self) -> Result<Type, ParseError> {
        let mut negations = 0;
        while self.eat_punct(b'~') {
            negations += 1;
        }
        let mut ty = self.simple()?;
        for _ in 0..negations {
            ty = Type::Negation(Box::new(ty));
        }
        Ok(ty)
    }

    fn simple(&mut self) -> Result<Type, ParseError> {
        match self.kind() {
            Tok::Name => self.named(),
            Tok::Str(value) => {
                let value = value.clone();
                self.bump();
                Ok(Type::String(value))
            }
            Tok::Punct(b'{') => self.table(),
            Tok::Punct(b'(') => self.parenthesized(),
            Tok::Punct(b'<') => self.angle(),
            Tok::Star | Tok::Truncated => Ok(self.placeholder()),
            _ => Err(self.unexpected("a type")),
        }
    }

    fn placeholder(&mut self) -> Type {
        if *self.kind() == Tok::Truncated {
            self.truncated = true;
        }
        let text = self.text_at(0).to_owned();
        self.bump();
        Type::Placeholder(text)
    }

    /// At `(` in a type: a function type or a parenthesized type.
    fn parenthesized(&mut self) -> Result<Type, ParseError> {
        let open = self.pos;
        self.bump();
        let group = self.group()?;
        if *self.kind() == Tok::Arrow {
            return self.function(Vec::new(), group);
        }
        group
            .into_single()
            .map_err(|_| self.error_at(open, "a type pack is not a type here"))
    }

    /// `true`, `false`, `typeof(...)`, `Name`, `A.B`, `Name<args>`; `negate<T>` is `~T`.
    fn named(&mut self) -> Result<Type, ParseError> {
        match self.text_at(0) {
            "true" | "false" => {
                let value = self.text_at(0) == "true";
                self.bump();
                return Ok(Type::Boolean(value));
            }
            "typeof" if self.is_punct_at(1, b'(') => return self.type_of(),
            _ => {}
        }
        let mut name = self.take_name()?;
        while self.is_punct(b'.') && *self.kind_at(1) == Tok::Name {
            self.bump();
            name.push('.');
            name.push_str(self.text_at(0));
            self.bump();
        }
        let mut args = Vec::new();
        if self.eat_punct(b'<') {
            if self.eat_punct(b'>') {
                args.push(Type::Pack(Pack::default()));
            } else {
                loop {
                    args.push(self.type_or_pack()?);
                    if !self.eat_punct(b',') {
                        break;
                    }
                }
                self.close(b'>')?;
            }
        }
        if name == "negate" && args.len() == 1 && !matches!(args[0], Type::Pack(_)) {
            return Ok(Type::Negation(Box::new(args.remove(0))));
        }
        Ok(Type::Name { name, args })
    }

    /// `typeof(...)`, keeping the expression text as written.
    fn type_of(&mut self) -> Result<Type, ParseError> {
        self.bump();
        let open = self.pos;
        let mut level = 0usize;
        loop {
            match self.kind() {
                Tok::Punct(b'(') => level += 1,
                Tok::Punct(b')') => {
                    level -= 1;
                    if level == 0 {
                        break;
                    }
                }
                Tok::Eof => return Err(self.error_at(open, "unclosed `typeof(`")),
                _ => {}
            }
            self.bump();
        }
        let inner = &self.src[self.tokens[open].end..self.tokens[self.pos].start];
        let ty = Type::Typeof(inner.trim().to_owned());
        self.bump();
        Ok(ty)
    }

    /// At `<`: a generic function (`<T, U...>(T) -> U...`) or a placeholder such as `<Cycle>`.
    fn angle(&mut self) -> Result<Type, ParseError> {
        let open = self.pos;
        let mut close = open + 1;
        while !matches!(self.tokens[close].kind, Tok::Punct(b'>') | Tok::Eof) {
            close += 1;
        }
        if self.tokens[close].kind == Tok::Eof {
            return Err(self.error_at(open, "unclosed `<`"));
        }
        if self.tokens[close + 1].kind != Tok::Punct(b'(') {
            let text = self.src[self.tokens[open].start..self.tokens[close].end].to_owned();
            self.pos = close + 1;
            return Ok(Type::Placeholder(text));
        }
        self.bump();
        let mut generics = Vec::new();
        loop {
            let mut name = self.take_name()?;
            if *self.kind() == Tok::Ellipsis {
                self.bump();
                name.push_str("...");
            }
            generics.push(name);
            if !self.eat_punct(b',') {
                break;
            }
        }
        self.expect(b'>')?;
        self.expect(b'(')?;
        let group = self.group()?;
        if *self.kind() != Tok::Arrow {
            return Err(self.unexpected("`->`"));
        }
        self.function(generics, group)
    }

    /// After `(`: parameters or a type list, through the `)`.
    fn group(&mut self) -> Result<Group, ParseError> {
        let mut group = Group::default();
        if self.eat_punct(b')') {
            return Ok(group);
        }
        loop {
            match self.kind() {
                Tok::Ellipsis => {
                    self.bump();
                    self.eat_punct(b':');
                    group.tail = Some(
                        if *self.kind() == Tok::Name && *self.kind_at(1) == Tok::Ellipsis {
                            let name = self.take_name()?;
                            self.bump();
                            Tail::Generic(name)
                        } else {
                            Tail::Variadic(Box::new(self.type_from(None)?))
                        },
                    );
                    break;
                }
                Tok::Name if *self.kind_at(1) == Tok::Ellipsis => {
                    let name = self.take_name()?;
                    self.bump();
                    group.tail = Some(Tail::Generic(name));
                    break;
                }
                Tok::Name if self.is_punct_at(1, b':') => {
                    let name = self.take_name()?;
                    self.bump();
                    let ty = self.type_from(None)?;
                    group.params.push(Param {
                        name: Some(name),
                        ty,
                    });
                }
                _ => {
                    let ty = self.type_from(None)?;
                    group.params.push(Param { name: None, ty });
                }
            }
            if !self.eat_punct(b',') {
                break;
            }
        }
        self.close(b')')?;
        Ok(group)
    }

    /// At `->`, with the generics and parameters read.
    fn function(&mut self, generics: Vec<String>, group: Group) -> Result<Type, ParseError> {
        self.bump();
        let returns = match self.type_or_pack()? {
            Type::Pack(pack) => pack,
            ty => Pack {
                types: vec![ty],
                tail: None,
            },
        };
        Ok(Type::Function(Box::new(Function {
            generics,
            params: group.params,
            variadic: group.tail,
            returns,
        })))
    }

    /// At `{`: a table type, `{T}`, or the old `{ @metatable M, T }`.
    fn table(&mut self) -> Result<Type, ParseError> {
        self.bump();
        if self.is_punct(b'@') && self.is_name(1, "metatable") {
            return self.old_metatable();
        }
        let mut entries = Vec::new();
        while !self.is_punct(b'}') && *self.kind() != Tok::Truncated {
            let access = self.access();
            if self.is_punct(b'[') {
                entries.push(self.bracketed(access)?);
            } else if *self.kind() == Tok::Name && self.is_punct_at(1, b':') {
                let key = self.take_name()?;
                self.bump();
                let ty = self.type_from(None)?;
                entries.push(Entry::Prop { access, key, ty });
            } else if access == Access::ReadWrite && entries.is_empty() {
                // `{T}`: an array.
                let value = self.type_from(None)?;
                self.close(b'}')?;
                return Ok(Type::Table(vec![Entry::Indexer {
                    access,
                    key: Type::name("number"),
                    value,
                }]));
            } else {
                return Err(self.unexpected("a table field"));
            }
            if !(self.eat_punct(b',') || self.eat_punct(b';')) {
                break;
            }
        }
        self.close(b'}')?;
        Ok(Type::Table(entries))
    }

    /// `read` or `write` before a field, unless it is the field's name.
    fn access(&mut self) -> Access {
        let access = match self.text_at(0) {
            "read" => Access::Read,
            "write" => Access::Write,
            _ => return Access::ReadWrite,
        };
        if *self.kind() == Tok::Name && (*self.kind_at(1) == Tok::Name || self.is_punct_at(1, b'['))
        {
            self.bump();
            access
        } else {
            Access::ReadWrite
        }
    }

    /// At `[` in a table: `["key"]: T` or an indexer `[K]: V`.
    fn bracketed(&mut self, access: Access) -> Result<Entry, ParseError> {
        if let Tok::Str(key) = self.kind_at(1)
            && self.is_punct_at(2, b']')
        {
            let key = key.clone();
            self.pos += 3;
            self.expect(b':')?;
            let ty = self.type_from(None)?;
            return Ok(Entry::Prop { access, key, ty });
        }
        self.bump();
        let key = self.type_from(None)?;
        self.expect(b']')?;
        self.expect(b':')?;
        let value = self.type_from(None)?;
        Ok(Entry::Indexer { access, key, value })
    }

    /// After `{` at `@metatable`: `{ @metatable M, T }` is `setmetatable<T, M>`.
    fn old_metatable(&mut self) -> Result<Type, ParseError> {
        self.bump();
        self.bump();
        let meta = self.type_from(None)?;
        self.expect(b',')?;
        let table = self.type_from(None)?;
        self.close(b'}')?;
        Ok(Type::Name {
            name: "setmetatable".to_owned(),
            args: vec![table, meta],
        })
    }
}

/// One member is that member; more make a union or an intersection.
fn collapse(mut members: Vec<Type>, make: fn(Vec<Type>) -> Type) -> Type {
    if members.len() == 1 {
        members.remove(0)
    } else {
        make(members)
    }
}

fn punct_name(c: u8) -> &'static str {
    match c {
        b'(' => "`(`",
        b')' => "`)`",
        b'{' => "`{`",
        b'}' => "`}`",
        b'[' => "`[`",
        b']' => "`]`",
        b'<' => "`<`",
        b'>' => "`>`",
        b',' => "`,`",
        b':' => "`:`",
        b'=' => "`=`",
        _ => "punctuation",
    }
}
