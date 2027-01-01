//! Minifying a bundle in pieces, side by side.
//!
//! A bundle is a run of top-level statements (the modules' code), so it can be cut between
//! statements and each piece parsed, analyzed and written by its own thread. What the pieces
//! share is only the top level: a name declared in one piece may be read in another, so those
//! names are chosen once for the whole bundle, between the analysis of the pieces and the
//! naming inside them. Every other name belongs to one piece alone.
//!
//! The result is the same text a single pass over the whole bundle gives, except that
//! statements on either side of a cut are never merged into one declaration. If any piece
//! fails to parse on its own (the bundler's cuts were wrong, or a source file held text that
//! looks like one) the whole bundle is minified in one pass instead.
//!
//! The statements of a big CommonJS module can be pieces too: the module is one statement of the
//! bundle, but its body is a list of statements, and the opening and closing of its function are
//! text kept as written (the layout's `fixed` ranges). The names the pieces of such a body declare
//! belong to the function, not to the bundle, so each body is a group of its own (`bodies`): it
//! reuses the short names of the bundle except those its pieces read. What the kept text and the
//! pieces both name (`names`) is chosen with them. The text written is not what one pass writes
//! (names are chosen by group, not by frequency in one scope), so these are checked by running programs.

use super::leftover::{self, Part};
use crate::ast::Names;
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// How the text of a bundle is laid out.
#[derive(Clone, Debug, Default)]
pub struct Layout {
    /// The text before this offset is the opening of a wrapper, written as it is.
    pub head: usize,
    /// The text from this offset on is the closing of the wrapper. Both lie outside every piece.
    pub tail: usize,
    /// Offsets between `head` and `tail` where one top-level statement has ended, in order.
    pub cuts: Vec<usize>,
    /// Names the wrapper declares outside the text: no new name may be one of them.
    pub reserved: Vec<String>,
    /// Text between `head` and `tail` that is not minified, only stripped of white space and comments: the opening and closing of a
    /// function whose body is cut into pieces (a CommonJS module's wrapper). It holds no statement a piece could take and nothing
    /// it declares may be renamed; every name it writes is kept as written wherever a piece declares it. Both ends of each range are in `cuts`.
    pub fixed: Vec<std::ops::Range<usize>>,
    /// Names written in `fixed` text that belong to the pieces: `(where, scope, declares)`. The scope is 0 for the bundle's own top level
    /// or `k + 1` for the body `k`. A name that `declares` is a binding of that scope that no piece declares (the module's own name,
    /// the parameters of its function); the others are read from a piece's scope when a piece declares them. All are renamed with the rest.
    /// In order of position, each inside one of the fixed ranges; the words of fixed text that are not here stay as written.
    pub names: Vec<(std::ops::Range<usize>, usize, bool)>,
    /// Ranges of pieces that are the body of one function: what such a body declares is not visible outside it, nor to another body.
    /// Both ends are in `cuts`. A range can lie in another one (a big function of a module that is cut itself), which comes first in the list.
    pub bodies: Vec<std::ops::Range<usize>>,
    /// What the maker of the text knows of its statements, so that the text need not be read to find out.
    pub told: Option<std::sync::Arc<Told>>,
}

/// What is known of the text up to each cut (from the cut before it) without reading it.
#[derive(Clone, Debug, Default)]
pub struct Told {
    /// The names that can be moved, each declared once in the text.
    pub names: Vec<String>,
    /// For each cut, the statement that ends there; `None` for text of which nothing is known.
    pub statements: Vec<Option<ToldStatement>>,
}

#[derive(Clone, Debug, Default)]
pub struct ToldStatement {
    /// The function, or the constant of a plain value, that is all it declares: a place in `Told::names`.
    pub declares: Option<u32>,
    /// The uses of names of `Told::names`: which, and how many.
    pub uses: Vec<(u32, u32)>,
    /// It is an expression.
    pub expression: bool,
    /// It has a direct `eval`, which may use any name.
    pub evals: bool,
}

/// Bundles smaller than this are not worth cutting.
const MIN_BYTES: usize = 16 * 1024;

/// The least size of a piece, outside watch mode.
const PIECE_BYTES: usize = 8 * 1024;

/// The same for a bundle under `FEW_PIECES_BYTES`. In pieces of 8 KB it is two or three, of which one is most of the work.
const SMALL_PIECE_BYTES: usize = 4 * 1024;
const FEW_PIECES_BYTES: usize = 24 * 1024;

/// Below this a bundle is a small one (see `relocate`).
const SMALL_BUNDLE: usize = 96 * 1024;

/// In watch mode, bundles from this size are cut, into pieces of at least `WATCH_PIECE_BYTES`.
const WATCH_MIN_BYTES: usize = 16 * 1024;
const WATCH_PIECE_BYTES: usize = 8 * 1024;

/// How many pieces a bundle is cut into, on every machine. The cuts decide what is written (a declaration is never joined to one on the other
/// side of a cut, and the names are chosen by group), so they must not depend on the number of cores: the same bundle gives the same text on a
/// machine of one core and on one of sixty-four. 32 is what a machine of eight threads cut into (`threads * 4`), the machine of the published runs.
const PIECES: usize = 32;

/// The size a piece gets at most, so a bundle of more than 4 MB is cut into more of them. In 32 pieces TypeScript's compiler had some that take
/// 15 ms, and the threads that found none left waited 6 ms for the last.
const MOST_PIECE_BYTES: usize = 128 * 1024;

/// As `minify`, for a bundle whose layout is known, saying where every token went when asked.
pub fn minify_chunk(source: &str, layout: &Layout, options: &Options, anchors: Option<&mut Anchors>) -> Result<String, String> {
    // What `run` finds in a text that is not made in pieces.
    let in_one = |anchors: Option<&mut Anchors>, barriers: &[u32]| {
        let mut found = anchors.is_some().then(Vec::new);
        let out = run(source, options, found.as_mut(), barriers, None, false, None)?;
        if let (Some(anchors), Some(found)) = (anchors, found) {
            *anchors = found.into();
        }
        Ok(out)
    };
    // `RATHKIT_FRAGMENTS`: `off` minifies in one pass; `whole` does too but treats the layout's
    // cuts as places declarations are not merged across, which is what the pieces do (for
    // checking one against the other); `strict` fails where it would fall back to one pass.
    let mode = std::env::var("RATHKIT_FRAGMENTS").unwrap_or_default();
    let ranges = if mode == "off" { Vec::new() } else { pieces(source.len(), layout) };
    if ranges.len() < 2 || !options.any() {
        let mut first = anchors.is_some().then(Vec::new);
        let mut notes = second_round(options).then(super::leftover::Notes::default);
        let mut out = super::run_noting(source, options, first.as_mut(), &[], None, false, None, notes.as_mut())?;
        if let Some(notes) = notes {
            out = second_look_where_needed(out, &notes, options, first.as_mut(), false, None);
        }
        if let (Some(anchors), Some(first)) = (anchors, first) {
            *anchors = first.into();
        }
        return Ok(out);
    }
    if mode == "whole" {
        let barriers: Vec<u32> = ranges[1..].iter().map(|r| r.start as u32).collect();
        return in_one(anchors, &barriers);
    }
    // Functions that only another piece calls are moved there (`relocate`).
    // What the bundler told of the text needs no keeping.
    let keep_scans = KEEP_PIECES.load(Ordering::Relaxed) && layout.told.as_ref().is_none_or(|told| told.statements.len() != layout.cuts.len());
    let scan_keys: Vec<PieceKey> = if keep_scans { piece_keys(&ranges, source.len(), options, |i| std::iter::once(&source[ranges[i].clone()])) } else { Vec::new() };
    let mut known: Vec<super::relocate::Known> = ranges.iter().map(|_| Default::default()).collect();
    let moved = super::relocate::relocate(source, &ranges, layout, &scan_keys, keep_scans, BUILD.load(Ordering::Relaxed) as u64, source.len() < SMALL_BUNDLE, options.sloppy, &mut known);
    let mut trees: Vec<Mutex<Option<parser::Parsed>>> = known.into_iter().map(|k| Mutex::new(k.tree)).collect();
    if let Some(moved) = moved {
        let mut found = anchors.is_some().then(Anchors::default);
        match in_pieces(source, layout, &ranges, options, found.as_mut(), Some(&moved), &trees) {
            Ok(out) => {
                if let (Some(anchors), Some(found)) = (anchors, found) {
                    *anchors = found;
                }
                return Ok(out);
            }
            Err(e) if mode == "strict" => return Err(e),
            // They are of the text with the moves.
            Err(_) => trees = Vec::new(),
        }
    }
    let mut local = anchors.is_some().then(Anchors::default);
    match in_pieces(source, layout, &ranges, options, local.as_mut(), None, &trees) {
        Ok(out) => {
            if let (Some(list), Some(found)) = (anchors, local) {
                *list = found;
            }
            Ok(out)
        }
        Err(e) if mode == "strict" => Err(e),
        Err(_) => in_one(anchors, &[]),
    }
}

impl Layout {
    /// The scope of the text in `range`: `k + 1` for the innermost body `k` around it, 0 for the bundle's own top level.
    pub(super) fn scope_at(&self, range: &std::ops::Range<usize>) -> usize {
        self.bodies.iter().rposition(|b| b.start <= range.start && range.end <= b.end).map_or(0, |k| k + 1)
    }

    /// For each scope, the one around it (the top level is its own).
    fn parents(&self) -> Vec<usize> {
        let around = |k: usize| self.bodies[..k].iter().rposition(|b| b.start <= self.bodies[k].start && self.bodies[k].end <= b.end).map_or(0, |j| j + 1);
        std::iter::once(0).chain((0..self.bodies.len()).map(around)).collect()
    }
}

/// The byte ranges of the pieces: the text between `head` and `tail` that is not fixed, cut at the layout's cuts
/// into parts of about the same size.
fn pieces(len: usize, layout: &Layout) -> Vec<std::ops::Range<usize>> {
    let (head, tail) = (layout.head, layout.tail.min(len));
    // The runs of text between the fixed ranges.
    let mut regions: Vec<std::ops::Range<usize>> = Vec::new();
    let mut from = head;
    for f in &layout.fixed {
        if f.start > from {
            regions.push(from..f.start);
        }
        from = f.end;
    }
    if tail > from {
        regions.push(from..tail);
    }
    let size: usize = regions.iter().map(|r| r.len()).sum();
    // `RATHKIT_FRAGMENT_BYTES` sets both the least size worth cutting and the size of a piece
    // (the tests use a small one to cut small programs into many pieces).
    let forced = std::env::var("RATHKIT_FRAGMENT_BYTES").ok().and_then(|v| v.parse::<usize>().ok());
    // A build that stays up to rebuild (watch mode) cuts smaller bundles too, so that a change minifies the one piece it is in and keeps the rest: the
    // second look at a whole small bundle is most of what a minified rebuild costs. The text is up to one percent larger than a build that is run
    // once makes of the same files.
    let (least, floor) = if KEEP_PIECES.load(Ordering::Relaxed) { (WATCH_MIN_BYTES, WATCH_PIECE_BYTES) } else { (MIN_BYTES, if size < FEW_PIECES_BYTES { SMALL_PIECE_BYTES } else { PIECE_BYTES }) };
    if forced.is_none() && size < least {
        return Vec::new();
    }
    let target = forced.unwrap_or_else(|| (size / PIECES).clamp(floor, MOST_PIECE_BYTES));
    let mut out = Vec::new();
    for region in regions {
        let first = out.len();
        let mut start = region.start;
        for &cut in &layout.cuts {
            if cut > start && cut < region.end && cut - start >= target {
                out.push(start..cut);
                start = cut;
            }
        }
        // A small remainder joins the piece before it (in the same run of text).
        let joins = out.len() > first && region.end - start < target / 2;
        match out.last_mut() {
            Some(last) if joins => last.end = region.end,
            _ => out.push(start..region.end),
        }
    }
    // One piece that is most of the text (a huge module is a single statement) leaves nothing to
    // gain, and one pass overlaps its own steps better.
    let biggest = out.iter().map(|r| r.len()).max().unwrap_or(0);
    if forced.is_none() && biggest * 5 > size * 3 {
        return Vec::new();
    }
    out
}

