//! A function declared in one piece of a bundle that is used once in the bundle, in another piece, is moved, as text, into the piece of the
//! use, in front of the top-level statement that holds it. The pass of that piece then writes it there when that is
//! safe (as for any function called once in one text: `single_use_values`, with its check of what the names mean there); when it does not, only a
//! declaration has moved. Without this the two pieces could not see each other, and a bundle cut into pieces wrote such functions apart.
//!
//! The two have to be in the same body: the bundle's own top level, or a function whose body is cut (a CommonJS module, a big function of one).
//! A function declaration hoists over all of it, so moving it there keeps what it means.
//!
//! What a piece declares and refers to (`Scan`) depends on its text alone, so it is kept between builds of a watching process: a rebuild reads the
//! scans of the pieces that did not change, joins them (cheap), and only the pieces whose text the join changed are minified again.

use super::*;
use crate::ast::{PropKind, VarKind};
use std::ops::Range;
use std::sync::{Arc, Mutex};

/// A top-level statement of a piece.
struct Statement {
    /// Its span in the piece's text.
    span: Range<usize>,
    /// The function or the plain constant it declares, when that can be moved: a place in `Scan::names`.
    declares: Option<(u32, Declares)>,
    /// What it holds runs no earlier than the statement is reached: a function declaration can be called before it.
    in_order: bool,
    /// It is a declaration of variables.
    variables: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Declares {
    Function,
    /// A `const` or `let` with a value nothing can tell where it was made (`plain`). (Not a `var`: a piece does not see that another declares it too.)
    /// The one use of a `let` may be an assignment, which the declaration still stands in front of.
    Constant,
    /// The same of a function (`const f = (a) => ...`), or a class like that (`plain_class`).
    Code,
}

/// How a statement uses a name: one that nothing in the piece declares, or one of the piece that can be moved.
struct Use {
    statement: u32,
    name: u32,
    count: u32,
}

/// What the join needs to know of one piece.
pub(super) struct Scan {
    names: Vec<String>,
    statements: Vec<Statement>,
    uses: Vec<Use>,
}

/// What is known of one piece while its text stays as it is: a round of moves asks for the scan, and the pass that writes the piece for the tree.
#[derive(Default)]
pub(super) struct Known {
    scan: Option<Arc<Scan>>,
    pub tree: Option<parser::Parsed>,
}

/// How a piece is read, here and to be written (`analyze`): the two share the tree.
pub(super) const fn piece(sloppy: bool) -> ParseOptions {
    ParseOptions::new(true).as_sloppy(sloppy).with_recorded_tokens().with_line_ends().as_fragment()
}

/// Whether an expression makes the same value wherever it stands and does nothing else: it reads no name before it is used.
pub(crate) fn plain(ast: &Ast, n: NodeId) -> bool {
    match ast[n].kind {
        NodeKind::Function { .. } | NodeKind::Regex | NodeKind::Null | NodeKind::Bool(_) | NodeKind::Num(_) | NodeKind::Str(_) | NodeKind::BigInt(_) => true,
        NodeKind::Array(items) => ast.list(items).iter().all(|&i| plain(ast, i)),
        NodeKind::Object(items) => ast.list(items).iter().all(|&i| match ast[i].kind {
            NodeKind::Property { value, kind: PropKind::Init, .. } => !ast[i].has(flags::COMPUTED) && plain(ast, value),
            _ => false,
        }),
        _ => false,
    }
}

/// Whether a class makes the same class wherever it is declared: nothing runs when it is, and it reads no name.
pub(crate) fn plain_class(ast: &Ast, class: NodeId) -> bool {
    let NodeKind::Class { superclass: None, members, .. } = ast[class].kind else { return false };
    ast.decorators_of(class).is_empty()
        && ast.list(members).iter().all(|&m| {
            matches!(ast[m].kind, NodeKind::ClassMethod { .. } | NodeKind::ClassField { .. }) && !ast[m].has(flags::COMPUTED) && !ast[m].has(flags::STATIC) && ast.decorators_of(m).is_empty()
        })
}

fn scan(text: &str, sloppy: bool) -> Option<(Scan, parser::Parsed)> {
    let parsed = parser::parse(text, piece(sloppy)).ok()?;
    let (ast, sem) = (&parsed.ast, &parsed.semantic);
    let tree = crate::compress::walk(ast);
    let NodeKind::Program(list) = ast[ast.root].kind else { return None };
    let mut names: Vec<String> = Vec::new();
    let mut statements = Vec::new();
    // The names that can be moved, with how many of their uses were met; one that has more (or is declared twice) stays.
    let mut movable: crate::fxhash::FastMap<crate::semantic::SymbolId, (u32, u32, usize)> = Default::default();
    for &s in ast.list(list) {
        let span = ast[s].span.start as usize..ast[s].span.end as usize;
        let declares = (|| {
            let (name, what) = match ast[s].kind {
                NodeKind::Function { name: Some(name), .. } => (name, Declares::Function),
                NodeKind::Class { name: Some(name), .. } if plain_class(ast, s) => (name, Declares::Code),
                NodeKind::VarDecl { kind: VarKind::Const | VarKind::Let, decls } => {
                    let &[one] = ast.list(decls) else { return None };
                    let NodeKind::VarDeclarator { target, init: Some(init) } = ast[one].kind else { return None };
                    if !plain(ast, init) {
                        return None;
                    }
                    (target, if matches!(ast[init].kind, NodeKind::Function { .. }) { Declares::Code } else { Declares::Constant })
                }
                _ => return None,
            };
            let (NodeKind::BindingIdent(atom) | NodeKind::Ident(atom)) = ast[name].kind else { return None };
            let sym = sem.symbol_of(name)?;
            if sem.symbol(sym).flags & (crate::semantic::symbol_flags::DYNAMIC | crate::semantic::symbol_flags::EXPORTED) != 0 {
                return None;
            }
            if let Some(twice) = movable.get_mut(&sym) {
                twice.1 = u32::MAX;
                return None;
            }
            names.push(ast.atom(atom).to_string());
            movable.insert(sym, (names.len() as u32 - 1, 0, statements.len()));
            Some((names.len() as u32 - 1, what))
        })();
        let variables = matches!(ast[s].kind, NodeKind::VarDecl { .. });
        let in_order = variables || matches!(ast[s].kind, NodeKind::ExprStmt(_));
        statements.push(Statement { span, declares, in_order, variables });
    }
    let mut outer: crate::fxhash::FastMap<crate::ast::Atom, u32> = Default::default();
    let mut uses: Vec<Use> = Vec::new();
    // The last use of each name: the uses in one statement come together.
    let mut last: Vec<usize> = vec![usize::MAX; names.len()];
    for &n in &tree.order {
        let NodeKind::Ident(atom) = ast[n].kind else { continue };
        let name = match sem.symbol_of(n) {
            Some(sym) => {
                let Some((name, met, _)) = movable.get_mut(&sym) else { continue };
                *met = met.saturating_add(1);
                *name
            }
            None => *outer.entry(atom).or_insert_with(|| {
                names.push(ast.atom(atom).to_string());
                last.push(usize::MAX);
                names.len() as u32 - 1
            }),
        };
        let start = ast[n].span.start as usize;
        let statement = statements.partition_point(|s| s.span.start <= start).checked_sub(1).filter(|&i| start < statements[i].span.end)? as u32;
        if let Some(known) = uses.get_mut(last[name as usize]).filter(|u| u.statement == statement) {
            known.count += 1;
            continue;
        }
        last[name as usize] = uses.len();
        uses.push(Use { statement, name, count: 1 });
    }
    for (sym, (_, met, statement)) in movable {
        let symbol = sem.symbol(sym);
        // The value of a constant is a write.
        let own = u32::from(statements[statement].variables);
        if symbol.reads.saturating_add(symbol.writes) != met.saturating_add(own) {
            statements[statement].declares = None;
        }
    }
    let found = Scan { names, statements, uses };
    Some((found, parsed))
}

/// The scans of the pieces by what the maker of the text said of it. They differ from what `scan` finds in little: text it said nothing of counts
/// every word that is such a name as two uses, which keeps the name where it is. A function may be moved whatever is counted, since its declaration
/// means the same anywhere at the top level; a constant only when all its uses are in one statement, and each of them is told or in such text.
fn scans_told(source: &str, ranges: &[Range<usize>], layout: &Layout, told: &Told) -> Option<Vec<Arc<Scan>>> {
    let numbers: crate::fxhash::FastMap<&str, u32> = told.names.iter().enumerate().map(|(i, name)| (name.as_str(), i as u32)).collect();
    let mut scans = Vec::with_capacity(ranges.len());
    let mut cuts = layout.cuts.iter().zip(&told.statements).peekable();
    for range in ranges {
        let mut scan = Scan { names: Vec::new(), statements: Vec::new(), uses: Vec::new() };
        // The places in `scan.names` of the names the piece has.
        let mut local: crate::fxhash::FastMap<u32, u32> = Default::default();
        let mut name = |scan: &mut Scan, n: u32| {
            *local.entry(n).or_insert_with(|| {
                scan.names.push(told.names[n as usize].clone());
                scan.names.len() as u32 - 1
            })
        };
        let mut evals = false;
        let mut at = range.start;
        while at < range.end {
            let (end, statement) = match cuts.peek() {
                Some(&(&cut, _)) if cut <= at => {
                    cuts.next();
                    continue;
                }
                Some(&(&cut, statement)) if cut <= range.end => (cut, statement.as_ref()),
                _ => (range.end, None),
            };
            // The white space and comments before a statement stay where they are.
            let at_text = at + super::skip_blank(&source[at..end]);
            let text = source[at_text..end].trim_end();
            let number = scan.statements.len() as u32;
            let span = at_text - range.start..at_text - range.start + text.len();
            at = end;
            if text.is_empty() {
                continue;
            }
            let Some(statement) = statement else {
                for word in text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$' || c == '\u{200c}' || c == '\u{200d}')) {
                    evals |= word == "eval";
                    // `x.name` is a property, `...name` is not.
                    let before = &text[..word.as_ptr() as usize - text.as_ptr() as usize];
                    if before.ends_with('.') && !before.ends_with("...") {
                        continue;
                    }
                    if let Some(&n) = numbers.get(word) {
                        let name = name(&mut scan, n);
                        scan.uses.push(Use { statement: number, name, count: 2 });
                    }
                }
                scan.statements.push(Statement { span, declares: None, in_order: false, variables: false });
                continue;
            };
            evals |= statement.evals;
            for &(n, count) in &statement.uses {
                let name = name(&mut scan, n);
                scan.uses.push(Use { statement: number, name, count });
            }
            let what = if text.starts_with("function") || text.starts_with("async function") {
                Some(Declares::Function)
            } else if text.starts_with("class ") {
                Some(Declares::Code)
            } else if text.starts_with("const ") || text.starts_with("let ") {
                kind_of_value(text)
            } else {
                None
            };
            let declares = statement.declares.zip(what).map(|(n, what)| (name(&mut scan, n), what));
            let variables = ["var ", "let ", "const "].iter().any(|word| text.starts_with(word));
            scan.statements.push(Statement { span, declares, in_order: variables || statement.expression, variables });
        }
        if evals {
            scan.statements.iter_mut().for_each(|s| s.declares = None);
        }
        scans.push(Arc::new(scan));
    }
    Some(scans)
}

