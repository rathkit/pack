//! What one pass leaves to do. The rewrites of a pass see the text it was given, and some of what they make could be written shorter still. A second pass
//! finds that, but it costs as much as the first and there is something to find in few places. So the first pass notes what it writes, token by token,
//! and this looks through the notes for the shapes that a second pass shortens: only the statements that have one are read again.
//!
//! A shape that is noted wrongly costs a little time, and one that is missed a few bytes: neither changes what the text does.

use crate::lexer::{Kind, Kw, Punct};

/// A kind of token, as far as the shapes tell them apart.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum K {
    /// `(`, `[`, `{` and what starts a template with values in it.
    Paren,
    Bracket,
    Brace,
    Head,
    /// What closes them.
    ParenEnd,
    BracketEnd,
    BraceEnd,
    Tail,
    Middle,
    Semi,
    Comma,
    Dot,
    Question,
    Colon,
    Bang,
    Arrow,
    Star,
    /// `||`, `&&`, `??`.
    Or,
    And,
    Nullish,
    /// `=` and its like.
    Assign,
    Operator,
    /// `in`, `typeof`, `await` and the like: words that stand beside a value.
    WordOperator,
    Name,
    Number,
    Text,
    /// A string that would be written with other quotes, and a template that could be a string.
    Quoted,
    If,
    Else,
    For,
    While,
    Do,
    With,
    Switch,
    Catch,
    Return,
    Function,
    Class,
    Async,
    New,
    Var,
    Let,
    /// `throw`, `break`, `case` and other words that start something that is no expression.
    Statement,
}

/// A token as it was written.
#[derive(Clone, Copy)]
pub(super) struct Note {
    pub at: u32,
    pub kind: K,
}

/// What a pass wrote.
#[derive(Default)]
pub(super) struct Notes {
    list: Vec<Note>,
    /// The statements of a function cannot be read apart from it (see `seen_by_name`).
    pub whole: bool,
    /// See `Options::old_null`.
    pub old_null: bool,
}

/// Whether `eval` or `with` can see a name of the text. Such a name is not changed, and a part that is read alone would take a local `Math` for the
/// global one.
pub(super) fn seen_by_name(sem: &crate::semantic::Semantic) -> bool {
    use crate::semantic::{scope_flags, symbol_flags};
    sem.scope(sem.root_scope()).flags & scope_flags::HAS_EVAL != 0 || sem.symbols().any(|(_, s)| s.flags & symbol_flags::DYNAMIC != 0)
}

/// Whether a template without values is as short as a string, and a string as one with `"`.
fn requoted(text: &str) -> bool {
    let bytes = text.as_bytes();
    let inside = bytes.get(1..bytes.len().saturating_sub(1)).unwrap_or_default();
    match bytes.first() {
        Some(b'`') => !inside.iter().any(|b| matches!(b, b'\n' | b'\\')) && !(inside.contains(&b'"') && inside.contains(&b'\'')),
        Some(b'\'') => !inside.contains(&b'"'),
        _ => false,
    }
}

fn word(text: &str) -> K {
    match text {
        "async" => K::Async,
        "let" => K::Let,
        "of" | "await" | "yield" => K::WordOperator,
        _ => K::Name,
    }
}

fn keyword(kw: Kw) -> K {
    match kw {
        Kw::If => K::If,
        Kw::Else => K::Else,
        Kw::For => K::For,
        Kw::While => K::While,
        Kw::Do => K::Do,
        Kw::With => K::With,
        Kw::Switch => K::Switch,
        Kw::Catch => K::Catch,
        Kw::Return => K::Return,
        Kw::Function => K::Function,
        Kw::Class => K::Class,
        Kw::New => K::New,
        Kw::Var => K::Var,
        Kw::Const => K::Let,
        Kw::In | Kw::Instanceof | Kw::Typeof | Kw::Delete | Kw::Void | Kw::Extends => K::WordOperator,
        Kw::This | Kw::Super | Kw::Null | Kw::True | Kw::False => K::Name,
        _ => K::Statement,
    }
}

fn punct(p: Punct) -> K {
    match p {
        Punct::LParen => K::Paren,
        Punct::LBracket => K::Bracket,
        Punct::LBrace => K::Brace,
        Punct::RParen => K::ParenEnd,
        Punct::RBracket => K::BracketEnd,
        Punct::RBrace => K::BraceEnd,
        Punct::Semi => K::Semi,
        Punct::Comma => K::Comma,
        Punct::Dot | Punct::QuestionDot => K::Dot,
        Punct::Question => K::Question,
        Punct::Colon => K::Colon,
        Punct::Bang => K::Bang,
        Punct::Arrow => K::Arrow,
        Punct::Star => K::Star,
        Punct::PipePipe => K::Or,
        Punct::AmpAmp => K::And,
        Punct::QuestionQuestion => K::Nullish,
        p if p.as_str().ends_with('=') && !matches!(p, Punct::EqEq | Punct::EqEqEq | Punct::NotEq | Punct::NotEqEq | Punct::LtEq | Punct::GtEq) => K::Assign,
        _ => K::Operator,
    }
}

impl Notes {
    pub fn with_capacity(tokens: usize) -> Notes {
        Notes { list: Vec::with_capacity(tokens), whole: false, old_null: false }
    }

    /// Adds the notes of a text that is written `by` bytes further on.
    pub fn append(&mut self, notes: Notes, by: usize) {
        self.list.extend(notes.list.into_iter().map(|n| Note { at: n.at + by as u32, kind: n.kind }));
    }

    pub fn push(&mut self, at: usize, kind: K) {
        self.list.push(Note { at: at as u32, kind });
    }

    /// A token of the source, written as `text`.
    pub fn token(&mut self, at: usize, kind: Kind, text: &str) {
        // `{ a }` with another name for what it reads: `a:b`.
        if kind == Kind::Ident && text.as_bytes().contains(&b':') {
            return self.text(at, text);
        }
        let kind = match kind {
            Kind::Punct(p) => punct(p),
            // `a.delete` is a name.
            Kind::Keyword(_) if self.list.last().is_some_and(|n| n.kind == K::Dot) => K::Name,
            Kind::Keyword(kw) => keyword(kw),
            Kind::Ident => word(text),
            Kind::Number | Kind::BigInt => K::Number,
            Kind::String | Kind::NoSubTemplate => if requoted(text) { K::Quoted } else { K::Text },
            Kind::TemplateHead => K::Head,
            Kind::TemplateMiddle => K::Middle,
            Kind::TemplateTail => K::Tail,
            Kind::Regex => K::Text,
            Kind::PrivateName | Kind::Eof => K::Name,
        };
        self.push(at, kind);
    }

