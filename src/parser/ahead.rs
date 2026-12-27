//! Parsing one big file on several threads.
//!
//! Lines that look like the start of a statement (`function`, `var` and so on) are picked as places to start at before anything is known of the
//! text around them. A helper parses the statements from each, up to the next. The parser that reads the file from its start takes what a helper
//! made only when it comes to that very place, in a list of statements and in the state the helper started in; what follows then depends on
//! nothing else, so the result is the one a single thread gives, down to the number of every node, name, symbol and scope. A place that was no
//! start of a statement (a line in a comment or a template) is never come to, and what was made there is dropped.

use super::*;
use crate::semantic::ScopeKind;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};

/// The least size in bytes of a file that is parsed this way.
pub const BIG: usize = 64 << 10;

/// The statements from one place, as made by a helper that knew nothing of what stands before.
struct Segment {
    ast: Ast,
    sb: ScopeBuilder,
    statements: Vec<NodeId>,
    tokens: Vec<Token>,
    asi: Vec<usize>,
    legal: Vec<(u32, u32)>,
    droppable: Vec<(u32, u32)>,
    /// Where the parser stood after them.
    tok: Token,
    prev_end: u32,
    pos: u32,
    eof_asi: bool,
    waits: bool,
}

enum Slot {
    /// No one has started on it.
    Free,
    Started,
    Made(Box<Segment>),
    /// Of no use, or used.
    Gone,
}

pub(super) struct Ahead {
    /// Where the segments start, in order.
    starts: Vec<u32>,
    slots: Vec<(Mutex<Slot>, Condvar)>,
    next: AtomicUsize,
    /// How far the first parser is, and whether it is done.
    reached: AtomicU32,
    over: AtomicBool,
    /// Whether the text is taken to be strict where the segments start.
    strict: bool,
    /// The rooms in the first parser's tree for the nodes of the segments it has taken (`Ast::splice_later`).
    rooms: std::sync::OnceLock<std::sync::Arc<crate::ast::Rooms>>,
}

/// The size in bytes of a file whose segments are looked for on several threads.
const MANY_PLACES: usize = 2 << 20;

/// `RATHKIT_AHEAD_BYTES`: the size of the segments, and of the smallest file that is cut into them (for checking small programs); 0 for none.
fn segment_bytes() -> Option<usize> {
    static BYTES: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *BYTES.get_or_init(|| std::env::var("RATHKIT_AHEAD_BYTES").ok().and_then(|v| v.parse().ok()))
}

/// Lines from `from` on that seem to start a statement: the least indented in the next `window` bytes.
fn place(bytes: &[u8], from: usize, window: usize) -> Option<usize> {
    const WORDS: [&[u8]; 6] = [b"function ", b"var ", b"const ", b"let ", b"class ", b"async function "];
    let end = (from + window).min(bytes.len());
    let mut best: Option<(usize, usize)> = None;
    let mut at = from;
    while let Some(line) = bytes[at..end].iter().position(|&b| b == b'\n').map(|i| at + i + 1) {
        let indent = bytes[line..].iter().take_while(|&&b| b == b' ' || b == b'\t').count();
        if best.is_none_or(|(least, _)| indent < least) && WORDS.iter().any(|w| bytes[line + indent..].starts_with(w)) {
            best = Some((indent, line + indent));
            if indent == 0 {
                break;
            }
        }
        at = line;
    }
    best.map(|(_, at)| at)
}

impl Ahead {
    fn new(src: &str, options: &ParseOptions, size: usize) -> Option<Ahead> {
        let bytes = src.as_bytes();
        // One in the first half of each stretch of `size` bytes, so that each can be looked for by itself.
        let look = |i: usize| place(bytes, (i + 1) * size, size / 2).map(|start| start as u32);
        let count = bytes.len().div_ceil(size) - 1;
        let starts: Vec<u32> = if bytes.len() >= MANY_PLACES { crate::par::map(count, look) } else { (0..count).map(look).collect() }.into_iter().flatten().collect();
        if starts.is_empty() {
            return None;
        }
        let head = &bytes[..bytes.len().min(16 << 10)];
        let directive = |quote: u8| head.windows(12).any(|w| w[0] == quote && w[11] == quote && &w[1..11] == b"use strict");
        Some(Ahead {
            slots: starts.iter().map(|_| (Mutex::new(Slot::Free), Condvar::new())).collect(),
            starts,
            next: AtomicUsize::new(0),
            reached: AtomicU32::new(0),
            over: AtomicBool::new(false),
            strict: options.module && !options.sloppy || directive(b'"') || directive(b'\''),
            rooms: std::sync::OnceLock::new(),
        })
    }