/// Runs `f` for `0..n`, results in order: on several threads where `work` says there is something to do, and on this one for the rest. In a
/// rebuild most pieces are kept, and starting threads for them takes longer than what is left to do. Those with the greatest of
/// `sizes` go first.
pub(super) fn par_map<T: Send>(sizes: &[usize], work: impl Fn(usize) -> bool, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let n = sizes.len();
    let busy: Vec<usize> = (0..n).filter(|&i| work(i)).collect();
    let mut made = crate::par::map_big_first(busy.len(), |k| sizes[busy[k]], |k| f(busy[k])).into_iter();
    let mut next = busy.iter().peekable();
    (0..n).map(|i| if next.next_if_eq(&&i).is_some() { made.next().expect("one for each piece with work") } else { f(i) }).collect()
}

/// The keys of the pieces of `source`; hashing is quick, so only the text of a large bundle is shared out.
/// `text_of`: the text of a piece, in parts.
fn piece_keys<'a, T: Iterator<Item = &'a str>>(ranges: &[std::ops::Range<usize>], len: usize, options: &Options, text_of: impl Fn(usize) -> T + Sync) -> Vec<PieceKey> {
    let sizes: Vec<usize> = ranges.iter().map(|r| r.len()).collect();
    par_map(&sizes, |_| len >= 1 << 20, |i| piece_key(text_of(i), options))
}

/// One piece, parsed and analyzed.
struct Unit<'s> {
    source: &'s str,
    /// 0 for the bundle's own top level; `k` for the body of function `k - 1` of the layout's `bodies`.
    group: usize,
    parsed: parser::Parsed,
    facts: Facts,
    prep: Option<Prep>,
    /// The text of the `else` branches taken out of the tree (see `drop_silent_else`).
    gone: Vec<(u32, u32)>,
    /// Identifiers nothing in the piece declares, with how often each stands (an `export { a }`
    /// of a name declared elsewhere counts as one).
    unresolved: Vec<(Atom, u32)>,
}

/// What choosing the names of the bundle's top level needs to know about one piece. It is kept, with the text the piece wrote, for a
/// piece that has not changed (see `keep_pieces`): then the piece is neither parsed nor analyzed again.
#[derive(Clone, Default)]
struct Summary<'a> {
    /// The root scope has a direct `eval`.
    eval: bool,
    /// The top-level names of the piece (one per variable), in order, how often each is used, and whether it must keep its name.
    roots: Vec<(Cow<'a, str>, u32, bool)>,
    /// Names given to an anonymous function by an assignment to a name that is declared in another piece.
    inferred_outer: Vec<Cow<'a, str>>,
    /// The names of the symbols that stay as they are.
    kept: Vec<Cow<'a, str>>,
    /// Identifiers nothing in the piece declares, with how often each stands.
    unresolved: Vec<(Cow<'a, str>, u32)>,
    /// Those of them that the piece assigns to.
    assigned: Vec<Cow<'a, str>>,
    /// The top-level names whose value nothing in the piece changes once they have it; whether that is from the start (a function), or
    /// from where they are declared.
    steady: Vec<(Cow<'a, str>, bool)>,
    /// Whether the first and the last statement of the piece are `var` declarations.
    first_var: bool,
    last_var: bool,
}

impl<'a> Summary<'a> {
    /// `names`: those of the piece's tree, which is dropped as soon as the piece is written.
    fn of(unit: &Unit, names: &'a Names) -> Summary<'a> {
        let (ast, sem) = (&unit.parsed.ast, &unit.parsed.semantic);
        let mut summary = Summary::default();
        if let Some(prep) = &unit.prep {
            let root = sem.root_scope();
            summary.eval = sem.scope(root).flags & scope_flags::HAS_EVAL != 0;
            for &sym in sem.scope(root).symbols() {
                let c = prep.canon[sym.index()];
                if c != sym.index() {
                    continue;
                }
                summary.roots.push((Cow::Borrowed(names.of(sem.symbol(sym).name)), prep.uses[c], prep.fixed[c]));
            }
            summary.inferred_outer = prep.inferred_outer.iter().map(|&a| Cow::Borrowed(names.of(a))).collect();
            summary.kept = prep.kept.iter().map(|&a| Cow::Borrowed(names.of(a))).collect();
        }
        summary.unresolved = unit.unresolved.iter().map(|&(a, n)| (Cow::Borrowed(names.of(a)), n)).collect();
        for &n in sem.unresolved() {
            if let NodeKind::Ident(a) = ast[n].kind && ast[n].has(flags::ASSIGNED) {
                summary.assigned.push(Cow::Borrowed(names.of(a)));
            }
        }
        summary.steady = steady_names(ast, sem, names);
        let var_at = |first: bool| -> bool {
            let NodeKind::Program(list) = ast[ast.root].kind else { return false };
            let statements = ast.list(list);
            let statement = if first { statements.first() } else { statements.last() };
            statement.is_some_and(|&n| matches!(ast[n].kind, NodeKind::VarDecl { kind: crate::ast::VarKind::Var, .. }))
        };
        summary.first_var = var_at(true);
        summary.last_var = var_at(false);
        summary
    }

    fn owned(&self) -> Summary<'static> {
        Summary {
            eval: self.eval,
            roots: self.roots.iter().map(|(n, u, f)| (Cow::Owned(n.to_string()), *u, *f)).collect(),
            inferred_outer: self.inferred_outer.iter().map(|n| Cow::Owned(n.to_string())).collect(),
            kept: self.kept.iter().map(|n| Cow::Owned(n.to_string())).collect(),
            unresolved: self.unresolved.iter().map(|(n, c)| (Cow::Owned(n.to_string()), *c)).collect(),
            assigned: self.assigned.iter().map(|n| Cow::Owned(n.to_string())).collect(),
            steady: self.steady.iter().map(|(n, s)| (Cow::Owned(n.to_string()), *s)).collect(),
            first_var: self.first_var,
            last_var: self.last_var,
        }
    }
}

/// The names a piece declares at its top level and gives a value once (see `Summary::steady`).
fn steady_names<'a>(ast: &Ast, sem: &Semantic, names: &'a Names) -> Vec<(Cow<'a, str>, bool)> {
    use crate::semantic::symbol_flags::DYNAMIC;
    let mut out = Vec::new();
    for &sym in sem.scope(sem.root_scope()).symbols() {
        let symbol = sem.symbol(sym);
        if matches!(symbol.kind, SymbolKind::Function | SymbolKind::LexicalFunction | SymbolKind::Import) && symbol.writes == 0 && symbol.flags & DYNAMIC == 0 {
            out.push((Cow::Borrowed(names.of(symbol.name)), true));
        }
    }
    let NodeKind::Program(list) = ast[ast.root].kind else { return out };
    for &statement in ast.list(list) {
        let NodeKind::VarDecl { decls, .. } = ast[statement].kind else { continue };
        for &d in ast.list(decls) {
            let NodeKind::VarDeclarator { target, init: Some(_) } = ast[d].kind else { continue };
            let NodeKind::BindingIdent(name) = ast[target].kind else { continue };
            let once = sem.symbol_of(target).map(|sym| sem.symbol(sym)).is_some_and(|symbol| symbol.writes == 1 && symbol.decl == Some(target) && symbol.flags & DYNAMIC == 0);
            if once {
                out.push((Cow::Borrowed(names.of(name)), false));
            }
        }
    }
    out
}

/// For each piece, the names it reads from other pieces that have their value before anything in it runs, and keep it: a function, or a
/// variable declared in a piece before it, that is declared once and that nothing assigns to. None when a piece has a direct `eval`.
fn settled_names<'a>(summaries: &[&'a Summary<'a>], groups: &[usize], layout: &Layout, source: &str) -> Vec<Vec<&'a str>> {
    if summaries.iter().any(|s| s.eval) {
        return vec![Vec::new(); summaries.len()];
    }
    // Where each name is declared, and whether it has its value from the start; `None` for one that is declared twice or can change.
    let mut steady: HashMap<&str, Option<(usize, bool)>> = HashMap::default();
    for (i, s) in summaries.iter().enumerate() {
        let own: HashMap<&str, bool> = s.steady.iter().map(|(name, from_start)| (name.as_ref(), *from_start)).collect();
        for (name, _, _) in &s.roots {
            steady.entry(name.as_ref()).and_modify(|e| *e = None).or_insert_with(|| own.get(name.as_ref()).map(|&from_start| (i, from_start)));
        }
    }
    let kept = layout.names.iter().map(|(range, _, _)| &source[range.clone()]);
    for name in summaries.iter().flat_map(|s| s.assigned.iter().map(|n| n.as_ref())).chain(kept) {
        if let Some(e) = steady.get_mut(name) {
            *e = None;
        }
    }
    let parents = layout.parents();
    // A function can be called before what stands above it in the body around it has run: there only what has its value from the start counts.
    let inside = |mut scope: usize, outer: usize| {
        while scope != 0 && scope != outer {
            scope = parents[scope];
        }
        scope == outer
    };
    let settled = |i: usize, name: &str| {
        matches!(steady.get(name), Some(&Some((at, from_start))) if inside(groups[i], groups[at]) && (from_start || at < i && (groups[at] == groups[i] || groups[at] == 0 && parents[groups[i]] == 0)))
    };
    summaries.iter().enumerate().map(|(i, s)| s.unresolved.iter().map(|(name, _)| name.as_ref()).filter(|name| settled(i, name)).collect()).collect()
}

/// A piece kept from the last build: what it was (its summary), and what it wrote when the names it reads and the names no new name may
/// be were as `deps` says.
struct Kept {
    summary: Summary<'static>,
    deps: u64,
    written: std::sync::Arc<str>,
}

type PieceKey = (usize, u64, u64);

static KEEP_PIECES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The pieces of the last build that kept them, by what they are (their text and the options).
/// Each with the build it was last used in. The chunks of one build are minified side by side and each adds its own pieces, so the map
/// is not replaced; what neither this build nor the one before used is dropped.
static KEPT: Mutex<Option<HashMap<PieceKey, (u64, std::sync::Arc<Kept>)>>> = Mutex::new(None);
static BUILD: AtomicUsize = AtomicUsize::new(0);

/// A build is starting: the pieces its chunks use are the ones to keep.
pub fn next_build() {
    BUILD.fetch_add(1, Ordering::Relaxed);
}

/// For a build that is run again with most of its text the same (watching): a piece of a big bundle that comes out as it did, with
/// the same names given to everything it shares with the others, is not parsed and written again. The output is what it would be
/// without this; only the time differs. Costs the memory of the last bundle's text.
/// How many pieces were taken from the last build instead of being written again, over the life of the process (for tests).
pub static REUSED_PIECES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn keep_pieces(on: bool) {
    KEEP_PIECES.store(on, Ordering::Relaxed);
}

/// Drops every piece kept.
pub fn forget_pieces() {
    *KEPT.lock().expect("kept pieces") = None;
}

fn piece_key<'a>(parts: impl Iterator<Item = &'a str>, options: &Options) -> PieceKey {
    use std::hash::Hasher;
    let mut h = crate::fxhash::FxHasher::default();
    let mut len = 0;
    // A second, different number from a sample of the text and the options, so two texts must agree on both.
    let mut sample = 0xcbf2_9ce4_8422_2325u64;
    for part in parts {
        h.write(part.as_bytes());
        len += part.len();
        for &b in part.as_bytes().iter().step_by(61) {
            sample = (sample ^ b as u64).wrapping_mul(0x0100_0000_01b3);
        }
    }
    let flags = options.whitespace as u64 | (options.identifiers as u64) << 1 | (options.syntax as u64) << 2 | (options.legacy as u64) << 3 | (options.keep_names.unwrap_or(false) as u64) << 4 | (options.keep_names.is_some() as u64) << 5 | (options.strict as u64) << 6 | (options.sloppy as u64) << 7 | (options.old_assign as u64) << 8 | (options.old_null as u64) << 9;
    (len, h.finish(), sample ^ flags.wrapping_mul(0x9e37_79b9_7f4a_7c15))
}