/// What the value in `const x = value;` is, which was a plain one before it was written for the target: a call is not (`wrap(function () {})`).
fn kind_of_value(text: &str) -> Option<Declares> {
    let value = text.split_once('=').map_or("", |(_, value)| value.trim_start());
    let word = &value[..value.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).unwrap_or(value.len())];
    match word {
        "" if value.starts_with('(') => (!value.starts_with("(0,") && !value.starts_with("(0 ,")).then_some(Declares::Code),
        "function" | "async" => Some(Declares::Code),
        "" | "true" | "false" | "null" => Some(Declares::Constant),
        _ if word.starts_with(|c: char| c.is_ascii_digit()) => Some(Declares::Constant),
        _ => value[word.len()..].trim_start().starts_with("=>").then_some(Declares::Code),
    }
}

type Key = (usize, u64, u64);
type Scans = std::collections::HashMap<Key, (u64, Option<Arc<Scan>>)>;
static SCANS: Mutex<Option<Scans>> = Mutex::new(None);

/// The pieces that some functions were moved from or to. All other text stays as it is.
pub(super) struct Moved {
    /// `None` for a piece that was not touched.
    pieces: Vec<Option<MovedPiece>>,
}

/// A piece made of parts of the old text. The thread that reads it first puts it together.
struct MovedPiece {
    /// Where each part starts in the piece, what it is of the old text, and whether it is a line break that stands in for that.
    parts: Vec<(usize, Range<usize>, bool)>,
    len: usize,
    text: std::sync::OnceLock<String>,
}