    /// A text that a rewrite put where a token was: a few tokens of its own.
    pub fn text(&mut self, at: usize, text: &str) {
        // A part of a template that has taken constants in.
        match (text.as_bytes(), text.ends_with("${")) {
            ([b'`', ..], true) => return self.push(at, K::Head),
            ([b'}', _, ..], true) => return self.push(at, K::Middle),
            ([b'}', .., b'`'], false) => return self.push(at, K::Tail),
            _ => {}
        }
        let bytes = text.as_bytes();
        let mut i = 0;
        while let Some(&b) = bytes.get(i) {
            let start = i;
            i += 1;
            let kind = match b {
                b' ' | b'\n' => continue,
                b'"' | b'\'' | b'`' => {
                    while i < bytes.len() && bytes[i] != b {
                        i += if bytes[i] == b'\\' { 2 } else { 1 };
                    }
                    i = (i + 1).min(bytes.len());
                    if requoted(&text[start..i]) { K::Quoted } else { K::Text }
                }
                _ if super::is_word_byte(b) => {
                    while i < bytes.len() && (super::is_word_byte(bytes[i]) || (b.is_ascii_digit() && bytes[i] == b'.')) {
                        i += 1;
                    }
                    let word = &text[start..i];
                    match Kw::ALL.iter().find(|kw| b.is_ascii_lowercase() && kw.as_str() == word) {
                        Some(&kw) => keyword(kw),
                        None if b.is_ascii_digit() => K::Number,
                        None => self::word(word),
                    }
                }
                b'(' => K::Paren,
                b')' => K::ParenEnd,
                b'[' => K::Bracket,
                b']' => K::BracketEnd,
                b'{' => K::Brace,
                b'}' => K::BraceEnd,
                b';' => K::Semi,
                b',' => K::Comma,
                b':' => K::Colon,
                b'.' => K::Dot,
                b'!' if bytes.get(i) != Some(&b'=') => K::Bang,
                b'?' if bytes.get(i) == Some(&b'.') => {
                    i += 1;
                    K::Dot
                }
                b'?' if bytes.get(i) != Some(&b'?') => K::Question,
                _ => {
                    while bytes.get(i).is_some_and(|b| matches!(b, b'=' | b'&' | b'|' | b'?' | b'<' | b'>' | b'*')) {
                        i += 1;
                    }
                    match &text[start..i] {
                        "=>" => K::Arrow,
                        "||" => K::Or,
                        "&&" => K::And,
                        "??" => K::Nullish,
                        "=" => K::Assign,
                        _ => K::Operator,
                    }
                }
            };
            self.push(at + start, kind);
        }
    }
}

const NONE: u32 = u32::MAX;
const LONG_NAME: u32 = u32::MAX - 1;

/// For each token that is a name of one or two letters: where the same name stands next.
fn next_places(notes: &[Note], out: &str) -> Vec<u32> {
    let bytes = out.as_bytes();
    let mut again = vec![LONG_NAME; notes.len()];
    // By the letters of the name, the last place it was seen at, going back from the end.
    let mut seen = vec![NONE; 128 * 128];
    for i in (0..notes.len()).rev() {
        if notes[i].kind != K::Name || (i > 0 && notes[i - 1].kind == K::Dot) {
            continue;
        }
        let at = notes[i].at as usize;
        let letter = |k: usize| bytes.get(at + k).copied().filter(|&b| super::is_word_byte(b));
        let slot = match (letter(0), letter(1), letter(2)) {
            (Some(a @ 0..128), None, _) => a as usize,
            (Some(a @ 0..128), Some(b @ 0..128), None) => a as usize * 128 + b as usize,
            _ => continue,
        };
        // `{a:b}` names a property.
        let key = notes.get(i + 1).is_some_and(|n| n.kind == K::Colon) && i > 0 && matches!(notes[i - 1].kind, K::Brace | K::Comma);
        again[i] = seen[slot];
        if !key {
            seen[slot] = i as u32;
        }
    }
    again
}

struct Shapes<'a> {
    notes: &'a [Note],
    out: &'a str,
    /// The bracket that goes with each bracket.
    pair: Vec<u32>,
    /// The bracket each token stands in.
    inside: Vec<u32>,
    whole: bool,
    old_null: bool,
    /// The text is all of a bundle.
    alone: bool,
    /// Its statements are not joined with commas.
    small: bool,
    /// For a name that no `.` stands before: where the same one is next. `LONG_NAME` for one that is not followed.
    again: Vec<u32>,
    /// The tokens at which something was found, in order.
    found: Vec<usize>,
}