    /// What a helper does: one segment after the other, those the first parser has not come to yet.
    fn work(&self, src: &str, options: ParseOptions) {
        /// Lets go of a segment whatever happens: someone may wait for it.
        struct Settle<'s>(&'s (Mutex<Slot>, Condvar), Option<Slot>);
        impl Drop for Settle<'_> {
            fn drop(&mut self) {
                if let Ok(mut slot) = self.0.0.lock() {
                    *slot = self.1.take().unwrap_or(Slot::Gone);
                }
                self.0.1.notify_all();
            }
        }
        loop {
            let i = self.next.fetch_add(1, Ordering::Relaxed);
            if i >= self.starts.len() || self.over.load(Ordering::Relaxed) {
                // The first parser waits for segments, so they come before what it left to do.
                while self.rooms.get().is_some_and(|rooms| rooms.fill_one()) {}
                return;
            }
            {
                let mut slot = self.slots[i].0.lock().expect("segment");
                if !matches!(*slot, Slot::Free) || self.starts[i] <= self.reached.load(Ordering::Relaxed) {
                    *slot = Slot::Gone;
                    continue;
                }
                *slot = Slot::Started;
            }
            let mut settle = Settle(&self.slots[i], None);
            settle.1 = self.segment(src, options, i).map(|s| Slot::Made(Box::new(s)));
        }
    }

    fn segment(&self, src: &str, options: ParseOptions, i: usize) -> Option<Segment> {
        let start = self.starts[i];
        let end = self.starts.get(i + 1).map_or(src.len(), |&e| e as usize);
        let mut p = Parser::sized(src, options, end - start as usize).ok()?;
        (p.lexer.legal, p.lexer.droppable) = (Vec::new(), Vec::new());
        p.lexer.reset(start);
        p.tok = p.lexer.next_token().ok()?;
        p.strict = self.strict;
        p.ahead = Some(self);
        p.ahead_at = i + 1;
        let mut statements = Vec::new();
        while !(p.tok.kind == Kind::Eof || p.at(Punct::RBrace) || p.at_kw(Kw::Import) || p.at_kw(Kw::Export)) {
            if p.tok.start > start && self.starts.binary_search(&p.tok.start).is_ok() {
                break;
            }
            if self.over.load(Ordering::Relaxed) {
                return None;
            }
            statements.push(p.parse_statement_list_item().ok()?);
        }
        if !p.private_scopes.is_empty() || !p.ast.is_plain() || !p.sb.is_plain() {
            return None;
        }
        let pos = p.lexer.pos();
        Some(Segment { ast: p.ast, sb: p.sb, statements, tokens: p.tokens, asi: p.asi, legal: p.lexer.legal, droppable: p.lexer.droppable, tok: p.tok, prev_end: p.prev_end, pos, eof_asi: p.eof_asi, waits: p.waits })
    }

    /// The segment that starts at number `i`, once it is made. One that no one has started on is left to the caller.
    fn take(&self, i: usize) -> Option<Box<Segment>> {
        let (slot, ready) = &self.slots[i];
        let mut slot = slot.lock().expect("segment");
        // Who works on it waits for none but later ones, so it does get done.
        while matches!(*slot, Slot::Started) {
            slot = ready.wait(slot).expect("segment");
        }
        match std::mem::replace(&mut *slot, Slot::Gone) {
            Slot::Made(segment) => Some(segment),
            _ => None,
        }
    }
}