impl Moved {
    /// How long `text` is, without making it.
    pub fn len_of(&self, i: usize, range: &Range<usize>) -> usize {
        self.pieces[i].as_ref().map_or(range.len(), |piece| piece.len)
    }

    /// The text of the piece `i`, which was `range` of `source`.
    pub fn text<'a>(&'a self, i: usize, source: &'a str, range: &Range<usize>) -> &'a str {
        let Some(piece) = &self.pieces[i] else { return &source[range.clone()] };
        piece.text.get_or_init(|| {
            let mut text = String::with_capacity(piece.len);
            for (_, old, line_break) in &piece.parts {
                text.push_str(if *line_break { "\n" } else { &source[old.clone()] });
            }
            text
        })
    }

    /// The same in the parts it is made of, without putting them together.
    pub fn parts_of<'a>(moved: Option<&'a Moved>, i: usize, source: &'a str, range: &Range<usize>) -> impl Iterator<Item = &'a str> + use<'a> {
        let piece = moved.and_then(|m| m.pieces[i].as_ref());
        let whole = if piece.is_none() { Some(&source[range.clone()]) } else { None };
        let parts = piece.into_iter().flat_map(|piece| piece.parts.iter());
        whole.into_iter().chain(parts.map(move |(_, old, line_break)| if *line_break { "\n" } else { &source[old.clone()] }))
    }

    /// Where the byte `at` of the piece `i`, which was `range`, stood in the old text.
    pub fn old_offset(&self, i: usize, at: usize, range: &Range<usize>) -> usize {
        let Some(piece) = &self.pieces[i] else { return range.start + at };
        match piece.parts.partition_point(|&(start, ..)| start <= at).checked_sub(1) {
            Some(k) => piece.parts[k].1.start + (at - piece.parts[k].0),
            None => range.start + at,
        }
    }

    /// The whole text with the moves, and where its pieces are.
    #[cfg(test)]
    fn whole(&self, source: &str, ranges: &[Range<usize>]) -> (String, Vec<Range<usize>>) {
        let (mut text, mut places, mut at) = (String::new(), Vec::new(), 0);
        for (i, r) in ranges.iter().enumerate() {
            text.push_str(&source[at..r.start]);
            let start = text.len();
            text.push_str(self.text(i, source, r));
            places.push(start..text.len());
            at = r.end;
        }
        text.push_str(&source[at..]);
        (text, places)
    }
}