/// What one piece wrote depends on: for each name it declares at the top level or reads from another piece, the name chosen for it, and
/// the names no new name may be (the same for every piece), whether more text follows it, which of its constants no other piece reads, and
/// which names of other pieces never change.
fn deps_of(summary: &Summary, names: &HashMap<&str, String>, avoid: u64, follows: bool, private: &[&str], settled: &[&str]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = crate::fxhash::FxHasher::default();
    avoid.hash(&mut h);
    follows.hash(&mut h);
    private.hash(&mut h);
    settled.hash(&mut h);
    for name in summary.roots.iter().map(|r| r.0.as_ref()).chain(summary.unresolved.iter().map(|u| u.0.as_ref())) {
        name.hash(&mut h);
        names.get(name).hash(&mut h);
    }
    h.finish()
}

/// The longest name that a new name can be, in bytes: there are 14 million shorter ones, more than any piece could use up.
const LONGEST_NEW_NAME: usize = 4;

/// The names no new name may be, as one number that does not depend on the order they are in. A long name is no new name anyway: a change that
/// brings a global with a long name leaves the pieces as they are.
fn avoid_digest(avoid: &Avoid) -> u64 {
    let sum = |set: &HashSet<&str>| -> u64 {
        use std::hash::{Hash, Hasher};
        set.iter()
            .filter(|name| name.len() <= LONGEST_NEW_NAME)
            .map(|name| {
                let mut h = crate::fxhash::FxHasher::default();
                name.hash(&mut h);
                h.finish()
            })
            .fold(0u64, |a, b| a.wrapping_add(b).wrapping_add(1_000_003))
    };
    sum(&avoid.kept).wrapping_mul(31).wrapping_add(sum(&avoid.globals))
}

/// For each piece, the names it declares at its top level that no other piece declares or reads, and that no text kept as written names:
/// what is declared and read inside the piece alone. Sorted. Empty for all when a piece has a direct `eval`.
fn private_names<'a>(summaries: &[&'a Summary<'a>], layout: &Layout, source: &str) -> Vec<Vec<&'a str>> {
    if summaries.iter().any(|s| s.eval) {
        return vec![Vec::new(); summaries.len()];
    }
    let mut elsewhere: HashMap<&str, u32> = HashMap::default();
    for s in summaries {
        for (name, _, _) in &s.roots {
            *elsewhere.entry(name.as_ref()).or_default() += 1;
        }
        for (name, _) in &s.unresolved {
            *elsewhere.entry(name.as_ref()).or_default() += 2;
        }
        for name in s.kept.iter().chain(&s.inferred_outer) {
            *elsewhere.entry(name.as_ref()).or_default() += 2;
        }
    }
    for (range, _, _) in &layout.names {
        *elsewhere.entry(&source[range.clone()]).or_default() += 2;
    }
    summaries
        .iter()
        .map(|s| {
            let mut own: Vec<&'a str> = s.roots.iter().filter(|(name, _, _)| elsewhere.get(name.as_ref()) == Some(&1)).map(|(name, _, _)| name.as_ref()).collect();
            own.sort_unstable();
            own
        })
        .collect()
}

fn analyze<'s>(text: &'s str, range: &std::ops::Range<usize>, layout: &Layout, options: &Options, tree: Option<parser::Parsed>) -> Result<Unit<'s>, String> {
    let (parsed, gone) = parse_piece(text, options, tree)?;
    let mut facts = Facts::default();
    facts.collect(&parsed.ast, &parsed.semantic, text);
    facts.occurrences.shrink_to_fit();
    let prep = options.identifiers.then(|| facts.prepare(&parsed.ast, &parsed.semantic, options));
    let mut counts: HashMap<Atom, u32> = HashMap::default();
    for &(node, _) in &facts.unresolved {
        if let NodeKind::Ident(a) = parsed.ast[node].kind {
            *counts.entry(a).or_default() += 1;
        }
    }
    let root = parsed.semantic.root_scope();
    for (_, local, _) in &facts.export_specifiers {
        if parsed.semantic.lookup_local(root, *local).is_none() {
            *counts.entry(*local).or_default() += 1;
        }
    }
    let unresolved = counts.into_iter().collect();
    let group = layout.scope_at(range);
    Ok(Unit { source: text, group, parsed, facts, prep, gone, unresolved })
}

/// The syntax tree of a piece, and the `else` branches taken out of it. The same text gives the same tree, node for node.
fn parse_piece(text: &str, options: &Options, tree: Option<parser::Parsed>) -> Result<(parser::Parsed, Vec<(u32, u32)>), String> {
    let mut parsed = match tree {
        Some(parsed) => parsed,
        None => parser::parse(text, super::relocate::piece(options.sloppy)).map_err(|e| format!("cannot minify: {e}"))?,
    };
    // All pieces are held at once, and there is room for more than twice the tokens they have: what follows goes there.
    parsed.tokens.shrink_to_fit();
    parsed.semantic.shrink();
    let gone = if options.syntax { drop_silent_else(text, &mut parsed) } else { Vec::new() };
    Ok((parsed, gone))
}

fn second_round(options: &Options) -> bool {
    options.syntax && options.identifiers && std::env::var_os("RATHKIT_SECOND_ROUND").is_none_or(|v| v != "off")
}

/// What one set of rewrites leaves to do (a constant now written in place, a name now unused, a sum of two numbers) shows only in the text
/// they made. One more look at the written piece, with the names as they are and the top level left alone (other pieces read it), finds those.
/// `shared` is `None` for a text that is all of a bundle: nothing else reads its top level.
fn second_look(out: String, options: &Options, found: Option<&mut Vec<Anchor>>, follows: bool, shared: Option<&crate::compress::Outside>) -> String {
    if !second_round(options) {
        return out;
    }
    let again = Options { identifiers: false, keep_top_level: options.keep_top_level || shared.is_some(), ..*options };
    let mut places = found.is_some().then(Vec::new);
    match super::run_text(&out, &again, places.as_mut(), shared, follows) {
        Ok(next) if next.len() <= out.len() => {
            if let (Some(list), Some(mut places)) = (found, places) {
                super::compose_anchors(list, &mut places);
                *list = places;
            }
            next
        }
        _ => out,
    }
}

/// `RATHKIT_STRETCH_BYTES`: the size of the parts such a function is cut in, and of the function itself (for checking small programs).
pub(super) fn stretch_bytes() -> Option<usize> {
    static BYTES: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *BYTES.get_or_init(|| std::env::var("RATHKIT_STRETCH_BYTES").ok().and_then(|v| v.parse().ok()))
}

/// The bytes of a text that one thread reads again at most, when it can be cut.
pub(super) const STRETCH: usize = 64 << 10;

/// `second_look` at what is worth it: only the statements in which the first pass left something, by the notes of what it wrote.
fn second_look_where_needed(out: String, notes: &super::leftover::Notes, options: &Options, found: Option<&mut Vec<Anchor>>, follows: bool, shared: Option<&crate::compress::Outside>) -> String {
    if !second_round(options) {
        return out;
    }
    // `RATHKIT_SECOND_ROUND=whole` reads all of it again, to see what the notes miss.
    if std::env::var_os("RATHKIT_SECOND_ROUND").is_some_and(|v| v == "whole") {
        return second_look(out, options, found, follows, shared);
    }
    let small = shared.is_none() && out.len() < crate::compress::join_min();
    let Some(parts) = leftover::parts(&out, notes, shared.is_none() && !options.keep_top_level, small) else { return out };
    // Statements next to each other that are both read again, or both not, are one part.
    let most = stretch_bytes().unwrap_or(STRETCH);
    let mut cuts: Vec<(usize, Part)> = Vec::new();
    for (at, part) in parts {
        if cuts.last().is_none_or(|&(from, last)| last != part || matches!(part, Part::Edge | Part::Function(..)) || (part != Part::Fine && at - from >= most)) {
            cuts.push((at, part));
        }
    }
    if let [(_, Part::Again)] = &cuts[..] {
        return second_look(out, options, found, follows, shared);
    }
    second_look_in_parts(out, &cuts, options, found, follows, small)
}

/// `second_look` at the parts of a text that start at `cuts`, each with whether it is read again, side by side. The names declared at the top of a
/// part may be read by the others, as those of a piece may. A part that is not a list of statements (the head of a function, its `}`) cannot be
/// read alone and stays as it is.
fn second_look_in_parts(out: String, cuts: &[(usize, Part)], options: &Options, found: Option<&mut Vec<Anchor>>, follows: bool, small: bool) -> String {
    let again = Options { identifiers: false, keep_top_level: true, ..*options };
    let end = |i: usize| cuts.get(i + 1).map_or(out.len(), |c| c.0);
    let wanted: Vec<usize> = (0..cuts.len()).filter(|&i| !matches!(cuts[i].1, Part::Fine | Part::Edge)).collect();
    let read = crate::par::map(wanted.len(), |k| {
        let i = wanted[k];
        let part = &out[cuts[i].0..end(i)];
        let mut places = found.is_some().then(Vec::new);
        // A name nothing in the part declares may be one of the function's own, so nothing is said of any.
        let outside = |inside: bool| crate::compress::Outside { inside, small, ..Default::default() };
        let next = match cuts[i].1 {
            Part::Function(before, after) => {
                let next = super::run_text(&[before, part, after].concat(), &again, places.as_mut(), Some(&outside(false)), false).ok()?;
                let next = next.strip_prefix(before)?.strip_suffix(after)?;
                // The places are of the text with what was put around it.
                let (lead, length) = (before.len() as u32, next.len() as u32);
                places.iter_mut().for_each(|p| p.retain(|a| a.out >= lead && a.out < lead + length && a.inp >= lead));
                places.iter_mut().flatten().for_each(|a| (a.out, a.inp) = (a.out - lead, a.inp - lead));
                next.to_string()
            }
            kind => {
                let more_follows = out.as_bytes().get(end(i)).map_or(follows, |&next| next != b'}');
                super::run_text(part, &again, places.as_mut(), Some(&outside(kind == Part::Inside)), more_follows).ok()?
            }
        };
        (next.len() <= part.len()).then_some((next, places))
    });
    if read.iter().all(Option::is_none) {
        return out;
    }
    let mut read = read.into_iter();
    let parts: Vec<Option<(String, Option<Vec<Anchor>>)>> = cuts.iter().map(|&(_, part)| if !matches!(part, Part::Fine | Part::Edge) { read.next().flatten() } else { None }).collect();
    let mut whole = String::with_capacity(out.len());
    let mut whole_places = Vec::new();
    for (i, part) in parts.into_iter().enumerate() {
        let (from, to) = (cuts[i].0, end(i));
        let start = whole.len() as u32;
        match part {
            Some((text, places)) => {
                whole.push_str(&text);
                whole_places.extend(places.into_iter().flatten().map(|a| Anchor { out: a.out + start, inp: a.inp + from as u32, ..a }));
            }
            None => {
                whole.push_str(&out[from..to]);
                if let Some(first) = found.as_deref() {
                    let inside = &first[first.partition_point(|a| (a.out as usize) < from)..first.partition_point(|a| (a.out as usize) < to)];
                    whole_places.extend(inside.iter().map(|a| Anchor { out: a.out - from as u32 + start, inp: a.out, in_len: a.out_len, ..*a }));
                }
            }
        }
    }
    if let Some(list) = found {
        super::compose_anchors(list, &mut whole_places);
        *list = whole_places;
    }
    whole
}