/// Parses `src` with helpers when it is big enough. The parser is given back as it is after the program.
pub(super) fn parse_program(src: &str, options: ParseOptions, finish: impl FnOnce(Parser<'_>) -> PResult<Parsed> + Send) -> PResult<Parsed> {
    let size = match segment_bytes() {
        Some(bytes) => bytes,
        // Smaller ones make a big file no faster, and take more memory.
        None if src.len() >= BIG => (src.len() / 4).min(128 << 10),
        None => 0,
    };
    parse_in_segments(src, options, size, finish)
}

/// `size`: of the segments, or 0 for none.
fn parse_in_segments(src: &str, options: ParseOptions, size: usize, finish: impl FnOnce(Parser<'_>) -> PResult<Parsed> + Send) -> PResult<Parsed> {
    let alone = size == 0 || src.len() < 2 * size || options.ts || options.ambient || crate::par::workers() < 2;
    let Some(ahead) = (if alone { None } else { Ahead::new(src, &options, size) }) else {
        let mut parser = Parser::new(src, options)?;
        parser.parse_program()?;
        return finish(parser);
    };
    let first = AtomicBool::new(true);
    let result = Mutex::new(None);
    let finish = Mutex::new(Some(finish));
    crate::par::help(0, &|team| {
        if !first.swap(false, Ordering::Relaxed) {
            return ahead.work(src, options);
        }
        let parsed = (|| {
            let mut parser = Parser::new(src, options)?;
            parser.ahead = Some(&ahead);
            parser.team = Some(team);
            let done = parser.parse_program();
            ahead.over.store(true, Ordering::Relaxed);
            done?;
            (finish.lock().expect("finish").take().expect("called once"))(parser)
        })();
        ahead.over.store(true, Ordering::Relaxed);
        *result.lock().expect("result") = Some(parsed);
    });
    result.into_inner().expect("result").expect("the first parser ran")
}

impl Parser<'_> {
    /// At a statement of a list in a function or at the top: takes the statements a helper made from here, if there are any.
    pub(super) fn take_ahead(&mut self) -> bool {
        let Some(ahead) = self.ahead else { return false };
        let at = self.tok.start;
        if self.team.is_some() {
            ahead.reached.store(at, Ordering::Relaxed);
            // A file read as the wrong kind (a module as a script) fails here, and has no use for help.
            if !(self.at_kw(Kw::Import) || self.at_kw(Kw::Export)) {
                let team = self.team.take().expect("a team");
                team.ask(ahead.starts.len().min(crate::par::workers() - 1));
                let _ = ahead.rooms.set(self.ast.rooms());
                self.first = Some(team);
            }
        } else if self.first.is_some() {
            ahead.reached.store(at, Ordering::Relaxed);
        }
        while ahead.starts.get(self.ahead_at).is_some_and(|&s| s < at) {
            self.ahead_at += 1;
        }
        if ahead.starts.get(self.ahead_at) != Some(&at) {
            return false;
        }
        let i = self.ahead_at;
        self.ahead_at += 1;
        // The state every segment starts in. What only forbids something (`return`, `super`) may be stricter there: then it was not made.
        let cx = &self.cx;
        let plain = !(cx.is_async || cx.is_generator || cx.in_loop || cx.in_switch || cx.class_init || cx.static_block || cx.in_params || cx.lexical || self.no_in || self.in_type || self.in_member);
        let same = self.strict == ahead.strict && cx.new_target != self.module && !(self.module && cx.in_function) && cx.labels.is_empty() && self.private_scopes.is_empty() && self.cover_init.is_none();
        let place = match self.sb.scope_kind() {
            ScopeKind::Module => self.module,
            ScopeKind::Script | ScopeKind::Function | ScopeKind::Body => !self.module,
            _ => false,
        };
        if !(plain && same && place) {
            return false;
        }
        let Some(segment) = ahead.take(i) else { return false };
        let Segment { ast, sb, statements, mut tokens, asi, legal, droppable, tok, prev_end, pos, eof_asi, waits } = *segment;
        // A name that is declared already may not be declared again: the parser finds the error itself.
        let atoms = std::sync::Arc::new(self.ast.adopt_names(&ast));
        if !self.sb.accepts(&sb, &atoms) {
            return false;
        }
        let nodes = match self.first {
            Some(team) => {
                let nodes = self.ast.splice_later(ast, &atoms);
                // Those who parsed the segments may have gone when there were no more.
                team.ask(1);
                nodes
            }
            None => self.ast.splice(ast, &atoms),
        };
        self.sb.splice(sb, &atoms, nodes);
        self.scratch.extend(statements.into_iter().map(|n| nodes.of(n)));
        let before = self.tokens.len();
        // Only here is it known what stands before the first token: a line break or not.
        if let Some(first) = tokens.first_mut() {
            *first = self.tok;
        }
        self.tokens.extend(tokens);
        self.asi.extend(asi.into_iter().map(|t| t + before));
        self.lexer.legal.extend(legal);
        self.lexer.droppable.extend(droppable);
        self.lexer.reset(pos);
        (self.tok, self.prev_end) = (tok, prev_end);
        self.eof_asi |= eof_asi;
        self.waits |= waits;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything there is to know of a parse, as text.
    fn told(src: &str, module: bool, size: usize) -> String {
        let options = ParseOptions { comments: true, ..ParseOptions::new(module).with_recorded_tokens() };
        let parsed = match parse_in_segments(src, options, size, super::super::finish) {
            Ok(parsed) => parsed,
            Err(e) => return format!("{} at {}", e.message, e.pos),
        };
        let (ast, sem) = (&parsed.ast, &parsed.semantic);
        let mut out = String::new();
        for id in ast.ids() {
            let children = { let mut c = Vec::new(); ast.for_each_child(id, |n| c.push(n)); c };
            out += &format!("{id:?} {:?} {children:?} {:?}\n", ast[id], sem.symbol_of(id));
        }
        for (id, s) in sem.scopes() {
            let mut names: Vec<_> = s.symbols().iter().map(|&d| (sem.symbol(d).name, sem.lookup_local(id, sem.symbol(d).name))).collect();
            names.dedup();
            out += &format!("{id:?} {:?} {:?} {:?} {} {:?} {names:?}\n", s.kind, s.parent, s.node, s.flags, s.symbols());
        }
        for (id, s) in sem.symbols() {
            out += &format!("{id:?} {} {s:?}\n", ast.atom(s.name));
        }
        for t in &parsed.tokens {
            out += &format!("{t:?}\n");
        }
        out + &format!("{:?}\n{:?} {}\n{:?}\n{:?}\n{}", sem.unresolved(), parsed.asi, parsed.eof_asi, parsed.legal, parsed.droppable, ast.variable_import)
    }

    const PARTS: &str = r#"
var total = 0, shared = 1;
function first(a, { b, c: [d] } = {}, ...rest) {
  var total = a + b;
  let inner = () => { return arguments.length + total };
  function nested(x) { return x ? nested(x - 1) : inner }
  if (a) { function hoisted() { return d } var late = hoisted() }
  const text = `a ${total} b ${`c ${d}`}
function fake(q) { return ${rest} }
var alsoFake = 1;`;
  return nested(late), text
}
/*! legal */
/* plain
function commented() {
*/
const table = { one: 1, "two": 2n, [shared]: /re[/]g/u, get x() { return super.y }, async *z() { yield await 1 } };
label: for (var i = 0; i < 3; i++) { if (i) continue label; else break label }
class Shape extends (function () {}) { #p = 1; static { total++ } constructor() { super(); this.#p = new.target } m() { return #p in this } }
var total = total + shared
function second(e) { try { eval("e") } catch (e) { var e = 1 } finally { total += 1 } }
let last = import(`./x/${shared}.js`), [pea, queue = last] = table
async function third() { for await (const x of table) { await x } }
var first2 = first, total;
switch (last) { case 1: { let total = 3; break } default: total = 4 }
"#;

    /// `n` times the statements above, each time in a function of its own (indented) and with the names of the top made different.
    fn program(n: usize, strict: &str) -> String {
        let mut out = String::from("var head = 1;\n");
        for i in 0..n {
            let part = ["first2", "first", "second", "third", "table", "Shape", "last", "pea", "queue"].iter().fold(PARTS.to_string(), |t, name| t.replace(name, &format!("{name}{i}")));
            out += &part;
            out += &format!("(function wrapper{i}() {{ {strict}\nvar x = 1;\n{}\nreturn x }})();\n", PARTS.replace('\n', "\n  "));
        }
        out
    }

    #[test]
    fn a_file_parsed_in_segments_is_the_same_as_in_one() {
        for (module, strict, end) in [(false, "", ""), (true, "", ""), (false, "'use strict';", ""), (false, "", "var end = head"), (false, "", "function end() {} // no line end")] {
            let src = program(12, strict) + end;
            let src = if module { src + "export { head };\n" } else { src };
            let whole = told(&src, module, 0);
            assert!(whole.len() > 10_000, "it parses: {whole}");
            for size in [40, 90, 150, 333, 1000, 4000] {
                let parts = told(&src, module, size);
                let first = parts.lines().zip(whole.lines()).find(|(a, b)| a != b);
                assert!(parts == whole, "module {module}, {strict}, segments of {size}: {first:?}");
            }
        }
    }

    #[test]
    fn an_error_is_the_same_as_in_one() {
        let filler = "function f(a) { return a }\n".repeat(30);
        for bad in ["let twice = 1;\nfunction g() {}\nlet twice = 2;\n", "var v;\nconst w = 1;\nlet v = 1;\n", "function broken( { }\n", "var a = `open\n", "break;\n", "const c = 1;\nvar d;\nvar c;\n"] {
            let src = format!("{filler}{bad}{filler}");
            let whole = told(&src, false, 0);
            assert!(whole.len() < 200, "{bad}");
            for size in [30, 60, 200] {
                assert_eq!(told(&src, false, size), whole, "{bad} in segments of {size}");
            }
        }
    }

    #[test]
    fn segments_are_taken() {
        // The place of a segment is one the first parser comes to, so that what the tests above compare is made by helpers.
        let src = program(40, "");
        let ahead = Ahead::new(&src, &ParseOptions::new(false), 500).expect("places to start at");
        let made = (0..ahead.starts.len()).filter(|&i| ahead.segment(&src, ParseOptions::new(false), i).is_some()).count();
        assert!(made * 2 > ahead.starts.len(), "{made} of {}", ahead.starts.len());
    }
}