/// What a piece is made of while functions are moved.
#[derive(Clone, Copy)]
enum Part {
    /// Text between statements, by its place in the whole text.
    Gap(usize, usize),
    /// A statement, by its number in the bundle.
    Statement(usize),
    /// The line break after a function that was put in, whose text ended there.
    Break(usize),
}

/// The most bytes that are put into one piece, unless the bundle is so large that this is less than a quarter of a piece.
const TAKES_IN: usize = 24 * 1024;

/// Moves functions to where they are used. One that is used by a function that moves itself goes with it, however long the chain is (a serializer
/// has a function for each kind of value, that is called by one other). Which statement uses what is known from the scans, so no text is read again.
/// A class, or a variable that holds a function, that is read once goes to where it is read too, as one pass would write it there, and in a `small` bundle one
/// that holds any plain value. In a big one those cost more than they save: the values stand beside others like them.
/// `known` is what is known of each piece of `source`, and after a move of each piece of the text it gives.
#[allow(clippy::too_many_arguments)]
pub(super) fn relocate(source: &str, ranges: &[Range<usize>], layout: &Layout, keys: &[Key], keep: bool, build: u64, small: bool, sloppy: bool, known: &mut [Known]) -> Option<Moved> {
    if std::env::var("RATHKIT_RELOCATE").is_ok_and(|v| v == "off") || ranges.len() < 2 {
        return None;
    }
    // The scan of every piece: kept from the last build when its text is the same.
    let told = layout.told.as_ref().filter(|told| told.statements.len() == layout.cuts.len());
    let scopes: Vec<usize> = ranges.iter().map(|r| layout.scope_at(r)).collect();
    let cached: Vec<Option<Option<Arc<Scan>>>> = if keep {
        let guard = SCANS.lock().expect("scans");
        keys.iter().map(|k| guard.as_ref().and_then(|m| m.get(k)).map(|(_, s)| s.clone())).collect()
    } else {
        vec![None; ranges.len()]
    };
    // One that was not touched since the last round is known.
    let wanted = |i: usize| told.is_none() && cached[i].is_none() && known[i].scan.is_none();
    let sizes: Vec<usize> = ranges.iter().map(|r| r.len()).collect();
    let fresh = super::fragments::par_map(&sizes, wanted, |i| if wanted(i) { scan(&source[ranges[i].clone()], sloppy) } else { None });
    for (known, fresh) in known.iter_mut().zip(fresh) {
        if let Some((scan, tree)) = fresh {
            *known = Known { scan: Some(Arc::new(scan)), tree: Some(tree) };
        }
    }
    let scans: Vec<Option<Arc<Scan>>> = (0..ranges.len()).map(|i| cached[i].clone().flatten().or_else(|| known[i].scan.clone())).collect();
    if keep {
        let mut guard = SCANS.lock().expect("scans");
        let map = guard.get_or_insert_with(Default::default);
        for i in 0..ranges.len() {
            map.insert(keys[i], (build, scans[i].clone()));
        }
        map.retain(|_, (used, _)| *used + 1 >= build);
    }
    // A piece that did not parse alone: leave the bundle as it is.
    let scans: Vec<Arc<Scan>> = match told {
        Some(told) => scans_told(source, ranges, layout, told)?,
        None => scans.into_iter().collect::<Option<_>>()?,
    };
    // Text outside the pieces may read a name (an export list).
    let mut outside = String::new();
    let mut at = 0;
    for r in ranges {
        outside.push_str(&source[at..r.start]);
        outside.push('\n');
        at = r.end;
    }
    outside.push_str(&source[at..]);
    // Every statement of the bundle, by number, with the piece it is in; and per name of the bundle, who uses it.
    struct Placed {
        piece: usize,
        variables: bool,
        span: Range<usize>,
    }
    let mut placed: Vec<Placed> = Vec::with_capacity(scans.iter().map(|s| s.statements.len()).sum());
    let mut numbers: crate::fxhash::FastMap<&str, usize> = Default::default();
    // Per name: the uses, as (statement, how many).
    let mut uses: Vec<Vec<(usize, u32)>> = Vec::new();
    let mut declared: Vec<Option<(usize, &str, Declares)>> = Vec::new();
    let mut in_order: Vec<bool> = Vec::new();
    let mut parts: Vec<Vec<Part>> = Vec::with_capacity(ranges.len());
    for (i, (scan, range)) in scans.iter().zip(ranges).enumerate() {
        let first = placed.len();
        let local: Vec<usize> = scan
            .names
            .iter()
            .map(|name| {
                *numbers.entry(name.as_str()).or_insert_with(|| {
                    uses.push(Vec::new());
                    uses.len() - 1
                })
            })
            .collect();
        for u in &scan.uses {
            uses[local[u.name as usize]].push((first + u.statement as usize, u.count));
        }
        let mut list = Vec::with_capacity(scan.statements.len() * 2 + 1);
        let mut at = range.start;
        for s in &scan.statements {
            let span = range.start + s.span.start..range.start + s.span.end;
            if span.start < at {
                return None;
            }
            list.push(Part::Gap(at, span.start));
            list.push(Part::Statement(placed.len()));
            at = span.end;
            declared.push(s.declares.map(|(f, what)| (local[f as usize], scan.names[f as usize].as_str(), what)));
            in_order.push(s.in_order);
            placed.push(Placed { piece: i, variables: s.variables, span });
        }
        list.push(Part::Gap(at, range.end));
        parts.push(list);
    }
    // Of two functions with one name in one body the last counts, so their order must stay. (In two bodies they are two names, but the uses of a
    // name are counted by its text.)
    let mut declarations = vec![0u32; uses.len()];
    for (name, ..) in declared.iter().flatten() {
        declarations[*name] += 1;
    }
    let budget = TAKES_IN.max(source.len() / 128);
    let mut touched = vec![false; ranges.len()];
    let mut moved = 0usize;
    // The one statement that uses what a statement declares, when the declaration may stand in front of it.
    let user = |f: usize| -> Option<usize> {
        let (name, text, what) = declared[f]?;
        // One use in the whole bundle.
        let &[(user, 1)] = uses[name].as_slice() else { return None };
        if declarations[name] != 1 || scopes[placed[f].piece] != scopes[placed[user].piece] {
            return None;
        }
        // A constant has its value when its statement has run: what reads it must come after, where it goes to as where it was.
        let fits = match what {
            // (In a function or a class it is written where it is called and nowhere else. One that is handed on there, in a list, stays: next to
            // what it was declared with it compresses better. Of any other use the pass may find that it is never reached, and leave out both.)
            Declares::Function => in_order[user] || placed[f].piece == placed[user].piece || !listed_in(&source[placed[user].span.clone()], text),
            Declares::Constant => small && in_order[user] && user > f,
            Declares::Code => in_order[user] && user > f,
        };
        (fits && user != f && !word_in(&outside, text)).then_some(user)
    };
    let mut users: Vec<Option<usize>> = (0..placed.len()).map(user).collect();
    // Where each statement ends up: the piece of its user, which may go to its own user in turn. `None` until it is known.
    // What a piece takes in is kept in bounds: one thread writes it, and the bundle is done no sooner than its longest piece. Each move saves as
    // little as the next, so the biggest stay behind, and what is only used by those goes to them.
    let goes = loop {
        let mut goes: Vec<Option<(usize, bool)>> = vec![None; placed.len()];
        let mut path: Vec<usize> = Vec::new();
        let mut on_path = vec![false; placed.len()];
        for s in 0..placed.len() {
            let mut at = s;
            while goes[at].is_none() {
                match users[at] {
                    // Of two that only call each other one stays.
                    Some(user) if !on_path[user] => {
                        on_path[at] = true;
                        path.push(at);
                        at = user;
                    }
                    _ => goes[at] = Some((placed[at].piece, false)),
                }
            }
            while let Some(f) = path.pop() {
                on_path[f] = false;
                let (to, _) = goes[at].expect("known");
                let moves = to != placed[f].piece;
                goes[f] = Some((if moves { to } else { placed[f].piece }, moves));
                at = f;
            }
        }
        let mut comes: Vec<Vec<usize>> = vec![Vec::new(); ranges.len()];
        for (f, goes) in goes.iter().enumerate() {
            if let Some((to, true)) = *goes {
                comes[to].push(f);
            }
        }
        let mut over = false;
        for list in &mut comes {
            let mut bytes: usize = list.iter().map(|&f| placed[f].span.len()).sum();
            if bytes <= budget {
                continue;
            }
            list.sort_by_key(|&f| (placed[f].span.len(), f));
            while bytes > budget {
                let Some(f) = list.pop() else { break };
                bytes -= placed[f].span.len();
                users[f] = None;
                over = true;
            }
        }
        if !over {
            break goes;
        }
    };
    let moves = |s: usize| goes[s].is_some_and(|(_, moves)| moves);
    // What is put in front of each statement, in the order it stood in.
    let mut before: crate::fxhash::FastMap<usize, Vec<usize>> = Default::default();
    for f in (0..placed.len()).filter(|&f| moves(f)) {
        let user = users[f].expect("what moves has a user");
        // In front of the declarations right before its reader: those may be written in the reader too, for which they must stay next to it.
        let mut at = user;
        if declared[f].is_some_and(|(_, _, what)| what != Declares::Function) && !moves(user) {
            while at > 0 && placed[at - 1].piece == placed[at].piece && placed[at - 1].variables && !moves(at - 1) {
                at -= 1;
            }
        }
        before.entry(at).or_default().push(f);
        let to = goes[f].map_or(0, |(to, _)| to);
        if std::env::var_os("RATHKIT_RELOCATE_LOG").is_some() {
            eprintln!("relocate {} ({} bytes) piece {} -> {to}", declared[f].map_or("", |d| d.1), placed[f].span.len(), placed[f].piece);
        }
        touched[placed[f].piece] = true;
        touched[to] = true;
        moved += 1;
    }
    for (list, _) in parts.iter_mut().zip(&touched).filter(|(_, touched)| **touched) {
        for part in std::mem::take(list) {
            let Part::Statement(s) = part else {
                list.push(part);
                continue;
            };
            if moves(s) {
                continue;
            }
            // Each after what goes in front of it.
            let mut stack: Vec<(usize, bool)> = vec![(s, false)];
            while let Some((s, ready)) = stack.pop() {
                if !ready {
                    stack.push((s, true));
                    stack.extend(before.get(&s).into_iter().flatten().rev().map(|&f| (f, false)));
                    continue;
                }
                list.push(Part::Statement(s));
                if moves(s) {
                    list.push(Part::Break(placed[s].span.end));
                }
            }
        }
    }
    if moved == 0 {
        return None;
    }
    if std::env::var_os("RATHKIT_TIMING").is_some() {
        eprintln!("  relocate: {moved} functions");
    }
    let put_together = |list: &[Part]| {
        let mut parts: Vec<(usize, Range<usize>, bool)> = Vec::new();
        let mut len = 0;
        for part in list {
            let (old, line_break) = match *part {
                Part::Gap(from, to) => (from..to, false),
                Part::Statement(s) => (placed[s].span.clone(), false),
                Part::Break(old) => (old..old + 1, true),
            };
            if old.is_empty() {
                continue;
            }
            len += old.len();
            match parts.last_mut() {
                // Goes on where the last one ended.
                Some((_, last, false)) if !line_break && last.end == old.start => last.end = old.end,
                _ => parts.push((len - old.len(), old, line_break)),
            }
        }
        MovedPiece { parts, len, text: Default::default() }
    };
    let pieces = parts.iter().zip(&touched).map(|(list, &touched)| touched.then(|| put_together(list))).collect();
    for (known, _) in known.iter_mut().zip(&touched).filter(|(_, touched)| **touched) {
        *known = Known::default();
    }
    Some(Moved { pieces })
}