/// The least a build has to parse, in bytes, for pieces to be let go.
const LET_GO_BYTES: usize = 1 << 20;

/// Which of the pieces to parse are let go once their names are known (see `in_pieces`): the smaller ones, up to `share` percent of the text. They are the
/// last to be written, when most of the big ones are gone.
fn let_go(sizes: &[usize], share: usize, parsed: impl Fn(usize) -> bool) -> Vec<bool> {
    let mut out = vec![false; sizes.len()];
    let mut order: Vec<usize> = (0..sizes.len()).filter(|&i| parsed(i)).collect();
    let all: usize = order.iter().map(|&i| sizes[i]).sum();
    if all < LET_GO_BYTES && std::env::var_os("RATHKIT_DROP_TREES").is_none_or(|v| v != "always") {
        return out;
    }
    order.sort_by_key(|&i| sizes[i]);
    let mut left = all / 100 * share;
    for i in order {
        let Some(rest) = left.checked_sub(sizes[i]) else { break };
        left = rest;
        out[i] = true;
    }
    out
}

/// `ranges`: where the pieces are in `source`. `moved`: the text of those that functions were moved from or to. `trees`: the pieces that were parsed already.
#[allow(clippy::too_many_arguments)]
fn in_pieces(source: &str, layout: &Layout, ranges: &[std::ops::Range<usize>], options: &Options, mut anchors: Option<&mut Anchors>, moved: Option<&super::relocate::Moved>, trees: &[Mutex<Option<parser::Parsed>>]) -> Result<String, String> {
    let timing = std::env::var_os("RATHKIT_TIMING").is_some();
    let mut clock = std::time::Instant::now();
    let mut lap = |what: &str| {
        if timing {
            eprintln!("  minify {what}: {:.1} ms{}", clock.elapsed().as_secs_f64() * 1000.0, crate::par::memory_note());
            clock = std::time::Instant::now();
        }
    };
    // The wrapper's own names are not part of any piece, and nothing outside the wrapper is "the top level".
    let options = Options { keep_top_level: false, ..*options };
    let compact = options.whitespace || options.syntax;

    let text_of = |i: usize| moved.map_or(&source[ranges[i].clone()], |m| m.text(i, source, &ranges[i]));

    // What there is to do for each: a piece that functions were moved to is bigger than its range.
    let sizes: Vec<usize> = (0..ranges.len()).map(|i| moved.map_or(ranges[i].len(), |m| m.len_of(i, &ranges[i]))).collect();

    // 0. Pieces kept from the last build: the same text under the same options.
    let keep = KEEP_PIECES.load(Ordering::Relaxed) && anchors.is_none();
    let keys: Vec<PieceKey> = if keep { piece_keys(ranges, source.len(), &options, |i| super::relocate::Moved::parts_of(moved, i, source, &ranges[i])) } else { Vec::new() };
    let before: Vec<Option<std::sync::Arc<Kept>>> = if keep {
        let kept = KEPT.lock().expect("kept pieces");
        keys.iter().map(|k| kept.as_ref().and_then(|m| m.get(k).map(|(_, e)| e.clone()))).collect()
    } else {
        vec![None; ranges.len()]
    };

    // 1. Parse and analyze every piece that was not kept.
    let parse = |i: usize| analyze(text_of(i), &ranges[i], layout, &options, trees.get(i).and_then(|t| t.lock().expect("tree").take()));
    // All pieces of a big build at once are the most memory it takes: some are let go once their names are known, and parsed again when they are
    // written. More of them in a process that goes on building: that one still holds the text of the modules, and should take no more than another.
    let share = if keep { 30 } else { 10 };
    let lets_go = let_go(&sizes, share, |i| before[i].is_none());
    let noted: Vec<Mutex<Option<(Summary<'static>, Facts, Option<Prep>)>>> = ranges.iter().map(|_| Mutex::new(None)).collect();
    let analyzed: Vec<Result<Option<Unit>, String>> = par_map(&sizes, |i| before[i].is_none(), |i| {
        if before[i].is_some() {
            return Ok(None);
        }
        let unit = parse(i)?;
        if lets_go[i] {
            // What was found of its names is small, and stays.
            let summary = Summary::of(&unit, &unit.parsed.ast.names()).owned();
            *noted[i].lock().expect("summary") = Some((summary, unit.facts, unit.prep));
            return Ok(None);
        }
        Ok(Some(unit))
    });
    // Each piece is taken from here by who writes it, and dropped there: all of them together are most of the memory of a big build.
    let units: Vec<Mutex<Option<Unit>>> = analyzed.into_iter().map(|unit| unit.map(Mutex::new)).collect::<Result<_, _>>()?;
    lap("parse and analyze (pieces)");
    let groups: Vec<usize> = (0..ranges.len()).map(|i| layout.scope_at(&ranges[i])).collect();
    let names: Vec<Option<Names>> = par_map(&sizes, |i| before[i].is_none(), |i| units[i].lock().expect("unit").as_ref().map(|u| u.parsed.ast.names()));
    let fresh: Vec<Option<Summary>> = par_map(&sizes, |i| before[i].is_none(), |i| {
        let noted = noted[i].lock().expect("summary").as_mut().map(|(summary, _, _)| std::mem::take(summary));
        noted.or_else(|| units[i].lock().expect("unit").as_ref().zip(names[i].as_ref()).map(|(unit, names)| Summary::of(unit, names)))
    });
    let summaries: Vec<&Summary> = (0..ranges.len()).map(|i| fresh[i].as_ref().unwrap_or_else(|| &before[i].as_ref().expect("a piece is fresh or kept").summary)).collect();

    // 2. Name the top level of the bundle.
    let shared = if options.identifiers { Some(top_level(&summaries, &groups, layout, source)?) } else { None };
    lap("top level names");

    // What comes right after a piece: another piece, or text that is kept (which needs the statement ended, unless it closes a block).
    let follows: Vec<bool> = (0..ranges.len())
        .map(|i| match ranges.get(i + 1) {
            Some(next) if next.start == ranges[i].end => true,
            Some(next) => !source[ranges[i].end..next.start].trim_start().starts_with('}'),
            None => false,
        })
        .collect();

    // The top-level names of a piece that nothing else declares or reads: a constant among them that it reads once is written where it is
    // read, as one pass does (another piece would need the name).
    let private = || if options.syntax { private_names(&summaries, layout, source) } else { vec![Vec::new(); ranges.len()] };
    let settled = || if options.syntax { settled_names(&summaries, &groups, layout, source) } else { vec![Vec::new(); ranges.len()] };
    // Each looks at every name of every piece: of a big bundle that is a millisecond or more.
    let big = source.len() >= 1 << 20;
    let (private, settled): (Vec<Vec<&str>>, Vec<Vec<&str>>) = if big { crate::par::join(private, settled) } else { (private(), settled()) };

    // 3. Name everything inside the pieces and write them: all but those kept whose names came out the same.
    let avoid = shared.as_ref().filter(|_| keep).map_or(0, |top| avoid_digest(&top.avoid));
    let deps_at = |i: usize| shared.as_ref().map_or(0, |top| deps_of(summaries[i], &top.names[groups[i]], avoid, follows[i], &private[i], &settled[i]));
    let deps: Vec<u64> = if keep { par_map(&sizes, |_| big, deps_at) } else { Vec::new() };
    let reused: Vec<bool> = (0..ranges.len()).map(|i| keep && before[i].as_ref().is_some_and(|k| k.deps == deps[i])).collect();
    let written: Vec<Result<(std::sync::Arc<str>, Vec<Anchor>), String>> = par_map(&sizes, |i| !reused[i], |i| {
        if reused[i] {
            return Ok((before[i].as_ref().expect("reused").written.clone(), Vec::new()));
        }
        // One that was let go, or was kept and has other names now, is parsed here.
        let unit = match units[i].lock().expect("unit").take() {
            Some(unit) => unit,
            None => match noted[i].lock().expect("facts").take() {
                Some((_, facts, prep)) => {
                    let (parsed, gone) = parse_piece(text_of(i), &options, None)?;
                    Unit { source: text_of(i), group: groups[i], parsed, facts, prep, gone, unresolved: Vec::new() }
                }
                None => parse(i)?,
            },
        };
        let known = crate::compress::Outside { own: private[i].iter().map(|n| n.to_string()).collect(), settled: settled[i].iter().map(|n| n.to_string()).collect(), inside: false, small: false, naming: unit.prep.is_some() && shared.is_some() };
        let plan = options.syntax.then(|| crate::compress::plan(unit.source, &unit.parsed.ast, &unit.parsed.semantic, &unit.parsed.tokens, &[], options.legacy, Some(&known), &unit.gone, options.unnames_classes(), options.strict, options.identifiers, options.lacks()));
        crate::par::between();
        let tokens = &unit.parsed.tokens;
        let mut renames = Renames::new(tokens.len());
        if let (Some(prep), Some(top)) = (&unit.prep, &shared) {
            let called = plan.as_ref().map(|p| p.called.as_slice()).unwrap_or_default();
            let collapsed = plan.as_ref().map(|p| p.collapsed.as_slice()).unwrap_or_default();
            let collapsed_outer = plan.as_ref().map(|p| p.collapsed_outer.as_slice()).unwrap_or_default();
            unit.facts.plan_renames(&unit.parsed.ast, &unit.parsed.semantic, tokens, unit.source, prep, &top.avoid, Some(&top.names[unit.group]), called, collapsed, collapsed_outer, &mut renames);
        }
        plan_private_names(tokens, unit.source, &unit.parsed.semantic, &options, &mut renames);
        crate::par::between();
        let mut notes = second_round(&options).then(|| super::leftover::Notes::with_capacity(tokens.len()));
        let mut found = anchors.is_some().then(Vec::new);
        // One for each token: made here, where only the pieces being written have theirs.
        let mut asi = vec![false; tokens.len() + 1];
        for &i in &unit.parsed.asi {
            asi[i] = true;
        }
        asi[tokens.len()] = unit.parsed.eof_asi;
        let out = emit(unit.source, tokens, &renames, &asi, &unit.facts, &options, plan.as_ref(), found.as_mut(), follows[i], notes.as_mut());
        if let Some(notes) = &mut notes {
            notes.whole = super::leftover::seen_by_name(&unit.parsed.semantic);
            notes.old_null = options.old_null;
        }
        let group = unit.group;
        drop((plan, renames, asi));
        drop(unit);
        crate::par::between();
        let out = match notes {
            Some(notes) => {
                // The names of other pieces as they were written.
                let names = shared.as_ref().map(|top| &top.names[group]);
                let settled = settled[i].iter().map(|&n| names.and_then(|names| names.get(n)).map_or_else(|| n.to_string(), |new| new.clone())).collect();
                second_look_where_needed(out, &notes, &options, found.as_mut(), follows[i], Some(&crate::compress::Outside { own: Default::default(), settled, inside: false, small: false, naming: false }))
            }
            None => out,
        };
        // Where a token stood in the whole text; where it goes there is known when the pieces before have been written.
        for a in found.iter_mut().flatten() {
            let at = a.inp as usize;
            a.inp = moved.map_or(ranges[i].start + at, |m| m.old_offset(i, at, &ranges[i])) as u32;
        }
        Ok((out.into(), found.unwrap_or_default()))
    });
    let written: Vec<(std::sync::Arc<str>, Vec<Anchor>)> = written.into_iter().collect::<Result<_, _>>()?;
    lap("name and write (pieces)");
    if keep {
        // What this build has is what the next one starts from.
        let build = BUILD.load(Ordering::Relaxed) as u64;
        let entries = par_map(&sizes, |i| big && !reused[i], |i| match &before[i] {
            Some(k) if reused[i] => k.clone(),
            _ => std::sync::Arc::new(Kept { summary: summaries[i].owned(), deps: deps[i], written: written[i].0.clone() }),
        });
        let mut all = KEPT.lock().expect("kept pieces");
        let map = all.get_or_insert_with(HashMap::default);
        for (key, entry) in keys.iter().zip(entries) {
            map.insert(*key, (build, entry));
        }
        map.retain(|_, (used, _)| *used + 1 >= build);
        drop(all);
        REUSED_PIECES.fetch_add(reused.iter().filter(|r| **r).count(), Ordering::Relaxed);
        if timing {
            eprintln!("  minify pieces kept: {} of {}", reused.iter().filter(|r| **r).count(), ranges.len());
        }
    }

    // 4. Put the wrapper and the pieces together.
    let wrapper = |text: &str, tail: bool| -> String {
        if !compact {
            return text.to_string();
        }
        let mut squeezed = squeeze(text);
        if tail && squeezed.ends_with(';') {
            squeezed.pop();
        }
        squeezed
    };
    let mut out = String::with_capacity(source.len() / 2);
    out.push_str(&wrapper(&source[..layout.head], false));
    let mut at = layout.head;
    // The text kept as written, with the names it shares with the pieces written as they were named.
    let spliced = |from: usize, to: usize| -> String {
        let (Some(top), true) = (&shared, options.identifiers) else { return source[from..to].to_string() };
        let mut text = String::with_capacity(to - from);
        let mut at = from;
        let first = layout.names.partition_point(|n| n.0.start < from);
        for (range, scope, _) in layout.names[first..].iter().take_while(|n| n.0.end <= to) {
            let old = &source[range.clone()];
            text.push_str(&source[at..range.start]);
            text.push_str(top.names[*scope].get(old).map_or(old, String::as_str));
            at = range.end;
        }
        text.push_str(&source[at..to]);
        text
    };
    // True after a `var` declaration (a piece's last statement, or the closing of the bundler's own `var x = __cjs(...)`) that was
    // written with its `;`: when a `var` follows it, the two are one declaration and the `;` is a `,`.
    let mut open_var = false;
    let keep_text = |out: &mut String, from: usize, to: usize, open_var: &mut bool| {
        let mut text = wrapper(&spliced(from, to), false);
        if compact {
            if *open_var && text.starts_with("var ") && out.ends_with(';') {
                out.pop();
                out.push(',');
                text.drain(..4);
            }
            if let (Some(&last), Some(&first)) = (out.as_bytes().last(), text.as_bytes().first()) {
                if separator_needed(last, first, out, false) {
                    out.push(' ');
                }
            }
        }
        // Kept text that closes a function call and ends in `;` ends the statement `var x = __cjs(function () { ... });`.
        *open_var = compact && text.starts_with('}') && text.ends_with(");");
        out.push_str(&text);
    };
    for (i, (text, found)) in written.into_iter().enumerate() {
        let (mut text, mut found) = (&*text, found);
        let range = &ranges[i];
        if range.start > at {
            keep_text(&mut out, at, range.start, &mut open_var);
        }
        at = range.end;
        let mut dropped = 0u32;
        if compact && open_var && text.starts_with("var ") && out.ends_with(';') && summaries[i].first_var {
            out.pop();
            out.push(',');
            text = &text[4..];
            dropped = 4;
        }
        if compact {
            if let (Some(&last), Some(&first)) = (out.as_bytes().last(), text.as_bytes().first()) {
                if separator_needed(last, first, &out, false) {
                    out.push(' ');
                }
            }
        }
        if let Some(list) = anchors.as_deref_mut() {
            // The `var ` that went is no token of the output.
            let gone = found.partition_point(|a| a.out < dropped);
            found.drain(..gone);
            list.lists.push(((out.len() as u32).wrapping_sub(dropped), found));
        }
        out.push_str(text);
        open_var = compact && text.ends_with(';') && summaries[i].last_var;
    }
    let end = layout.tail.min(source.len());
    if at < end {
        keep_text(&mut out, at, end, &mut false);
    }
    let tail = wrapper(&source[end..], true);
    if compact {
        if let (Some(&last), Some(&first)) = (out.as_bytes().last(), tail.as_bytes().first()) {
            if separator_needed(last, first, &out, false) {
                out.push(' ');
            }
        }
    }
    out.push_str(&tail);
    drop(shared);
    // Only much text parsed and written leaves enough to give back for it to be worth the time. A rebuild that writes one piece again
    // would only have to ask for the same memory at the next edit. And only a source map is made after this: without one the text is written
    // to its file as it is, and giving memory back first is time the build waits for.
    if anchors.is_some() && (0..ranges.len()).filter(|&i| !reused[i]).map(|i| sizes[i]).sum::<usize>() >= 2 << 20 {
        release_free_memory();
    }
    Ok(out)
}

/// The pieces were parsed and written on threads of their own, and what those threads freed stays with them: the next stages (a source
/// map, the output) would grow the process by as much again. Gives it back, where the allocator keeps a heap for each thread.
fn release_free_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: `malloc_trim` takes a number and only returns free memory to the system.
        unsafe {
            malloc_trim(0);
        }
    }
}