impl Shapes<'_> {
    fn kind(&self, i: usize) -> Option<K> {
        self.notes.get(i).map(|n| n.kind)
    }

    fn before(&self, i: usize) -> Option<K> {
        i.checked_sub(1).and_then(|i| self.kind(i))
    }

    fn text(&self, i: usize) -> &str {
        let from = self.notes[i].at as usize;
        let to = self.notes.get(i + 1).map_or(self.out.len(), |n| n.at as usize);
        self.out[from..to].trim_end()
    }

    fn pair(&self, i: usize) -> usize {
        self.pair[i] as usize
    }

    /// The token after the bracketed one that starts at `i`, or after `i`.
    fn past(&self, i: usize) -> usize {
        if matches!(self.notes[i].kind, K::Paren | K::Bracket | K::Brace | K::Head) { self.pair(i) + 1 } else { i + 1 }
    }

    /// Whether an expression statement may start at `i`.
    fn expression(&self, i: usize) -> bool {
        let Some(kind) = self.kind(i) else { return false };
        let other = matches!(kind, K::Brace | K::BraceEnd | K::Semi | K::Else | K::If | K::For | K::While | K::Do | K::With | K::Switch | K::Return | K::Function | K::Class | K::Async | K::Var | K::Let | K::Statement | K::ParenEnd | K::BracketEnd | K::Tail | K::Middle);
        !other && self.kind(i + 1) != Some(K::Colon)
    }

    /// Whether one of the tokens from `from` to `to`, and not in brackets among them, is one of `kinds`.
    fn has(&self, mut from: usize, to: usize, kinds: &[K]) -> bool {
        while from < to {
            if kinds.contains(&self.notes[from].kind) {
                return true;
            }
            from = self.past(from);
        }
        false
    }

    /// Where the expression statement at `i` ends: after its `;`, or at the `}` around it.
    fn end(&self, mut i: usize) -> Option<usize> {
        if !self.expression(i) {
            return None;
        }
        loop {
            match self.kind(i) {
                None | Some(K::BraceEnd) => return Some(i),
                Some(K::Semi) => return Some(i + 1),
                _ => i = self.past(i),
            }
        }
    }

    /// Whether the `if` at `i` is one that could be an expression, and shorter as one.
    fn if_expression(&self, mut i: usize) -> bool {
        loop {
            let close = self.pair(i + 1);
            let Some(end) = self.end(close + 1) else { return false };
            if self.kind(end) != Some(K::Else) {
                // `if(a)b,c` and `if(a||b)c` are as long as `a&&(b,c)` and `(a||b)&&c`.
                return !self.has(close + 1, end, &[K::Comma]) && !self.has(i + 2, close, &[K::Or, K::Question, K::Nullish, K::Comma, K::Assign, K::Arrow]);
            }
            if self.kind(end + 1) != Some(K::If) {
                return self.end(end + 1).is_some();
            }
            i = end + 1;
        }
    }

    /// Whether the `(` at `i` is that of a call, a header or a list of parameters.
    fn called(&self, i: usize) -> bool {
        let before = self.before(i);
        let method = i > 1 && self.kind(i - 2) == Some(K::Dot);
        method || matches!(before, Some(K::Name | K::Text | K::Quoted | K::Tail | K::ParenEnd | K::BracketEnd | K::BraceEnd | K::Dot | K::If | K::For | K::While | K::With | K::Switch | K::Catch | K::Function | K::Async | K::Star)) || self.kind(self.pair(i) + 1) == Some(K::Arrow)
    }

    /// Whether what stands from `from` to `to` is a value that needs no parentheses anywhere: a name, its members, calls of it.
    fn tight(&self, mut from: usize, to: usize) -> bool {
        let first = self.kind(from);
        if from >= to || !matches!(first, Some(K::Name | K::Number)) || (first == Some(K::Number) && to != from + 1) {
            return false;
        }
        while from < to {
            if !matches!(self.notes[from].kind, K::Name | K::Dot | K::Paren | K::Bracket | K::Number) {
                return false;
            }
            from = self.past(from);
        }
        true
    }

    /// Whether the `?` at `i` is that of `a==null?void 0:a.b`, `a!=null?a:b` or `a==null?b:a`.
    fn null_check(&self, i: usize) -> bool {
        if i < 3 || self.text(i - 1) != "null" || self.kind(i - 3) != Some(K::Name) || !matches!(self.text(i - 2), "==" | "!=") || self.before(i - 3) == Some(K::Dot) {
            return false;
        }
        let name = self.text(i - 3);
        let mut colon = i + 1;
        while !matches!(self.kind(colon), None | Some(K::Colon)) {
            // What does not stand beside `??`, or is another conditional.
            if matches!(self.notes[colon].kind, K::Or | K::And | K::Nullish | K::Question | K::Assign | K::Arrow | K::Semi | K::Comma) {
                return false;
            }
            colon = self.past(colon);
        }
        if colon + 1 >= self.notes.len() {
            return false;
        }
        let (null, value) = if self.text(i - 2) == "==" { (i + 1, colon + 1) } else { (colon + 1, i + 1) };
        if self.text(value) != name {
            return false;
        }
        match self.kind(value + 1) {
            Some(K::Dot | K::Paren | K::Bracket) => self.text(null) == "void" && !self.has(value, if value > i + 1 { value + 2 } else { colon }, &[K::Operator]),
            Some(K::Operator | K::WordOperator | K::Star | K::Question) => false,
            Some(K::Or | K::And | K::Nullish) if value > i + 1 => false,
            _ if value > i + 1 => true,
            // `a!=null?a:b||c`
            _ => {
                let mut j = null;
                loop {
                    match self.kind(j) {
                        Some(K::Or | K::And | K::Nullish | K::Question | K::Assign | K::Arrow) => return false,
                        None | Some(K::ParenEnd | K::BracketEnd | K::BraceEnd | K::Comma | K::Semi | K::Colon) => return true,
                        _ => j = self.past(j),
                    }
                }
            }
        }
    }

    /// Whether a second pass would likely find something shorter for what starts at `i`.
    fn shorter(&self, i: usize) -> bool {
        let Note { kind, .. } = self.notes[i];
        let next = self.kind(i + 1);
        match kind {
            // Not the text after a tag, nor a key: `a['b c']`.
            K::Quoted => !matches!(self.before(i), Some(K::Name | K::ParenEnd | K::BracketEnd)) && !(self.before(i) == Some(K::Bracket) && next == Some(K::BracketEnd)),
            K::If if next == Some(K::Paren) => {
                let close = self.pair(i + 1);
                if self.before(i) != Some(K::Else) && self.if_expression(i) {
                    return true;
                }
                // `if(a)return b;if(c)return b`, `if(a)continue;if(b)continue`
                if self.same_guards(close + 1) {
                    return true;
                }
                // `if(a)return b;return c`, where neither is the end of something else.
                if self.kind(close + 1) != Some(K::Return) || !matches!(self.before(i), None | Some(K::Semi | K::Brace | K::BraceEnd)) {
                    return false;
                }
                let mut j = close + 1;
                while !matches!(self.kind(j), None | Some(K::Semi | K::BraceEnd)) {
                    j = self.past(j);
                }
                let nothing = j == close + 2;
                self.kind(j) == Some(K::Semi) && match self.kind(j + 1) {
                    Some(K::Return) => !nothing && !matches!(self.kind(j + 2), Some(K::Semi | K::BraceEnd)),
                    // `if(a)return;if(b)return`
                    Some(K::If) if nothing && self.kind(j + 2) == Some(K::Paren) => self.kind(self.pair(j + 2) + 1) == Some(K::Return) && matches!(self.kind(self.pair(j + 2) + 2), Some(K::Semi | K::BraceEnd)),
                    _ => false,
                }
            }
            // `return a}else return b`
            K::Else => self.before(i) == Some(K::Semi) && matches!(self.kind(self.statement_before(i - 1)), Some(K::Return | K::Statement)),
            // `3*6`
            K::Operator | K::Star if next == Some(K::Number) && self.before(i) == Some(K::Number) && self.text(i) == "*" => true,
            // `+1`
            K::Operator => next == Some(K::Number) && self.value_starts(i) && self.text(i) == "+",
            K::New => next == Some(K::Name) && self.kind(i + 2) == Some(K::Paren) && matches!(self.text(i + 1), "Function" | "Error" | "Array" | "Object" | "TypeError" | "RangeError" | "SyntaxError"),
            K::Assign => self.hardly_read(i),
            K::Question => !self.old_null && self.null_check(i),
            // `${"a"}`
            K::Head | K::Middle => matches!(next, Some(K::Text | K::Quoted | K::Number)) && matches!(self.kind(i + 2), Some(K::Middle | K::Tail)),
            K::Bracket => self.pair(i) == i + 2 && matches!(self.before(i), Some(K::Name | K::ParenEnd | K::BracketEnd)) && next == Some(K::Text) && {
                let text = self.text(i + 1);
                let name = text.get(1..text.len().saturating_sub(1)).unwrap_or_default().as_bytes();
                name.first().is_some_and(|b| !b.is_ascii_digit()) && name.iter().all(|&b| super::is_word_byte(b) && b < 128)
            },
            // `!0?a:b`
            K::Bang if next == Some(K::Number) => (self.value_starts(i) || matches!(self.before(i), Some(K::Semi | K::Brace | K::BraceEnd | K::And | K::Or))) && matches!(self.kind(i + 2), Some(K::Question | K::And | K::Or)),
            // `!a?b:c`
            K::Bang => {
                if !matches!(self.before(i), None | Some(K::Paren | K::Comma | K::Assign | K::Return | K::Semi | K::Brace | K::BraceEnd | K::Colon | K::Question | K::Arrow | K::Bracket)) {
                    return false;
                }
                let mut j = i + 1;
                if self.kind(j) == Some(K::Paren) {
                    j = self.pair(j) + 1;
                } else {
                    while matches!(self.kind(j), Some(K::Name | K::Dot | K::Paren | K::Bracket)) {
                        j = self.past(j);
                    }
                }
                if j == i + 1 || self.kind(j) != Some(K::Question) || self.kind(j + 1) == Some(K::Paren) {
                    return false;
                }
                // Both sides stand without parentheses.
                let mut open = 1;
                while open > 0 {
                    j = self.past(j);
                    match self.kind(j) {
                        Some(K::Question) => open += 1,
                        Some(K::Colon) => open -= 1,
                        None | Some(K::Semi | K::BraceEnd | K::ParenEnd | K::BracketEnd) => return false,
                        _ => {}
                    }
                }
                self.kind(j + 1) != Some(K::Paren)
            }
            // `return}`
            K::Return => {
                let end = if next == Some(K::Semi) { i + 2 } else { i + 1 };
                self.kind(end) == Some(K::BraceEnd) && matches!(self.before(i), Some(K::Semi | K::BraceEnd)) && self.function(self.pair(end)).is_some()
            }
            K::Paren => {
                let close = self.pair(i);
                // `catch(e){}`
                if self.before(i) == Some(K::Catch) {
                    let first = self.again.get(i + 1).copied().unwrap_or(LONG_NAME);
                    return close == i + 2 && self.kind(close + 1) == Some(K::Brace) && first != LONG_NAME && (first == NONE || first > self.pair[close + 1]);
                }
                let double = next == Some(K::Paren) && self.pair(i + 1) == close - 1 && self.before(i) != Some(K::Name) && !self.has(i + 2, close - 1, &[K::Comma]);
                if double && (!self.called(i) || matches!(self.before(i), Some(K::If | K::While))) {
                    return true;
                }
                // `(()=>a)()`
                if next == Some(K::Paren) && self.pair(i + 1) == i + 2 && self.kind(i + 3) == Some(K::Arrow) && self.kind(i + 4) != Some(K::Brace) && self.kind(close + 1) == Some(K::Paren) && self.pair(close + 1) == close + 2 {
                    return true;
                }
                // `(()=>{return a})()`, and `(e=>a)()`.
                if self.kind(close + 1) == Some(K::Paren) {
                    let arrow = if next == Some(K::Paren) { self.pair(i + 1) + 1 } else { i + 2 };
                    let none = arrow == i + 3;
                    if self.kind(arrow) == Some(K::Arrow) && if self.kind(arrow + 1) == Some(K::Brace) { none && self.kind(arrow + 2) == Some(K::Return) && self.pair(arrow + 1) + 1 == close } else { self.pair(close + 1) == close + 2 } {
                        return true;
                    }
                }
                // `a&&(()=>{b})()`, where nothing reads what the call gives.
                if next == Some(K::Paren) && self.pair(i + 1) == i + 2 && self.kind(i + 3) == Some(K::Arrow) && self.kind(i + 4) == Some(K::Brace) && self.kind(close + 1) == Some(K::Paren) && self.pair(close + 1) == close + 2 && self.pair(i + 4) == close - 1 {
                    let alone = matches!(self.before(i), None | Some(K::And | K::Or | K::Nullish | K::Question | K::Colon | K::Semi | K::Comma | K::Brace | K::BraceEnd | K::ParenEnd | K::Else));
                    let part = self.before(i) == Some(K::Return) && self.kind(close + 3) == Some(K::Comma);
                    if (alone || part) && matches!(self.kind(close + 3), None | Some(K::Semi | K::Comma | K::Colon | K::BraceEnd)) && self.end(i + 5) == Some(close - 1) {
                        return true;
                    }
                }
                // `e=>(()=>{a})()`: whether the body can stand there is known when the names are.
                if self.before(i) == Some(K::Arrow) && next == Some(K::Paren) && self.pair(i + 1) == i + 2 && self.kind(i + 3) == Some(K::Arrow) && self.kind(i + 4) == Some(K::Brace) && self.kind(close + 1) == Some(K::Paren) && self.pair(close + 1) == close + 2 {
                    return matches!(self.kind(close + 3), None | Some(K::Semi | K::BraceEnd | K::Comma | K::ParenEnd | K::BracketEnd)) && !self.has(i + 5, close - 1, &[K::Var]);
                }
                if !self.called(i) && self.loose(i, close) {
                    return true;
                }
                !self.called(i) && self.before(i) != Some(K::New) && self.tight(i + 1, close) && !(self.kind(close - 1) == Some(K::Number) && self.kind(close + 1) == Some(K::Dot))
            }
            K::Brace => self.braces(i),
            K::Semi => {
                // `var a=1;while(b)c` is `for(var a=1;b;)c`.
                if next == Some(K::While) && self.kind(self.statement_before(i)) == Some(K::Var) {
                    return true;
                }
                // `let a=b;let c=d`
                if matches!(next, Some(K::Let | K::Var)) && self.kind(self.statement_before(i)) == next {
                    return true;
                }
                // `let a=b;return{a}` is `return{a:b}`, and `{a;return b}` can be `return a,b`.
                // `return a;b`
                let leaves = self.statement_before(i);
                if matches!(self.kind(leaves), Some(K::Return)) && matches!(self.before(leaves), Some(K::Semi | K::Brace | K::BraceEnd)) && !matches!(next, None | Some(K::BraceEnd | K::Function | K::Var | K::Else | K::Statement)) {
                    return true;
                }
                if next == Some(K::Statement) && self.text(i + 1) == "throw" && self.returned_next(i) {
                    return true;
                }
                if next == Some(K::Return) {
                    return self.returned_next(i) || self.sequence_before(i);
                }
                // `a;b` in a block.
                if !self.expression(i + 1) || self.inside[i] == NONE {
                    return false;
                }
                let block = self.inside[i] as usize;
                !self.small && self.notes[block].kind == K::Brace && self.block(block) && self.follows_expression(i, block)
            }
            _ => false,
        }
    }

    /// Whether the `{` at `i` is that of a block of statements and not of a `switch`, a class or an object.
    fn block(&self, i: usize) -> bool {
        match self.before(i) {
            Some(K::ParenEnd) => !matches!(self.pair(i - 1).checked_sub(1).and_then(|k| self.kind(k)), Some(K::Switch)),
            Some(K::Arrow | K::Else | K::Do) => true,
            _ => false,
        }
    }

    /// Where the statement starts that the `;` at `i` ends, as far as brackets and other `;` tell.
    fn statement_before(&self, i: usize) -> usize {
        let mut j = i;
        while j > 0 {
            match self.notes[j - 1].kind {
                K::Semi | K::Paren | K::Bracket | K::Brace | K::Head | K::Else => break,
                K::BraceEnd if j != i && !self.goes_on(j) => break,
                // The body of `if(a)`.
                K::ParenEnd if matches!(self.pair(j - 1).checked_sub(1).and_then(|k| self.kind(k)), Some(K::If | K::For | K::While | K::With)) => break,
                K::ParenEnd | K::BracketEnd | K::BraceEnd | K::Tail => j = self.pair(j - 1),
                _ => j -= 1,
            }
        }
        j
    }

    /// Whether the jump that starts at `i` is followed by an `if` with the same jump: the two conditions are one.
    fn same_guards(&self, i: usize) -> bool {
        if !(self.kind(i) == Some(K::Return) || self.kind(i) == Some(K::Statement) && matches!(self.text(i), "continue" | "break")) {
            return false;
        }
        let mut end = i;
        while !matches!(self.kind(end), None | Some(K::Semi | K::BraceEnd)) {
            end = self.past(end);
        }
        if self.kind(end) != Some(K::Semi) || self.kind(end + 1) != Some(K::If) || self.kind(end + 2) != Some(K::Paren) {
            return false;
        }
        let other = self.pair(end + 2) + 1;
        let long = end - i;
        (0..long).all(|k| self.kind(other + k) == self.kind(i + k) && self.text(other + k) == self.text(i + k)) && matches!(self.kind(other + long), Some(K::Semi | K::BraceEnd))
    }

    /// For the `;` at `i`: where the `if(a)return b` starts that it ends.
    fn guard_before(&self, i: usize) -> Option<usize> {
        let mut j = i;
        while j > 0 && !matches!(self.notes[j - 1].kind, K::Semi | K::Paren | K::Bracket | K::Brace | K::Head | K::Else) {
            if self.notes[j - 1].kind == K::Return {
                let test = (self.before(j - 1) == Some(K::ParenEnd)).then(|| self.pair(j - 2))?;
                return (self.before(test) == Some(K::If) && matches!(self.before(test - 1), None | Some(K::Semi | K::Brace | K::BraceEnd))).then(|| test - 1);
            }
            j = if matches!(self.notes[j - 1].kind, K::ParenEnd | K::BracketEnd | K::BraceEnd | K::Tail) { self.pair(j - 1) } else { j - 1 };
        }
        None
    }

    /// Whether the statement that the `;` at `i` ends is an expression, and one of the block that starts at `block`.
    fn follows_expression(&self, i: usize, block: usize) -> bool {
        let j = self.statement_before(i);
        j > block && j < i && self.expression(j) && (j == block + 1 || matches!(self.before(j), Some(K::Semi | K::BraceEnd)))
    }

    /// Whether the `=` at `i` gives a declared name its value and nothing reads the name, or it is a number or a string and read once.
    fn hardly_read(&self, i: usize) -> bool {
        let block = self.inside[i];
        if i < 2 || (block == NONE && !self.alone) || self.kind(i - 1) != Some(K::Name) || !matches!(self.kind(i - 2), Some(K::Let | K::Var | K::Comma)) {
            return false;
        }
        if block != NONE && self.notes[block as usize].kind != K::Brace {
            return false;
        }
        let end = if block == NONE { self.notes.len() } else { self.pair(block as usize) } as u32;
        // The next places the name stands. One that is longer than local names are is not followed.
        let first = self.again[i - 1];
        let read = |k: u32| k != NONE && k < end;
        let once = || {
            // `1`, `"a"`, `!0`
            let value = if self.kind(i + 1) == Some(K::Bang) { i + 2 } else { i + 1 };
            let literal = matches!(self.kind(value), Some(K::Text | K::Quoted | K::Number)) && matches!(self.kind(value + 1), Some(K::Comma | K::Semi)) && !self.text(value).starts_with('/');
            let at = first as usize;
            let counted = |k: usize| self.kind(k) == Some(K::Operator) && matches!(self.text(k), "++" | "--");
            // A number of one or two digits is no longer than the names that stand for it.
            let short = self.kind(value) == Some(K::Number) && self.text(value).len() < 3;
            let mut reads = std::iter::successors(Some(at), |&k| Some(self.again[k] as usize).filter(|&k| read(k as u32)));
            // `!0` and `!1` decide a condition they are read in. Only the first place counts: further on the name may be another one's.
            let flag = value == i + 2 && (self.before(at) == Some(K::Bang) || matches!(self.kind(at + 1), Some(K::Question | K::And | K::Or)));
            literal && (flag || short || !read(self.again[at])) && (flag || reads.all(|k| !counted(k + 1) && !counted(k - 1) && !matches!(self.kind(k + 1), Some(K::Assign))))
        };
        // What a call gives is not left out, read or not.
        let idle = || {
            let mut j = i + 1;
            // `Object.freeze([1])`
            if self.kind(j + 2) == Some(K::Name) && self.text(j) == "Object" && self.text(j + 2) == "freeze" {
                j += 3;
                j = self.past(j);
            }
            while !matches!(self.kind(j), None | Some(K::Comma | K::Semi | K::BraceEnd | K::Paren)) {
                j = self.past(j);
            }
            self.kind(j) != Some(K::Paren)
        };
        if first == LONG_NAME || !(if read(first) { once() } else { idle() }) {
            return false;
        }
        match self.kind(self.statement_before(i)) {
            Some(K::Let) => true,
            // A `var` in a block is one of the function around it.
            Some(K::Var) => block == NONE || self.function(block as usize).is_some(),
            _ => false,
        }
    }

    /// Whether the `;` at `i` ends a declaration whose last name is only read in the `return` after it, before anything else there is run.
    fn returned_next(&self, i: usize) -> bool {
        let start = self.statement_before(i);
        if !matches!(self.kind(start), Some(K::Let | K::Var)) || start > i {
            return false;
        }
        // The last name that is declared.
        let (mut j, mut name) = (start + 1, start + 1);
        while j < i {
            if self.notes[j].kind == K::Comma {
                name = j + 1;
            }
            j = self.past(j);
        }
        if self.kind(name) != Some(K::Name) || self.kind(name + 1) != Some(K::Assign) {
            return false;
        }
        let end = self.statement_end(i + 1);
        if self.kind(end).is_some_and(|k| k != K::BraceEnd) {
            return false;
        }
        let key = |k: usize| self.kind(k + 1) == Some(K::Colon) && matches!(self.before(k), Some(K::Brace | K::Comma));
        let named = |k: &usize| self.notes[*k].kind == K::Name && self.text(*k) == self.text(name) && self.before(*k) != Some(K::Dot) && !key(*k);
        let mut uses = (i + 2..end).filter(named);
        let (Some(first), None) = (uses.next(), uses.next()) else { return false };
        (i + 2..first).all(|k| matches!(self.notes[k].kind, K::Name | K::Dot | K::Paren) || matches!(self.notes[k].kind, K::Brace | K::Bracket | K::Paren | K::Comma | K::Colon | K::Text | K::Quoted | K::Number | K::Bang | K::New) || key(k) || (self.before(k) == Some(K::New)))
    }

    /// Whether the `;` at `i` ends the last of the expressions that are, with the `return` after it, all of a body: what could be one statement.
    fn sequence_before(&self, i: usize) -> bool {
        let (open, end) = (self.inside[i], self.statement_end(i + 1));
        if open == NONE || self.kind(end) != Some(K::BraceEnd) || matches!(self.kind(i + 2), Some(K::Semi | K::BraceEnd)) {
            return false;
        }
        let open = open as usize;
        let header = match self.before(open) {
            Some(K::Arrow | K::Else) => true,
            Some(K::ParenEnd) => matches!(self.pair(open - 1).checked_sub(1).and_then(|k| self.kind(k)), Some(K::If | K::For | K::While | K::With)),
            _ => false,
        };
        let mut at = open + 1;
        while header && at <= i {
            let Some(next) = self.end(at) else { return false };
            if next <= at {
                return false;
            }
            at = next;
        }
        header
    }

    /// Whether a value starts at `i` that nothing before it takes a part of.
    fn value_starts(&self, i: usize) -> bool {
        matches!(self.before(i), Some(K::Paren | K::Bracket | K::Comma | K::Assign | K::Return | K::Colon | K::Question | K::Arrow))
    }

    /// Whether the parentheses from `i` to `close` hold a value that reads the same without them, for what stands around them.
    fn loose(&self, i: usize, close: usize) -> bool {
        if self.kind(i + 1) == Some(K::Brace) || self.has(i + 1, close, &[K::Comma]) {
            return false;
        }
        // What an operator after it would take a part of, and one before it.
        let conditional = [K::Question, K::Assign, K::Arrow];
        let after = match self.kind(close + 1) {
            None | Some(K::Semi | K::Comma | K::ParenEnd | K::BracketEnd | K::BraceEnd | K::Colon) => true,
            Some(K::Question) => !self.has(i + 1, close, &conditional),
            Some(K::Or) => !self.has(i + 1, close, &conditional) && !self.has(i + 1, close, &[K::Nullish]),
            Some(K::And) => !self.has(i + 1, close, &conditional) && !self.has(i + 1, close, &[K::Nullish, K::Or]),
            _ => false,
        };
        let starts = matches!(self.before(i), Some(K::Semi | K::Brace | K::BraceEnd | K::Else)) && !matches!(self.kind(i + 1), Some(K::Function | K::Class | K::Async | K::Let | K::Paren));
        after
            && match self.before(i) {
                _ if starts || self.value_starts(i) => true,
                // `a??(void 0)`
                Some(K::Nullish) => self.kind(i + 1) == Some(K::WordOperator) && close == i + 3,
                Some(K::Or) => !self.has(i + 1, close, &conditional) && !self.has(i + 1, close, &[K::Nullish, K::Or]),
                Some(K::And) => !self.has(i + 1, close, &conditional) && !self.has(i + 1, close, &[K::Nullish, K::Or, K::And]),
                _ => false,
            }
    }

    /// Whether the statement at `i` ends in an `if` without an `else`.
    fn ends_open(&self, i: usize) -> bool {
        if !matches!(self.kind(i), Some(K::If | K::For | K::While | K::With)) {
            return false;
        }
        let header = if self.kind(i + 1) == Some(K::WordOperator) { i + 2 } else { i + 1 };
        if self.kind(header) != Some(K::Paren) {
            return true;
        }
        let body = self.pair(header) + 1;
        if self.kind(i) != Some(K::If) {
            return self.ends_open(body);
        }
        let end = self.statement_end(body);
        self.kind(end) != Some(K::Else) || self.ends_open(end + 1)
    }

    /// Where the statement at `i` ends.
    fn statement_end(&self, i: usize) -> usize {
        match self.kind(i) {
            None | Some(K::BraceEnd) => i,
            Some(K::Brace) => self.pair(i) + 1,
            Some(K::If | K::For | K::While | K::With | K::Switch) => {
                let header = if self.kind(i + 1) == Some(K::WordOperator) { i + 2 } else { i + 1 };
                if self.kind(header) != Some(K::Paren) {
                    return i + 1;
                }
                let end = self.statement_end(self.pair(header) + 1);
                if self.kind(i) == Some(K::If) && self.kind(end) == Some(K::Else) { self.statement_end(end + 1) } else { end }
            }
            Some(K::Statement) if self.kind(i + 1) == Some(K::Brace) => {
                // `try{}catch(e){}finally{}`
                let mut end = self.pair(i + 1) + 1;
                loop {
                    let open = match (self.kind(end), self.kind(end + 1)) {
                        (Some(K::Catch), Some(K::Paren)) => self.pair(end + 1) + 1,
                        (Some(K::Catch | K::Statement), Some(K::Brace)) if self.kind(end) == Some(K::Catch) || self.text(end) == "finally" => end + 1,
                        _ => return end,
                    };
                    end = self.pair(open) + 1;
                }
            }
            _ => {
                let mut j = i;
                while !matches!(self.kind(j), None | Some(K::Semi | K::BraceEnd)) {
                    j = self.past(j);
                }
                if self.kind(j) == Some(K::Semi) { j + 1 } else { j }
            }
        }
    }

    fn braces(&self, i: usize) -> bool {
        let close = self.pair(i);
        let next = self.kind(i + 1);
        let scoped = |me: &Self| me.has(i + 1, close, &[K::Let, K::Class, K::Function]);
        match self.before(i) {
            Some(K::Arrow) => next == Some(K::Return),
            // A block among statements.
            Some(K::Semi | K::Brace | K::BraceEnd) => self.inside[i] != NONE && self.block(self.inside[i] as usize) && !scoped(self),
            before @ Some(K::ParenEnd | K::Else | K::Do) => {
                let header = before != Some(K::ParenEnd) || matches!(self.pair(i - 1).checked_sub(1).and_then(|k| self.kind(k)), Some(K::If | K::For | K::While | K::With));
                if !header || close == i + 1 || matches!(next, Some(K::Let | K::Class | K::Function | K::Do)) || (next == Some(K::Statement) && self.text(i + 1) != "throw") || self.statement_end(i + 1) != close {
                    return false;
                }
                // The `else` after it would go to an `if` in it.
                self.kind(close + 1) != Some(K::Else) || !self.ends_open(i + 1)
            }
            _ => false,
        }
    }

    /// Whether a statement cannot end at the `}` before `i`.
    fn goes_on(&self, i: usize) -> bool {
        matches!(
            self.kind(i),
            Some(K::Paren | K::Bracket | K::Brace | K::ParenEnd | K::BracketEnd | K::Tail | K::Middle | K::Semi | K::Comma | K::Dot | K::Question | K::Colon | K::Arrow | K::Star | K::Or | K::And | K::Nullish | K::Assign | K::Operator | K::WordOperator | K::Else | K::While | K::Catch | K::Quoted | K::Text)
        ) || (self.kind(i) == Some(K::Statement) && self.text(i) == "finally")
    }

    /// Whether something was found in `from..to`.
    fn found_in(&self, from: usize, to: usize) -> bool {
        self.found.get(self.found.partition_point(|&i| i < from)).is_some_and(|&i| i < to)
    }

    /// The statements in `from..to`, each a part: where it starts and what to do with it.
    fn statements(&self, from: usize, to: usize, again: Part, parts: &mut Vec<(usize, Part)>) {
        let mut start = from;
        let mut i = from;
        while i < to {
            let kind = self.notes[i].kind;
            i = self.past(i);
            // `if(a)b;else c` and `do a;while(b)` go on after the `;`.
            let ends = kind == K::Semi && !matches!(self.kind(i), Some(K::Else | K::While));
            if ends || i >= to || (kind == K::Brace && !self.goes_on(i)) {
                self.statement(start, i, again, parts);
                start = i;
            }
        }
    }

    /// One statement: a long one is taken apart where something was found in the body of a function in it.
    fn statement(&self, from: usize, to: usize, again: Part, parts: &mut Vec<(usize, Part)>) {
        if !self.found_in(from, to) {
            parts.push((from, Part::Fine));
            return;
        }
        let place = |i: usize| self.notes.get(i).map_or(self.out.len(), |n| n.at as usize);
        let size = place(to) - place(from);
        let mut bodies = Vec::new();
        if size >= LONG && !self.whole {
            let mut i = from;
            // Up to here everything that was found is in one of the bodies.
            let mut covered = from;
            while i < to {
                if self.notes[i].kind == K::Brace {
                    let end = self.pair(i);
                    if !self.found_in(i, end) {
                        i = end + 1;
                        continue;
                    }
                    if let Some(function) = self.function(i) {
                        // A name whose value can stand where it is read: that is only seen in all of the function.
                        let first = self.found.partition_point(|&k| k < i);
                        let together = place(end) - place(i) < TOGETHER && self.found[first..].iter().take_while(|&&k| k < end).any(|&k| self.notes[k].kind == K::Assign && self.inside[k] == i as u32);
                        if self.found_in(covered, function.0) && size < ONE_STATEMENT {
                            break;
                        }
                        covered = end;
                        bodies.push((i, end, function, together));
                        i = end + 1;
                        continue;
                    }
                }
                i += 1;
            }
            if self.found_in(covered, to) && size < ONE_STATEMENT {
                bodies.clear();
            }
        }
        if bodies.is_empty() {
            parts.push((from, again));
            return;
        }
        let mut edge = from;
        for (open, end, (head, before, after), together) in bodies {
            parts.push((edge, Part::Edge));
            if together || place(end) - place(head) < LONG_BODY {
                parts.push((head, Part::Function(before, after)));
                edge = end + 1;
            } else {
                self.statements(open + 1, end, Part::Inside, parts);
                edge = end;
            }
        }
        if edge < to {
            parts.push((edge, Part::Edge));
        }
    }

    /// For the `{` at `i` when it starts the body of a function: where the parameters of the function start, and what they and the body are read
    /// between to be a statement: a function without its name, or a method (which may read `super`) of an object.
    fn function(&self, i: usize) -> Option<(usize, &'static str, &'static str)> {
        let asynchronous = |head: usize| self.before(head) == Some(K::Async);
        match self.before(i)? {
            K::Arrow => {
                let list = self.kind(i - 2) == Some(K::ParenEnd);
                let head = if list { self.pair(i - 2) } else { i - 2 };
                let before = match (asynchronous(head), list) {
                    (true, true) => "x=async",
                    (true, false) => "x=async ",
                    _ => "x=",
                };
                Some((head, before, ""))
            }
            K::ParenEnd => {
                let head = self.pair(i - 1);
                let mut at = head.checked_sub(1)?;
                if self.kind(at) == Some(K::Name) && (self.before(at) == Some(K::Function) || (self.before(at) == Some(K::Star) && at > 1 && self.kind(at - 2) == Some(K::Function))) {
                    at -= 1;
                }
                let star = self.kind(at) == Some(K::Star);
                if star {
                    at = at.checked_sub(1)?;
                }
                match (self.kind(at)?, star) {
                    (K::Function, true) => Some((head, if asynchronous(at) { "x=async function*" } else { "x=function*" }, "")),
                    (K::Function, false) => Some((head, if asynchronous(at) { "x=async function" } else { "x=function" }, "")),
                    // The name of a method comes after the star.
                    (K::Name, false) if self.before(at) == Some(K::Star) => {
                        let star = at - 1;
                        matches!(self.before(star), Some(K::Brace | K::BraceEnd | K::Comma | K::Semi | K::Async)).then_some((head, if asynchronous(star) { "x={async*m" } else { "x={*m" }, "}"))
                    }
                    // `class extends a(b){}`
                    (K::Name, false) if matches!(self.before(at), Some(K::WordOperator | K::Dot)) => None,
                    // It may call `super`.
                    (K::Name, false) if self.text(at) == "constructor" => Some((head, "x=class extends x{constructor", "}")),
                    // `{"a b"(){}}`
                    (K::Text | K::Quoted | K::Number, false) if !matches!(self.before(at), Some(K::Brace | K::Comma | K::BraceEnd | K::Semi | K::Async)) => None,
                    (K::Name | K::Text | K::Quoted | K::Number, false) => Some((head, if asynchronous(at) { "x={async m" } else { "x={m" }, "}")),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// The size in bytes from which a statement is taken apart.
const LONG: usize = 256;

/// The size from which the statements in the body of a function are each looked at, instead of all of the function.
const LONG_BODY: usize = 1 << 10;

/// A statement of less than this in which something was found outside the functions in it is read again as a whole.
const ONE_STATEMENT: usize = 16 << 10;

/// A function of less than this in which a value may stand where it is read is read again as a whole.
const TOGETHER: usize = 24 << 10;

/// What to do with a part of a text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Part {
    /// Read it again: statements.
    Again,
    /// The same, for some of the statements of a function.
    Inside,
    /// Read it again: the parameters and the body of a function, after the text (and before the other) that makes them a statement.
    Function(&'static str, &'static str),
    /// There is nothing to find in it.
    Fine,
    /// The head or the end of a function: it cannot be read alone, nor with what stands next to it.
    Edge,
}

/// Where to cut `out` in parts that can be read on their own, from its start to its end, and which of them are worth it. `None`: none is.
/// `alone`: `out` is all of a bundle, so what it declares at its top is read by nothing else.
/// `small`: its statements are not joined (see `crate::compress::Outside`).
pub(super) fn parts(out: &str, notes: &Notes, alone: bool, small: bool) -> Option<Vec<(usize, Part)>> {
    let (notes, whole, old_null) = (&notes.list[..], notes.whole, notes.old_null);
    let mut pair = vec![NONE; notes.len()];
    let mut inside = vec![NONE; notes.len()];
    let mut open: Vec<u32> = Vec::new();
    for (i, note) in notes.iter().enumerate() {
        match note.kind {
            K::ParenEnd | K::BracketEnd | K::BraceEnd | K::Tail => {
                let Some(from) = open.pop() else { return Some(vec![(0, Part::Again)]) };
                pair[from as usize] = i as u32;
                pair[i] = from;
                inside[i] = open.last().copied().unwrap_or(NONE);
            }
            kind => {
                inside[i] = open.last().copied().unwrap_or(NONE);
                if matches!(kind, K::Paren | K::Bracket | K::Brace | K::Head) {
                    open.push(i as u32);
                }
            }
        }
    }
    if !open.is_empty() {
        return Some(vec![(0, Part::Again)]);
    }
    let mut shapes = Shapes { notes, out, pair, inside, whole, old_null, alone, small, again: next_places(notes, out), found: Vec::new() };
    let mut found: Vec<usize> = (0..notes.len()).filter(|&i| shapes.shorter(i)).collect();
    if found.is_empty() {
        return None;
    }
    // A name of the top level is only seen to have one read, or none, in all of the text.
    if out.len() < super::fragments::STRETCH && found.iter().any(|&i| notes[i].kind == K::Assign && shapes.inside[i] == NONE) {
        return Some(vec![(0, Part::Again)]);
    }
    // What two statements next to each other could be joined to.
    for k in 0..found.len() {
        match notes[found[k]].kind {
            K::Semi => found.push(found[k] + 1),
            // `if((a))return b` too: what is left of the condition may be joined to the guards around it.
            K::If | K::Paren if notes[found[k]].kind == K::If || shapes.before(found[k]) == Some(K::If) => {
                let guard = if notes[found[k]].kind == K::If { found[k] } else { found[k] - 1 };
                found.push(guard);
                found.push(shapes.statement_end(guard));
                // `if(a)return b;if(c)return d;return e` is one conditional: all of the guards before it.
                let mut at = guard;
                while let Some(start) = at.checked_sub(1).filter(|&end| notes[end].kind == K::Semi).and_then(|end| shapes.guard_before(end)) {
                    found.push(start);
                    at = start;
                }
            }
            _ => {}
        }
    }
    found.sort_unstable();
    shapes.found = found;
    let mut parts = Vec::new();
    shapes.statements(0, notes.len(), Part::Again, &mut parts);
    Some(parts.iter().enumerate().map(|(k, &(at, part))| (if k == 0 { 0 } else { notes[at].at as usize }, part)).collect())
}