fn word_in(text: &str, word: &str) -> bool {
    word_between(text, word, |_, _| true)
}

/// Whether `word` seems to stand in `text` as one of a list: of an array, of the arguments of a call, of an object (`{word}`).
/// It may be in a string: this only says which functions are worth moving.
fn listed_in(text: &str, word: &str) -> bool {
    word_between(text, word, |before, after| before.trim_end().ends_with(['[', '(', '{', ',']) && after.trim_start().starts_with([']', ')', '}', ',']))
}

/// Whether `word` is in `text` as a word of its own, between two parts that `fits` agrees to.
fn word_between(text: &str, word: &str, fits: impl Fn(&str, &str) -> bool) -> bool {
    let bytes = text.as_bytes();
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80;
    let mut from = 0;
    while let Some(i) = text[from..].find(word) {
        let (s, e) = (from + i, from + i + word.len());
        if (s == 0 || !ident(bytes[s - 1])) && (e >= bytes.len() || !ident(bytes[e])) && fits(&text[..s], &text[e..]) {
            return true;
        }
        // (A word that is part of a longer one has no other that starts inside it.)
        from = e;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_known_of_a_piece_is_of_the_text_it_has_after_a_move() {
        let pieces = ["function moved(a) { return a + 1; }\nconsole.log('one');\n", "console.log(moved(2));\nconsole.log('two');\n", "let kept = 3;\nconsole.log(kept);\n"];
        let source = pieces.concat();
        let mut ranges = Vec::new();
        for p in pieces {
            let start = ranges.last().map_or(0, |r: &Range<usize>| r.end);
            ranges.push(start..start + p.len());
        }
        let layout = Layout { tail: source.len(), cuts: ranges.iter().map(|r| r.end).collect(), ..Layout::default() };
        let mut known: Vec<Known> = ranges.iter().map(|_| Known::default()).collect();
        let moved = relocate(&source, &ranges, &layout, &[], false, 0, false, false, &mut known).expect("a function is moved");
        let (text, places) = moved.whole(&source, &ranges);
        assert!(text[places[1].clone()].contains("function moved"), "{text}");
        // A place in a function that was moved is where the function stood, and one behind it is where it was.
        let of = |word: &str| moved.old_offset(1, text.find(word).expect("it is there") - places[1].start, &ranges[1]);
        for word in ["return a", "log(moved", "log('two"] {
            assert_eq!(of(word), source.find(word).expect("it was there"), "{word}");
        }
        // The two pieces of the move are to be read again; the other is as it was.
        assert_eq!(known.iter().map(|k| k.tree.is_some()).collect::<Vec<_>>(), [false, false, true]);
        assert!(known.iter().all(|k| k.tree.is_some() == k.scan.is_some()));
        // The next round moves nothing, and leaves a tree of each piece that is the one of its text.
        assert!(relocate(&text, &places, &Layout { tail: text.len(), ..layout.clone() }, &[], false, 0, false, false, &mut known).is_none());
        for (known, range) in known.iter().zip(&places) {
            let (tree, fresh) = (known.tree.as_ref().expect("a tree"), parser::parse(&text[range.clone()], piece(false)).expect("parses"));
            let spans = |p: &parser::Parsed| p.tokens.iter().map(|t| (t.start, t.end)).collect::<Vec<_>>();
            assert_eq!(spans(tree), spans(&fresh));
        }
    }

    /// Inside another function only a call is replaced by the function; what is run at once can hold it anywhere.
    #[test]
    fn a_function_that_is_handed_on_in_another_stays() {
        for (user, moves) in [
            ("function user() { return [make].map(String); }\n", false),
            ("function user(a) { return { a, make }; }\n", false),
            ("function user(a) { a.map(make); }\n", false),
            ("function user(a) { return a || make; }\n", true),
            ("function user() { return make(1); }\n", true),
            ("console.log([make]);\n", true),
        ] {
            let source = format!("function make(a) {{ return a + 1; }}\nconsole.log('one');\n{user}console.log('two');\n");
            let cut = source.find(user).expect("it is there");
            let ranges = [0..cut, cut..source.len()];
            let layout = Layout { tail: source.len(), cuts: vec![cut, source.len()], ..Layout::default() };
            let mut known: Vec<Known> = ranges.iter().map(|_| Known::default()).collect();
            assert_eq!(relocate(&source, &ranges, &layout, &[], false, 0, false, false, &mut known).is_some(), moves, "{user}");
        }
    }

    /// Four pieces of a statement or two; `told` says what the last argument says of each cut, `None` that nothing is known.
    fn moved_as_told(pieces: &[&str], names: &[&str], statements: Vec<Option<ToldStatement>>, small: bool) -> Option<String> {
        let source = pieces.concat();
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for p in pieces {
            let start = ranges.last().map_or(0, |r| r.end);
            ranges.push(start..start + p.len());
        }
        let told = Told { names: names.iter().map(|n| n.to_string()).collect(), statements };
        let layout = Layout { tail: source.len(), cuts: ranges.iter().map(|r| r.end).collect(), told: Some(Arc::new(told)), ..Layout::default() };
        let mut known: Vec<Known> = ranges.iter().map(|_| Known::default()).collect();
        let moved = relocate(&source, &ranges, &layout, &[], false, 0, small, false, &mut known);
        assert!(known.iter().all(|k| k.tree.is_none() && k.scan.is_none()), "nothing is read");
        moved.map(|m| m.whole(&source, &ranges).0)
    }

    #[test]
    fn a_function_goes_where_the_one_that_uses_it_goes() {
        let declares = |n: u32, uses: &[u32]| Some(ToldStatement { declares: Some(n), uses: uses.iter().map(|&n| (n, 1)).collect(), ..Default::default() });
        let last = |n: u32| Some(ToldStatement { uses: vec![(n, 1)], expression: true, ..Default::default() });
        let pieces = ["function a() { return 1; }\n", "function b() { return a(); }\n", "function c() { return b; }\n", "log(new c());\n"];
        let names = ["a", "b", "c"];
        let told = || vec![declares(0, &[]), declares(1, &[0]), declares(2, &[1]), last(2)];
        let moved = moved_as_told(&pieces, &names, told(), false).expect("all move");
        assert_eq!(moved.trim_start(), pieces.concat());
        // The one use of the first is in its own piece, which it leaves with the other.
        let two = [&pieces[..2].concat(), pieces[2], pieces[3]];
        let declared = |of: &str| ["a", "b", "c"].map(|n| of.matches(&format!("function {n}(")).count());
        assert_eq!(declared(&moved_as_told(&two, &names, vec![None, declares(2, &[1]), last(2)], false).expect("the last moves")), [1, 1, 1]);
        // Of two that only call each other one stays.
        let round = ["function a() { return b(); }\n", "function b() { return a(); }\n"];
        let moved = moved_as_told(&round, &["a", "b"], vec![declares(0, &[1]), declares(1, &[0])], false).expect("one goes to the other");
        assert_eq!(moved.trim_start(), round.concat());
        // The biggest stay when a piece would take in too much, and what only they use stays or goes to them.
        let big = format!("function b() {{ a(); return '{}'; }}\n", "x".repeat(TAKES_IN));
        let moved = moved_as_told(&[pieces[0], "log(1);\n", &big, pieces[2], pieces[3]], &names, vec![declares(0, &[]), Some(ToldStatement::default()), declares(1, &[0]), declares(2, &[1]), last(2)], false);
        let moved = moved.expect("the small ones move");
        let order: Vec<usize> = ["log(1)", "function a(", "function b(", "function c(", "log(new c())"].iter().map(|t| moved.find(t).expect("it is there")).collect();
        assert!(order.is_sorted(), "{order:?}");
    }

    #[test]
    fn what_is_told_of_a_text_moves_what_reading_it_would() {
        let declares = |n: u32| Some(ToldStatement { declares: Some(n), ..Default::default() });
        let uses = |n: u32, count: u32| Some(ToldStatement { uses: vec![(n, count)], expression: true, ..Default::default() });
        let function = ["function f(a) { return a + 1; }\n", "log('one');\n", "log(f(2));\n"];
        let one = || Some(ToldStatement { expression: true, ..Default::default() });
        let moved = "log('one');\nfunction f(a) { return a + 1; }\nlog(f(2));\n";
        assert_eq!(moved_as_told(&function, &["f"], vec![declares(0), one(), uses(0, 1)], false).map(|t| t.trim_start().to_string()).as_deref(), Some(moved));
        // Used twice.
        assert_eq!(moved_as_told(&function, &["f"], vec![declares(0), one(), uses(0, 2)], false), None);
        // Text that nothing is known of has the name: as a word only.
        let unknown = |text: &str| moved_as_told(&[function[0], text, function[2]], &["f"], vec![declares(0), None, uses(0, 1)], false);
        assert_eq!(unknown("log({ a: () => f });\n"), None);
        assert_eq!(unknown("log(...f);\n"), None);
        assert!(unknown("log(off, $f, f1, a.f);\n").is_some());
        // What is not written as a function declaration does not hoist (`--target es5` writes some as variables).
        assert_eq!(moved_as_told(&["var f = wrap(function () {});\n", function[1], function[2]], &["f"], vec![declares(0), one(), uses(0, 1)], false), None);
        // A constant only goes in a small text, forward, and to what runs in order.
        let constant = ["const k = 'a value';\n", "log('one');\n", "log(k);\n"];
        let told = |last| vec![declares(0), one(), last];
        assert!(moved_as_told(&constant, &["k"], told(uses(0, 1)), true).is_some());
        assert_eq!(moved_as_told(&constant, &["k"], told(uses(0, 1)), false), None);
        let late = Some(ToldStatement { uses: vec![(0, 1)], ..Default::default() });
        assert_eq!(moved_as_told(&[constant[0], constant[1], "function g() { return k; }\n"], &["k"], told(late), true), None);
        assert_eq!(moved_as_told(&["log(k);\n", constant[1], constant[0]], &["k"], vec![uses(0, 1), one(), declares(0)], true), None);
    }

    #[test]
    fn a_function_in_a_variable_moves_in_a_big_bundle_too() {
        let value = |of: &str| [format!("{of};\n"), "log('one');\n".to_string(), "log({ v });\n".to_string()];
        let told = || vec![Some(ToldStatement { declares: Some(0), ..Default::default() }), Some(ToldStatement::default()), Some(ToldStatement { uses: vec![(0, 1)], expression: true, ..Default::default() })];
        let moves = |of: &str, small: bool| {
            let pieces = value(of);
            let pieces: Vec<&str> = pieces.iter().map(String::as_str).collect();
            let as_told = moved_as_told(&pieces, &["v"], told(), small);
            let source = pieces.concat();
            let mut ranges: Vec<Range<usize>> = Vec::new();
            for p in &pieces {
                let start = ranges.last().map_or(0, |r| r.end);
                ranges.push(start..start + p.len());
            }
            let layout = Layout { tail: source.len(), cuts: ranges.iter().map(|r| r.end).collect(), ..Layout::default() };
            let mut known: Vec<Known> = ranges.iter().map(|_| Known::default()).collect();
            let as_read = relocate(&source, &ranges, &layout, &[], false, 0, small, false, &mut known).map(|m| m.whole(&source, &ranges).0);
            assert_eq!(as_told, as_read, "{of}");
            as_told.is_some()
        };
        for code in ["const v = (a) => a", "let v = a => a", "let v = async (a) => a", "const v = function () { return 1 }", "const v = $a => $a"] {
            assert!(moves(code, false) && moves(code, true), "{code}");
        }
        assert!(!moves("var v = () => 1", true));
        for value in ["const v = 'a'", "let v = [1, 2]", "let v = true", "const v = /a(b)/", "const v = { k: (a) => a }"] {
            assert!(!moves(value, false) && moves(value, true), "{value}");
        }
    }
}