/// What the pieces share.
struct TopLevel<'a> {
    /// The new name of every name declared at the top level of some piece, for the pieces of each group: what a piece of the
    /// bundle's own top level (group 0) sees is its group's names, and a piece in a function body sees its body's and then the bundle's.
    names: Vec<HashMap<&'a str, String>>,
    avoid: Avoid<'a>,
}

/// `list` holds declarations, most used first, and `names` the names they are given, shortest first. Among those that get names of one
/// length, the order is put back to declaration order (the index): every name keeps its length, so the text is no longer, and what stands
/// near in the source gets names that stand near in the alphabet, which compresses better.
fn in_declaration_order_by_length(list: &mut [usize], names: &[String]) {
    let mut start = 0;
    while start < list.len() {
        let length = names[start].len();
        let end = start + names[start..].iter().take_while(|n| n.len() == length).count();
        list[start..end].sort_unstable();
        start = end;
    }
}

/// `list` is as for `in_declaration_order_by_length`, before it. In a bundle of many small modules few of the uses are of a one-letter name (here
/// less than a quarter), whichever declarations get those. Which ones do matters little for the length, and what matters is that the names
/// go on in one module as in the last. So for those numbers of uses with the same power of two count as the same, and declaration order decides.
fn alike_where_few_uses_are_short(list: &mut [usize], names: &[String], uses: impl Fn(usize) -> u32) {
    let short = names.iter().take_while(|n| n.len() == 1).count();
    let sum = |list: &[usize]| list.iter().map(|&i| uses(i) as u64).sum::<u64>();
    if short < list.len() && sum(&list[..short]) * 4 < sum(list) {
        list.sort_unstable_by_key(|&i| (std::cmp::Reverse(uses(i).checked_ilog2()), i));
        // (Between two letters and three the length counts as before.)
        list[short..].sort_by_key(|&i| std::cmp::Reverse(uses(i)));
    }
}

/// The order in which the declarations of a body (`list`, by the names they have in the source) take the names `chosen`, when what a body before it
/// declares under the same name has one of those: the declaration takes that one. Two builds of one library in a bundle (React has two
/// of its renderer for the server) have many functions in common, which are then the same text in both, and compress to almost nothing.
/// No name gets longer: a declaration only changes places with another whose name is as long.
fn names_of_twins(list: &[&str], chosen: &[String], before: &[HashMap<&str, String>]) -> Vec<usize> {
    let at: HashMap<&str, usize> = chosen.iter().enumerate().map(|(i, name)| (name.as_str(), i)).collect();
    let mut order: Vec<Option<usize>> = vec![None; list.len()];
    let mut rest = Vec::new();
    for (k, name) in list.iter().enumerate() {
        // (The nearest body first.)
        let place = before.iter().rev().filter_map(|names| at.get(names.get(name)?.as_str()).copied()).find(|&i| chosen[i].len() == chosen[k].len() && order[i].is_none());
        match place {
            Some(i) => order[i] = Some(k),
            None => rest.push(k),
        }
    }
    // The others keep their order. As many of each length are left as there were, and `rest` is still by length.
    let mut rest = rest.into_iter();
    order.into_iter().map(|k| k.or_else(|| rest.next()).expect("one declaration for each name")).collect()
}

/// Chooses the names of the bundle's top level: the most used get the shortest, and names of one length follow declaration order.
/// The names of a function body (a group of pieces) and of the bundle are chosen together, so that none is given twice.
fn top_level<'a>(summaries: &[&'a Summary<'a>], piece_groups: &[usize], layout: &'a Layout, source: &'a str) -> Result<TopLevel<'a>, String> {
    struct Group<'a> {
        name: &'a str,
        scope: usize,
        uses: u32,
        fixed: bool,
    }
    let scopes = layout.bodies.len() + 1;
    let count = summaries.iter().map(|s| s.roots.len()).sum();
    let mut groups: Vec<Group> = Vec::with_capacity(count);
    let mut index: HashMap<(usize, &str), usize> = HashMap::with_capacity_and_hasher(count, Default::default());
    let parents = layout.parents();
    // The group a name means from a piece in `scope`: the body's own, else that of a body around it, else the bundle's.
    let lookup = |index: &HashMap<(usize, &str), usize>, mut scope: usize, name: &str| -> Option<usize> {
        loop {
            match index.get(&(scope, name)) {
                Some(&g) => return Some(g),
                None if scope == 0 => return None,
                None => scope = parents[scope],
            }
        }
    };
    let mut eval = false;
    for (summary, &group) in summaries.iter().zip(piece_groups) {
        eval |= summary.eval;
        for (name, uses, fixed) in &summary.roots {
            let name: &str = name.as_ref();
            let g = *index.entry((group, name)).or_insert_with(|| {
                groups.push(Group { name, scope: group, uses: 0, fixed: false });
                groups.len() - 1
            });
            groups[g].uses += uses;
            groups[g].fixed |= fixed;
        }
    }
    // `undefined` read in one piece is the global unless another declares it; the plan was made
    // without knowing, so leave it to one pass.
    if groups.iter().any(|g| g.name == "undefined") {
        return Err("a piece declares `undefined`".to_string());
    }
    // A name given to an anonymous function by an assignment in a piece other than the declaring one.
    for (summary, &group) in summaries.iter().zip(piece_groups) {
        for name in &summary.inferred_outer {
            if let Some(g) = lookup(&index, group, name.as_ref()) {
                groups[g].fixed = true;
            }
        }
    }
    // A direct `eval` anywhere can reach every top-level name.
    if eval {
        for g in &mut groups {
            g.fixed = true;
        }
    }
    let mut kept: HashSet<&str> = layout.reserved.iter().map(String::as_str).collect();
    // Names the kept text shares with the pieces take part like any other: a binding no piece declares is one more name of its scope.
    for (range, scope, declares) in &layout.names {
        let name = &source[range.clone()];
        match index.get(&(*scope, name)).copied() {
            Some(g) => groups[g].uses += 1,
            None if *declares => {
                groups.push(Group { name, scope: *scope, uses: 1, fixed: false });
                index.insert((*scope, name), groups.len() - 1);
            }
            // Not a name of any piece (a keyword, a global): it stays, and no new name is that.
            None => {
                kept.insert(name);
            }
        }
    }
    // The rest of the text that is kept as written names things as they are: whatever a piece declares under such a name stays, and no new name is that.
    for range in &layout.fixed {
        let mut at = range.start;
        let first = layout.names.partition_point(|n| n.0.start < range.start);
        for (named, _, _) in layout.names[first..].iter().take_while(|n| n.0.end <= range.end) {
            for word in words(&source[at..named.start]) {
                kept.insert(word);
            }
            at = named.end;
        }
        for word in words(&source[at..range.end]) {
            kept.insert(word);
        }
    }
    for g in &mut groups {
        if kept.contains(g.name) {
            g.fixed = true;
        }
    }
    let mut globals: HashSet<&str> = HashSet::default();
    for (summary, &group) in summaries.iter().zip(piece_groups) {
        for (name, count) in &summary.unresolved {
            let name: &str = name.as_ref();
            match lookup(&index, group, name) {
                Some(g) => groups[g].uses += count,
                None => {
                    globals.insert(name);
                }
            }
        }
        kept.extend(summary.kept.iter().map(|n| n.as_ref()));
    }
    let mut names: Vec<HashMap<&str, String>> = (0..scopes).map(|_| HashMap::default()).collect();
    let mut taken: HashSet<&str> = HashSet::default();
    let mut todo: Vec<Vec<usize>> = vec![Vec::new(); scopes];
    for (i, g) in groups.iter().enumerate() {
        if g.fixed {
            names[g.scope].insert(g.name, g.name.to_string());
            kept.insert(g.name);
            taken.insert(g.name);
        } else {
            todo[g.scope].push(i);
        }
    }
    // For each scope, the names from around it that are read in it or in a body inside it, and the scope each is declared in.
    let mut read_from: Vec<HashSet<(usize, &str)>> = vec![HashSet::default(); scopes];
    if scopes > 1 {
        for (summary, &group) in summaries.iter().zip(piece_groups) {
            for (name, _) in &summary.unresolved {
                let name: &str = name.as_ref();
                let Some(owner) = lookup(&index, group, name).map(|g| groups[g].scope) else { continue };
                let mut scope = group;
                while scope != owner {
                    read_from[scope].insert((owner, name));
                    scope = parents[scope];
                }
            }
        }
    }
    // The names no declaration gets, in one set. A new name is short, so only the short ones are in it.
    const SHORT: usize = 4;
    let short: HashSet<&str> = kept.iter().chain(&globals).chain(&taken).copied().filter(|n| n.len() <= SHORT).collect();
    let is_out = |name: &str| if name.len() <= SHORT { short.contains(name) } else { kept.contains(name) || globals.contains(name) || taken.contains(name) };
    // The bundle's own top level first, then each body (one that lies in another after it): a body may reuse a name from around it unless
    // one of its pieces reads that one.
    for scope in 0..scopes {
        let mut list = std::mem::take(&mut todo[scope]);
        list.sort_by_key(|&i| std::cmp::Reverse(groups[i].uses));
        let avoid: HashSet<String> = read_from[scope].iter().filter_map(|(owner, name)| names[*owner].get(name).cloned()).collect();
        // The top level leaves the shortest names to the locals of the functions (see `TOP_LEVEL_SKIP`).
        let mut next = if scope == 0 { super::TOP_LEVEL_SKIP } else { super::BODY_SKIP };
        // The names there are, shortest first; the most used declarations take the shortest.
        let chosen: Vec<String> = list
            .iter()
            .map(|_| loop {
                let candidate = name_at(next);
                next += 1;
                if is_reserved(&candidate) || is_out(&candidate) || avoid.contains(&candidate) {
                    continue;
                }
                break candidate;
            })
            .collect();
        if scope == 0 {
            alike_where_few_uses_are_short(&mut list, &chosen, |i| groups[i].uses);
        }
        in_declaration_order_by_length(&mut list, &chosen);
        if scope > 1 {
            let list_names: Vec<&str> = list.iter().map(|&i| groups[i].name).collect();
            let twins = names_of_twins(&list_names, &chosen, &names[1..scope]);
            list = twins.into_iter().map(|k| list[k]).collect();
        }
        names[scope].reserve(list.len());
        for (i, name) in list.into_iter().zip(chosen) {
            names[scope].insert(groups[i].name, name);
        }
    }
    // A piece in a body sees the names around it too, except those the body declares itself. Only what is read there is looked up.
    for scope in 1..scopes {
        for &(owner, name) in &read_from[scope] {
            if let Some(new) = names[owner].get(name).cloned() {
                names[scope].entry(name).or_insert(new);
            }
        }
    }
    Ok(TopLevel { names, avoid: Avoid { kept, globals } })
}

/// How much white space and comments a text starts with.
pub fn skip_blank(text: &str) -> usize {
    let mut at = 0;
    loop {
        let rest = &text[at..];
        let trimmed = rest.trim_start();
        at += rest.len() - trimmed.len();
        let comment = if trimmed.starts_with("//") {
            trimmed.find(['\n', '\r', '\u{2028}', '\u{2029}'])
        } else if trimmed.starts_with("/*") {
            trimmed.find("*/").map(|end| end + 2)
        } else {
            return at;
        };
        match comment {
            Some(end) => at += end,
            None => return text.len(),
        }
    }
}

/// Whether a text that is kept as written is safe to take white space and comments out of: no template literal, and no `/` that is not
/// a comment (which could be a regular expression).
pub fn plain_text(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'`' => return false,
            quote @ (b'"' | b'\'') => {
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
            }
            b'/' => return false,
            _ => i += 1,
        }
    }
    true
}

/// Where the words of a text are: names, keywords and numbers' letters outside strings and comments and not after a `.`.
pub fn word_spans(text: &str) -> Vec<std::ops::Range<usize>> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80;
    let mut after_dot = false;
    while i < bytes.len() {
        match bytes[i] {
            quote @ (b'"' | b'\'' | b'`') => {
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
                after_dot = false;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
            }
            b'.' => {
                after_dot = true;
                i += 1;
            }
            b if b.is_ascii_whitespace() => i += 1,
            b if is_word(b) => {
                let from = i;
                while i < bytes.len() && is_word(bytes[i]) {
                    i += 1;
                }
                if !after_dot && !bytes[from].is_ascii_digit() {
                    out.push(from..i);
                }
                after_dot = false;
            }
            _ => {
                after_dot = false;
                i += 1;
            }
        }
    }
    out
}

/// The words of a text kept as written: what could be a name, outside strings and comments.
fn words(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80;
    while i < bytes.len() {
        match bytes[i] {
            quote @ (b'"' | b'\'' | b'`') => {
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
            }
            b if is_word(b) => {
                let from = i;
                while i < bytes.len() && is_word(bytes[i]) {
                    i += 1;
                }
                if !bytes[from].is_ascii_digit() {
                    out.push(&text[from..i.min(bytes.len())]);
                }
            }
            _ => i += 1,
        }
    }
    out
}

/// The text with the white space that carries no meaning, and the comments, taken out. Strings are left as they are.
fn squeeze(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut gap = false;
    let mut i = 0;
    while i < bytes.len() {
        let ch = text[i..].chars().next().expect("a character");
        if ch.is_whitespace() {
            gap = true;
            i += ch.len_utf8();
            continue;
        }
        // A comment is a gap.
        if ch == '/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            gap = true;
            continue;
        }
        if ch == '/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            gap = true;
            continue;
        }
        if gap {
            if let Some(&last) = out.as_bytes().last() {
                let mut first = [0u8; 4];
                ch.encode_utf8(&mut first);
                if separator_needed(last, first[0], &out, false) {
                    out.push(' ');
                }
            }
            gap = false;
        }
        if matches!(ch, '"' | '\'' | '`') {
            let quote = bytes[i];
            let from = i;
            i += 1;
            while i < bytes.len() && bytes[i] != quote {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(bytes.len());
            out.push_str(&text[from..i]);
            continue;
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bundle-like text: each line is a top-level statement that ends there.
    const BUNDLE: &str = "\
var counter = 0;
function bump(by) { counter += by; return counter; }
var items = [];
function add(name, price) { var total = bump(price); items.push({ name, total }); return total; }
var helper = (a, b) => { const sum = a + b; return sum * sum; };
class Box { constructor(v) { this.v = v; } get() { return bump(this.v); } }
console.log(add(\"a\", 2), helper(1, 2), new Box(3).get(), items.length)
const after = typeof window === \"undefined\" ? helper : add;
console.log(after.name)
export { counter as total, bump };
";

    fn cuts(source: &str) -> Vec<usize> {
        source.match_indices('\n').map(|(i, _)| i + 1).collect()
    }

    /// What the first pass makes of `source`, what the parts that are worth it are made into, and what reading all of it again makes.
    fn looks(source: &str) -> [String; 3] {
        let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
        let mut notes = crate::minify::leftover::Notes::default();
        let mut found = Some(Vec::new());
        let first = crate::minify::run_noting(source, &options, found.as_mut(), &[], None, false, None, Some(&mut notes)).unwrap();
        let parts = second_look_where_needed(first.clone(), &notes, &options, found.as_mut(), false, None);
        // Every place that is said leads to a token of the source, in the order of the output.
        let found = found.unwrap();
        assert!(found.windows(2).all(|w| w[0].out < w[1].out), "{source}\n{parts}");
        assert!(found.iter().all(|a| (a.inp + a.in_len) as usize <= source.len() && (a.out + a.out_len) as usize <= parts.len()), "{source}\n{parts}");
        let whole = second_look(first.clone(), &options, None, false, None);
        [first, parts, whole]
    }

    /// More statements than are read again as one, none of which has anything to find.
    fn filler(name: &str) -> String {
        (0..400).map(|i| format!("{name}.push({name}.pop(), {name}[{i}], {name}.a{i});\n")).collect()
    }

    #[test]
    fn a_part_that_is_read_again_gives_what_all_of_the_text_gives() {
        let small = [
            "x = function (a) { const k = !0; const b = [k, a.b, 1]; return b }; y()",
            "x = (a, b) => { if (a) { const r = a.b; return { r } } throw new Error(b) }; y()",
            "x = { m(a) { try { a() } catch (e) {} }, get g() { return this.a }, 'b c'(d) { d(); const e = d.f; return { e } } }; y()",
            "class A { #p = 1; constructor(a) { const k = a.b; this.c = { k } } async m(e) { const r = await e(); return { r } } *g(e) { const r = yield e; return [r] } h() { this.#p++; return this.#p } } x(A)",
            "class B extends y(z) { constructor(...a) { super(...a); const k = this.b; this.c = [k] } m() { const r = super.m(); return { r } } static s(a) { return a; b() } } x(B)",
            "x = async (a) => { const r = await a; return { r } }; z = async a => { const r = await a.b; return [r] }; w = async function* (a) { const r = yield a; return [r] }",
            "x(function () { (function () { 'use strict'; const a = 1 << 2, b = 1 << 3; y(function () { return a | z }, b) }()) })",
            "switch (x) { case 1: y(); break; case 2: { const a = z; w(a) } default: y() }",
            "for (const a of x) if (a.b) { y(a); z(a) } else { do { w(a) } while (a.c); y() }",
            "x = `a${'b'}c${y}`; z = a => { 'use strict'; return a.b['c'] }",
        ];
        for source in small {
            let [first, parts, whole] = looks(source);
            assert_eq!(parts, whole, "{source}\n{first}");
        }
        // The same with so much around it that it is taken apart.
        for source in small {
            for long in [format!("{}{source};\n{}", filler("p"), filler("q")), format!("t(function (p, q) {{ {}{source};\n{} }});", filler("p"), filler("q"))] {
                let [first, parts, whole] = looks(&long);
                assert!(parts.len() <= first.len());
                let more = parts.len() as isize - whole.len() as isize;
                assert!(more <= 8, "{source}: {more} bytes more than all of it gives");
                parser::parse(&parts, parser::ParseOptions::new(true)).unwrap_or_else(|e| panic!("{source}\n{e:?}"));
            }
        }
    }

    #[test]
    fn what_has_nothing_to_find_is_not_read_again() {
        for source in ["function f(a) { return a.b ? a.c : a.d() } f(x); f(y);", "x.y = /a b/; for (const a of z) a.b(); class A { m() { return this.n } } w(A, A)", "var r = /^m(i|n)$/; function f(a) { return r.test(a) } f(x); f(y);"] {
            let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
            let mut notes = crate::minify::leftover::Notes::default();
            let first = crate::minify::run_noting(source, &options, None, &[], None, false, None, Some(&mut notes)).unwrap();
            assert!(leftover::parts(&first, &notes, true, true).is_none(), "{first}");
        }
    }

    fn compare(options: Options) {
        let source = BUNDLE;
        let layout = Layout { head: 0, tail: source.len(), cuts: cuts(source), reserved: Vec::new(), ..Layout::default() };
        // Cut after every second statement.
        let ranges: Vec<_> = layout.cuts.iter().step_by(2).copied().scan(0, |start, end| {
            let r = *start..end;
            *start = end;
            Some(r)
        }).collect();
        let mut ranges = ranges;
        let last = ranges.last().map_or(0, |r| r.end);
        if last < source.len() {
            ranges.push(last..source.len());
        }
        assert!(ranges.len() > 2);
        let barriers: Vec<u32> = ranges[1..].iter().map(|r| r.start as u32).collect();
        let whole = run(source, &options, None, &barriers, None, false, None).unwrap();
        let mut found = Anchors::default();
        let pieces = in_pieces(source, &layout, &ranges, &options, Some(&mut found), None, &[]).unwrap();
        let found: Vec<Anchor> = found.iter().collect();
        // A last `;` is kept between pieces and dropped at the very end of one pass.
        assert_eq!(pieces.trim_end_matches(';'), whole.trim_end_matches(';'));
        assert!(found.windows(2).all(|w| w[0].out <= w[1].out && w[0].inp <= w[1].inp), "anchors in order");
        for a in &found {
            let before = &source[a.inp as usize..(a.inp + a.in_len) as usize];
            let after = &pieces[a.out as usize..(a.out + a.out_len) as usize];
            assert!(before == after || after.contains(before) || (before.chars().all(char::is_alphanumeric) && after.chars().all(char::is_alphanumeric)) || options.syntax, "{before} -> {after}");
        }
    }

    #[test]
    fn a_bundle_of_twenty_kilobytes_is_cut_and_a_small_one_is_not() {
        // Lines of 1 KB, each a statement.
        let layout = |len: usize| Layout { head: 0, tail: len, cuts: (1..=len / 1024).map(|i| i * 1024).collect(), reserved: Vec::new(), ..Layout::default() };
        assert!(pieces(120 * 1024, &layout(120 * 1024)).len() > 1);
        assert!(pieces(30 * 1024, &layout(30 * 1024)).len() > 1);
        // Small pieces, or two threads would have all the work.
        assert!(pieces(20 * 1024, &layout(20 * 1024)).len() >= 4);
        assert!(pieces(12 * 1024, &layout(12 * 1024)).is_empty());
    }

    #[test]
    fn the_number_of_pieces_does_not_depend_on_the_number_of_cores() {
        // 3.2 MB of statements of 1 KB: `size / PIECES` is 100 KB, so about 32 pieces. Cutting by `threads * 4` gave 8 on two cores, 16 on four
        // (a hosted runner) and 64 on sixteen, and each count wrote a different text.
        let len = 3_200 * 1024;
        let layout = Layout { head: 0, tail: len, cuts: (1..=len / 1024).map(|i| i * 1024).collect(), reserved: Vec::new(), ..Layout::default() };
        let n = pieces(len, &layout).len();
        assert!((28..=36).contains(&n), "{n} pieces");
        assert_eq!(pieces(len, &layout), pieces(len, &layout));
    }

    #[test]
    fn a_huge_bundle_has_no_huge_pieces() {
        let len = 9 * 1024 * 1024;
        let layout = Layout { head: 0, tail: len, cuts: (1..=len / 1024).map(|i| i * 1024).collect(), reserved: Vec::new(), ..Layout::default() };
        assert!(pieces(len, &layout).iter().all(|p| p.len() <= MOST_PIECE_BYTES + 1024));
    }

    #[test]
    fn pieces_write_what_one_pass_writes() {
        compare(Options { whitespace: true, identifiers: true, syntax: false, keep_top_level: false, keep_names: None, legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false });
        compare(Options { whitespace: true, identifiers: true, syntax: true, keep_top_level: false, keep_names: Some(true), legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false });
        compare(Options { whitespace: false, identifiers: true, syntax: false, keep_top_level: false, keep_names: None, legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false });
        compare(Options { whitespace: true, identifiers: false, syntax: true, keep_top_level: false, keep_names: None, legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false });
    }

    #[test]
    fn a_constant_read_once_here_and_in_another_piece_stays_declared() {
        // `K` has one read in the piece that declares it (in `M`'s initializer) and one in the next piece. Written at its one local read and
        // dropped, it would leave the other read with no declaration.
        let options = Options { whitespace: true, identifiers: true, syntax: true, keep_top_level: false, keep_names: None, legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false };
        let source = "var K = 16, M = K | 2;\nfunction f(x) { return x & K }\nconsole.log(f(16), M);\n";
        let layout = Layout { head: 0, tail: source.len(), cuts: cuts(source), reserved: Vec::new(), ..Layout::default() };
        let c = cuts(source);
        let ranges = vec![0..c[0], c[0]..c[1], c[1]..source.len()];
        let out = in_pieces(source, &layout, &ranges, &options, None, None, &[]).unwrap();
        let parsed = parser::parse(&out, ParseOptions::new(true)).unwrap();
        let free: Vec<&str> = parsed.semantic.unresolved().iter().filter_map(|&n| match parsed.ast[n].kind { NodeKind::Ident(a) => Some(parsed.ast.atom(a)), _ => None }).collect();
        assert!(free.iter().all(|n| *n == "console"), "a name is read that nothing declares: {free:?}\n{out}");
        assert!(out.contains("=16"), "the constant is still declared: {out}");
    }

    #[test]
    fn a_constant_only_its_own_piece_reads_is_written_where_it_is_read() {
        let options = Options { whitespace: true, identifiers: true, syntax: true, keep_top_level: false, keep_names: None, legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false };
        // Two pieces: the first two statements, and the rest.
        let pieces = |source: &str| {
            let c = cuts(source);
            let layout = Layout { head: 0, tail: source.len(), cuts: c.clone(), reserved: Vec::new(), ..Layout::default() };
            in_pieces(source, &layout, &[0..c[1], c[1]..source.len()], &options, None, None, &[]).unwrap()
        };
        // Declared and read in one piece, like one pass does: the declaration goes.
        let alone = pieces("const limit = 42;\nfunction check(n) { return n > limit; }\nconsole.log(check(3));\n");
        assert!(alone.contains(">42") && !alone.contains("=42"), "{alone}");
        // Read by the other piece too: the declaration stays.
        let shared = pieces("const limit = 42;\nfunction check(n) { return n > limit; }\nconsole.log(check(3), limit);\n");
        assert!(!shared.contains(">42") && shared.contains("=42"), "{shared}");
        // Declared by the other piece as well: either may be read after the other ran.
        let twice = pieces("var limit = 42;\nfunction check(n) { return n > limit; }\nvar limit = 7;\nconsole.log(check(3));\n");
        assert!(!twice.contains(">42"), "{twice}");
    }

    #[test]
    fn a_name_read_in_another_piece_is_renamed_the_same_everywhere() {
        let options = Options { whitespace: true, identifiers: true, syntax: false, keep_top_level: false, keep_names: None, legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false };
        let source = "function helper(x) { return x + 1; }\nvar r = helper(2);\nconsole.log(r, helper(3));\n";
        let layout = Layout { head: 0, tail: source.len(), cuts: cuts(source), reserved: Vec::new(), ..Layout::default() };
        let c = cuts(source);
        let ranges = vec![0..c[0], c[0]..c[1], c[1]..source.len()];
        let out = in_pieces(source, &layout, &ranges, &options, None, None, &[]).unwrap();
        assert_eq!(out, "function r(e){return e+1}var i=r(2);console.log(i,r(3))");
    }

    #[test]
    fn a_function_named_by_an_assignment_in_another_piece_keeps_its_name() {
        let options = Options { whitespace: true, identifiers: true, syntax: false, keep_top_level: false, keep_names: Some(true), legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false };
        let source = "var loose, other;\nloose = function () { return 1; };\nother = () => loose();\nconsole.log(loose.name, other.name);\n";
        let c = cuts(source);
        let layout = Layout { head: 0, tail: source.len(), cuts: c.clone(), reserved: Vec::new(), ..Layout::default() };
        let ranges = vec![0..c[0], c[0]..c[1], c[1]..c[2], c[2]..source.len()];
        let out = in_pieces(source, &layout, &ranges, &options, None, None, &[]).unwrap();
        assert_eq!(out, run(source, &options, None, &[], None, false, None).unwrap());
        assert!(out.contains("loose=function") && out.contains("other=()=>loose()"), "{out}");
    }

    #[test]
    fn a_top_level_undefined_sends_the_bundle_to_one_pass() {
        let options = Options { whitespace: true, identifiers: true, syntax: true, keep_top_level: false, keep_names: None, legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false };
        let source = "var undefined = 5;\nconsole.log(undefined);\n";
        let c = cuts(source);
        let layout = Layout { head: 0, tail: source.len(), cuts: c.clone(), reserved: Vec::new(), ..Layout::default() };
        assert!(in_pieces(source, &layout, &[0..c[0], c[0]..source.len()], &options, None, None, &[]).is_err());
    }

    #[test]
    fn a_wrapper_is_written_around_the_pieces() {
        let options = Options { whitespace: true, identifiers: true, syntax: false, keep_top_level: true, keep_names: None, legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false };
        let source = "var Lib = (() => {\n\"use strict\";\nvar one = 1;\nvar two = one + 1;\nreturn { two };\n})();\n";
        let head = source.find("\"use").unwrap();
        let tail = source.find("})();").unwrap();
        let layout = Layout { head, tail, cuts: vec![head + 14, head + 27], reserved: vec!["Lib".to_string()], ..Layout::default() };
        let ranges = vec![head..head + 14, head + 14..head + 27, head + 27..tail];
        let out = in_pieces(source, &layout, &ranges, &options, None, None, &[]).unwrap();
        // The two `var` statements are cut apart and written as one declaration, as one pass would.
        assert_eq!(out, "var Lib=(()=>{\"use strict\";var r=1,i=r+1;return{two:i}})()");
    }

    #[test]
    fn a_piece_that_does_not_parse_alone_fails() {
        let options = Options { whitespace: true, identifiers: true, ..Options::default() };
        let source = "function f() {\n  return 1;\n}\n";
        let layout = Layout { head: 0, tail: source.len(), cuts: vec![15], reserved: Vec::new(), ..Layout::default() };
        assert!(in_pieces(source, &layout, &[0..15, 15..source.len()], &options, None, None, &[]).is_err());
    }

    /// The text of a CommonJS wrapper, laid out as the bundler does: the opening and closing are kept, the statements between are
    /// pieces of one body, and the names the kept text shares are marked.
    fn wrapped(source: &str) -> Layout {
        let open_at = source.find("var mod").unwrap();
        let body_at = source.find("var a").unwrap();
        let close_at = source.find("});").unwrap();
        let end = close_at + "});\n".len();
        let mut cuts = vec![0, open_at];
        let mut at = body_at;
        cuts.push(body_at);
        for line in source[body_at..close_at].split_inclusive('\n') {
            at += line.len();
            cuts.push(at);
        }
        cuts.push(end);
        cuts.extend(source[end..].match_indices('\n').map(|(i, _)| end + i + 1));
        let word = |text: &str, from: usize| from + source[from..].find(text).unwrap();
        let mut names = Vec::new();
        for (text, from, scope, declares) in [("mod", open_at, 0, true), ("__cjs", open_at, 0, false), ("exports", open_at, 1, true), ("module", open_at, 1, true)] {
            let start = word(text, from);
            names.push((start..start + text.len(), scope, declares));
        }
        names.sort_by_key(|n| n.0.start);
        cuts.dedup();
        Layout { head: 0, tail: source.len(), cuts, fixed: vec![open_at..body_at, close_at..end], bodies: vec![body_at..close_at], names, ..Layout::default() }
    }

    const WRAPPED: &str = "var go = 1;\nvar mod = __cjs(function (exports, module) {\nvar a = 1;\nfunction f(x) { return x + a + go; }\nexports.f = f;\n});\nconsole.log(go, mod, exports, f);\n";

    fn in_bundle_pieces(source: &str, layout: &Layout, options: &Options) -> String {
        // Pieces: the statement before the wrapper, each statement of the body, and the statements after it.
        let mut ranges = Vec::new();
        let mut start = layout.head;
        let mut points: Vec<usize> = layout.cuts.iter().copied().filter(|&c| c > 0 && c < source.len()).collect();
        points.push(source.len());
        for &cut in &points {
            if layout.fixed.iter().any(|f| f.start <= start && start < f.end) {
                start = cut.max(start);
                if layout.fixed.iter().any(|f| f.end == cut) {
                    continue;
                }
            }
            if cut > start {
                ranges.push(start..cut);
                start = cut;
            }
        }
        // A range that is inside kept text is no piece.
        ranges.retain(|r| !layout.fixed.iter().any(|f| f.start <= r.start && r.end <= f.end));
        in_pieces(source, layout, &ranges, options, None, None, &[]).unwrap()
    }

    #[test]
    fn a_body_is_written_between_text_that_is_kept() {
        let options = Options { whitespace: true, identifiers: true, syntax: false, keep_top_level: false, keep_names: None, legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false };
        let layout = wrapped(WRAPPED);
        let out = in_bundle_pieces(WRAPPED, &layout, &options);
        // The wrapper's own name and parameters are named with the rest (`exports` is `r` inside, where `module` is `i`); the body reuses
        // a name of the bundle it does not read (`mod` is `t` outside and `a` is `t` inside) but not one it reads (`go` is `e`).
        // Outside the function `exports` and `f` mean globals, and stay. The wrapper's `var` joins the declaration before it.
        assert_eq!(out, "var r=1,i=__cjs(function(g,v){var h=1;function m(e){return e+h+r}g.f=m});console.log(r,i,exports,f)");
    }

    #[test]
    fn the_var_chain_runs_through_the_wrapper_and_the_anchors_follow() {
        let options = Options { whitespace: true, identifiers: true, syntax: false, keep_top_level: false, keep_names: None, legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false };
        let source = "var go = 1;\nvar mod = __cjs(function (exports, module) {\nvar a = 1;\nfunction f(x) { return x + a + go; }\nexports.f = f;\n});\nvar after = mod;\nvar more = after + go;\nconsole.log(more, after);\n";
        let layout = wrapped(source);
        let mut found = Anchors::default();
        let mut ranges = Vec::new();
        let mut start = 0;
        for &cut in layout.cuts.iter().chain(std::iter::once(&source.len())) {
            if cut > start && !layout.fixed.iter().any(|f| f.start <= start && start < f.end) {
                ranges.push(start..cut);
            }
            start = start.max(cut);
        }
        ranges.retain(|r| !layout.fixed.iter().any(|f| f.start <= r.start && r.end <= f.end));
        let out = in_pieces(source, &layout, &ranges, &options, Some(&mut found), None, &[]).unwrap();
        let found: Vec<Anchor> = found.iter().collect();
        // One declaration from `go` to `more`, though the wrapper and several cuts are in it.
        assert_eq!(out, "var r=1,o=__cjs(function(g,v){var h=1;function m(e){return e+h+r}g.f=m}),i=o,a=i+r;console.log(a,i)");
        assert_eq!(out.matches("var ").count(), 2, "{out}");
        // Every anchor names text that is there, in order.
        assert!(found.windows(2).all(|w| w[0].out <= w[1].out && w[0].inp <= w[1].inp), "anchors in order");
        for a in &found {
            assert!((a.out + a.out_len) as usize <= out.len() && (a.inp + a.in_len) as usize <= source.len());
        }
        let r = found.iter().find(|a| &source[a.inp as usize..(a.inp + a.in_len) as usize] == "more" && a.out_len > 0).unwrap();
        assert_eq!(&out[r.out as usize..(r.out + r.out_len) as usize], "a", "{out}");
    }

    #[test]
    fn names_in_text_that_is_kept_stay_as_written() {
        // `a` is written in the kept text (a property name there, but nothing tells that from a binding), so what a piece declares as `a` keeps it,
        // while the wrapper's own name and parameters are still named with the rest.
        let options = Options { whitespace: true, identifiers: true, syntax: false, keep_top_level: false, keep_names: None, legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false };
        let source = "var mod = __cjs(function (exports, module) {\nvar a = 1;\nexports.a = a;\n}, { a: 1 });\n";
        let open_at = 0;
        let body_at = source.find("var a").unwrap();
        let close_at = source.find("}, {").unwrap();
        let end = source.len();
        let word = |text: &str| source.find(text).unwrap();
        let mut names = vec![(word("mod")..word("mod") + 3, 0, true), (word("exports")..word("exports") + 7, 1, true), (word("module")..word("module") + 6, 1, true)];
        names.sort_by_key(|n| n.0.start);
        let layout = Layout {
            head: 0,
            tail: end,
            cuts: vec![0, body_at, body_at + "var a = 1;\n".len(), close_at, end],
            fixed: vec![open_at..body_at, close_at..end],
            bodies: vec![body_at..close_at],
            names,
            ..Layout::default()
        };
        let ranges = vec![body_at..body_at + "var a = 1;\n".len(), body_at + "var a = 1;\n".len()..close_at];
        let out = in_pieces(source, &layout, &ranges, &options, None, None, &[]).unwrap();
        assert_eq!(out, "var r=__cjs(function(h,m){var a=1;h.a=a},{a:1});");
    }

    #[test]
    fn white_space_and_comments_go_but_strings_stay() {
        assert_eq!(squeeze("a  =  \"x  y\" ; /* c */ b // end\n+ 'p  q'"), "a=\"x  y\";b+'p  q'");
        assert_eq!(squeeze("var   a\n=\t1"), "var a=1");
        assert_eq!(squeeze("a /* c */ b"), "a b");
        assert_eq!(squeeze("x // c\ny"), "x y");
    }

    #[test]
    fn the_words_of_kept_text_are_the_names_outside_strings_and_comments() {
        let text = "var a = b.c + \"d e\"; /* f */ g(1, h2); // i\nj";
        assert_eq!(words(text), ["var", "a", "b", "c", "g", "h2", "j"]);
        let spans: Vec<&str> = word_spans(text).into_iter().map(|r| &text[r]).collect();
        // Not after a dot: `c` is a property.
        assert_eq!(spans, ["var", "a", "b", "g", "h2", "j"]);
    }

    #[test]
    fn kept_text_must_have_nothing_that_white_space_could_change() {
        assert!(plain_text("var ts = {}; ((module) => {\n\"use strict\"; // note\n/* c */"));
        assert!(!plain_text("x = `a ${b}`"));
        assert!(!plain_text("x = /ab+c/.test(y)"));
        assert!(!plain_text("x = a / b"));
    }

    #[test]
    fn a_declaration_takes_the_name_of_its_twin_in_a_body_before() {
        let name = |s: &str| s.to_string();
        let chosen = [name("a"), name("b"), name("aa"), name("ba"), name("ca")];
        let before = |pairs: &[(&'static str, &str)]| pairs.iter().map(|&(k, v)| (k, v.to_string())).collect::<HashMap<&str, String>>();
        let list = ["one", "two", "three", "four", "five"];
        // `five` had `aa`, which is as long as what it would get; `two` had one that is longer, and `four` one that is not there.
        assert_eq!(names_of_twins(&list, &chosen, &[before(&[("five", "aa"), ("two", "ba"), ("four", "zz")])]), [0, 1, 4, 2, 3]);
        // The nearest body counts, and of two that ask for one name the first gets it.
        assert_eq!(names_of_twins(&list, &chosen, &[before(&[("one", "a")]), before(&[("one", "b"), ("two", "b")])]), [1, 0, 2, 3, 4]);
        assert_eq!(names_of_twins(&list, &chosen, &[]), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn names_of_one_length_go_in_declaration_order() {
        // Most used first: declarations 5, 3 and 1 get the one-letter names, 4, 0 and 2 the two-letter ones.
        let mut list = vec![5, 3, 1, 4, 0, 2];
        let names: Vec<String> = ["e", "t", "n", "ee", "te", "ne"].map(String::from).to_vec();
        in_declaration_order_by_length(&mut list, &names);
        // Each keeps a name of the length it had, and within a length the earlier declaration takes the earlier name.
        assert_eq!(list, [1, 3, 5, 0, 2, 4]);
    }

    #[test]
    fn many_declarations_with_few_uses_each_take_the_short_names_in_order() {
        let names: Vec<String> = (0..20).map(|i| if i < 2 { "e".to_string() } else { "ee".to_string() }).collect();
        // The one used 9 times stays first; of those used 2 and 3 times the first declared is next.
        let uses = |i: usize| [2, 3, 2, 9, 3][i % 5] / if i > 4 && i % 5 == 3 { 4 } else { 1 };
        let by_uses = || {
            let mut list: Vec<usize> = (0..20).collect();
            list.sort_by_key(|&i| std::cmp::Reverse(uses(i)));
            list
        };
        let mut list = by_uses();
        assert_eq!(list[..2], [3, 1]);
        alike_where_few_uses_are_short(&mut list, &names, uses);
        assert_eq!(list[..2], [3, 0]);
        assert!(list[2..].is_sorted_by_key(|&i| std::cmp::Reverse(uses(i))));
        // Where the short names have most of the uses, they go to the most used.
        let much = |i: usize| if i == 3 || i == 1 { 40 + i as u32 } else { uses(i) };
        let mut list = by_uses();
        alike_where_few_uses_are_short(&mut list, &names, much);
        assert_eq!(list, by_uses());
    }
}
