//! A function declared in one piece of a bundle whose only reference in the bundle is one call in another piece is moved, as text, into the
//! piece of the call, in front of the top-level statement that holds the call. The pass of that piece then writes it at the call when that is
//! safe (as for any function called once in one text: `single_use_values`, with its check of what the names mean there); when it does not, only a
//! declaration has moved. Without this the two pieces could not see each other, and a bundle cut into pieces wrote such functions apart.
//!
//! Only for bundles whose pieces are all at the bundle's own top level (no CommonJS bodies, no text kept between statements), where a function
//! declaration hoists over the whole top level, so moving it keeps what it means.
//!
//! What a piece declares and refers to (`Scan`) depends on its text alone, so it is kept between builds of a watching process: a rebuild reads the
//! scans of the pieces that did not change, joins them (cheap), and only the pieces whose text the join changed are minified again.

use super::*;
use std::ops::Range;
use std::sync::{Arc, Mutex};

/// A top-level function that nothing in its own piece reads.
struct Decl {
    name: String,
    /// Its span in the piece's text.
    span: Range<usize>,
}

/// What the join needs to know of one piece.
pub(super) struct Scan {
    decls: Vec<Decl>,
    /// The identifiers nothing in the piece declares: the name, where the top-level statement that holds it starts, and whether it is the callee of a call
    /// (not `new`).
    refs: Vec<(String, usize, bool)>,
}

/// What is known of one piece while its text stays as it is: a round of moves asks for the scan, and the pass that writes the piece for the tree.
#[derive(Default)]
pub(super) struct Known {
    scan: Option<Arc<Scan>>,
    pub tree: Option<parser::Parsed>,
}

/// How a piece is read, here and to be written (`analyze`): the two share the tree.
pub(super) const PIECE: ParseOptions = ParseOptions::new(true).with_recorded_tokens().as_fragment();

fn scan(text: &str) -> Option<(Scan, parser::Parsed)> {
    let parsed = parser::parse(text, PIECE).ok()?;
    let (ast, sem) = (&parsed.ast, &parsed.semantic);
    let tree = crate::compress::walk(ast);
    let NodeKind::Program(list) = ast[ast.root].kind else { return None };
    let mut decls = Vec::new();
    for &s in ast.list(list) {
        let NodeKind::Function { name: Some(name), .. } = ast[s].kind else { continue };
        let Some(sym) = sem.symbol_of(name) else { continue };
        let symbol = sem.symbol(sym);
        if symbol.reads != 0 || symbol.writes != 0 || symbol.flags & (crate::semantic::symbol_flags::DYNAMIC | crate::semantic::symbol_flags::EXPORTED) != 0 {
            continue;
        }
        let (NodeKind::BindingIdent(atom) | NodeKind::Ident(atom)) = ast[name].kind else { continue };
        decls.push(Decl { name: ast.atom(atom).to_string(), span: ast[s].span.start as usize..ast[s].span.end as usize });
    }
    let mut refs = Vec::new();
    for &n in &tree.order {
        let NodeKind::Ident(atom) = ast[n].kind else { continue };
        if sem.symbol_of(n).is_some() {
            continue;
        }
        let call = tree.parent[n.index()].is_some_and(|p| matches!(ast[p].kind, NodeKind::Call { callee, .. } if callee == n) && !ast[p].has(flags::OPTIONAL));
        let mut at = n;
        while let Some(p) = tree.parent[at.index()] {
            if p == ast.root {
                break;
            }
            at = p;
        }
        refs.push((ast.atom(atom).to_string(), ast[at].span.start as usize, call));
    }
    let found = Scan { decls, refs };
    Some((found, parsed))
}

type Key = (usize, u64, u64);
type Scans = std::collections::HashMap<Key, (u64, Option<Arc<Scan>>)>;
static SCANS: Mutex<Option<Scans>> = Mutex::new(None);

/// The bundle with some functions moved, where its pieces are now, and how to find where a place of the new text stood in the old.
pub(super) struct Moved {
    pub text: String,
    pub ranges: Vec<Range<usize>>,
    pub layout: Layout,
    /// `(start in the new text, length, start in the old text)`, in order, for every part of the new text.
    map: Vec<(usize, usize, usize)>,
}

impl Moved {
    /// Where the byte `at` of the new text stood in the old one.
    pub fn old_offset(&self, at: usize) -> usize {
        let i = self.map.partition_point(|&(start, _, _)| start <= at);
        match i.checked_sub(1).map(|i| self.map[i]) {
            Some((start, len, old)) if at <= start + len => old + (at - start),
            _ => at,
        }
    }
}

impl Moved {
    /// `self` is the text after one round; `next` is a round made on that text. The result is the text of `next` with the places of the original
    /// text of `self`.
    pub fn then(self, next: Moved) -> Moved {
        let mut map: Vec<(usize, usize, usize)> = Vec::with_capacity(next.map.len());
        for &(start, len, old) in &next.map {
            let (mut at, mut left, mut out) = (old, len, start);
            while left > 0 {
                let i = self.map.partition_point(|&(s, _, _)| s <= at);
                match i.checked_sub(1).map(|i| self.map[i]) {
                    Some((s, l, o)) if at < s + l => {
                        let take = left.min(s + l - at);
                        map.push((out, take, o + (at - s)));
                        at += take;
                        out += take;
                        left -= take;
                    }
                    _ => {
                        map.push((out, left, at));
                        break;
                    }
                }
            }
        }
        Moved { text: next.text, ranges: next.ranges, layout: next.layout, map }
    }
}

enum Edit {
    Cut(usize),
    Put(Range<usize>),
}

/// `known` is what is known of each piece of `source`, and after a move of each piece of the text it gives.
#[allow(clippy::too_many_arguments)]
pub(super) fn relocate(source: &str, ranges: &[Range<usize>], layout: &Layout, keys: &[Key], keep: bool, build: u64, max_bytes: usize, known: &mut [Known]) -> Option<Moved> {
    if std::env::var("RATHKIT_RELOCATE").is_ok_and(|v| v == "off") || !layout.bodies.is_empty() || !layout.fixed.is_empty() || ranges.len() < 2 {
        return None;
    }
    // The scan of every piece: kept from the last build when its text is the same.
    let cached: Vec<Option<Option<Arc<Scan>>>> = if keep {
        let guard = SCANS.lock().expect("scans");
        keys.iter().map(|k| guard.as_ref().and_then(|m| m.get(k)).map(|(_, s)| s.clone())).collect()
    } else {
        vec![None; ranges.len()]
    };
    // One that was not touched since the last round is known.
    let wanted = |i: usize| cached[i].is_none() && known[i].scan.is_none();
    let fresh = super::fragments::par_map(ranges.len(), wanted, |i| if wanted(i) { scan(&source[ranges[i].clone()]) } else { None });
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
    let scans: Vec<Arc<Scan>> = scans.into_iter().collect::<Option<_>>()?;
    // Text outside the pieces may read a name (an export list).
    let mut outside = String::new();
    let mut at = 0;
    for r in ranges {
        outside.push_str(&source[at..r.start]);
        outside.push('\n');
        at = r.end;
    }
    outside.push_str(&source[at..]);
    // Per name: how often nothing declares it, and the last place (piece, statement start, whether a call) that does not.
    let mut counts: std::collections::HashMap<&str, (u32, usize, usize, bool)> = Default::default();
    for (i, scan) in scans.iter().enumerate() {
        for (name, start, call) in &scan.refs {
            let e = counts.entry(name.as_str()).or_insert((0, i, *start, *call));
            e.0 += 1;
            e.1 = i;
            e.2 = *start;
            e.3 = *call;
        }
    }
    // Per piece: what is cut (by offset in the piece) and what is put in (the span of the declaration in the whole text).
    let mut edits: Vec<Vec<(usize, Edit)>> = (0..ranges.len()).map(|_| Vec::new()).collect();
    let mut moved = 0usize;
    for (from, scan) in scans.iter().enumerate() {
        for d in &scan.decls {
            let Some(&(n, to, at, call)) = counts.get(d.name.as_str()) else { continue };
            if n != 1 || !call || to == from || word_in(&outside, &d.name) {
                continue;
            }
            if d.span.len() > max_bytes {
                continue;
            }
            if std::env::var_os("RATHKIT_RELOCATE_LOG").is_some() {
                eprintln!("relocate {} ({} bytes) piece {from} -> {to}", d.name, d.span.len());
            }
            edits[from].push((d.span.start, Edit::Cut(d.span.end)));
            edits[to].push((at, Edit::Put(d.span.start + ranges[from].start..d.span.end + ranges[from].start)));
            moved += 1;
        }
    }
    if moved == 0 {
        return None;
    }
    if std::env::var_os("RATHKIT_TIMING").is_some() {
        eprintln!("  relocate: {moved} functions");
    }
    let mut text = String::with_capacity(source.len() + moved);
    let mut new_ranges = Vec::with_capacity(ranges.len());
    let mut map: Vec<(usize, usize, usize)> = Vec::new();
    let mut push = |text: &mut String, part: &str, old: usize| {
        if !part.is_empty() {
            map.push((text.len(), part.len(), old));
            text.push_str(part);
        }
    };
    let mut at = 0;
    for (i, r) in ranges.iter().enumerate() {
        push(&mut text, &source[at..r.start], at);
        let piece_start = text.len();
        // In order of offset in the piece; at one offset what is put in comes before what is cut.
        edits[i].sort_by_key(|(a, e)| (*a, matches!(e, Edit::Cut(_)) as u8));
        let mut pos = 0;
        for (a, edit) in &edits[i] {
            if *a < pos {
                return None;
            }
            push(&mut text, &source[r.start + pos..r.start + a], r.start + pos);
            match edit {
                Edit::Cut(end) => pos = *end,
                Edit::Put(whole) => {
                    push(&mut text, &source[whole.clone()], whole.start);
                    push(&mut text, "\n", whole.end);
                    pos = *a;
                }
            }
        }
        push(&mut text, &source[r.start + pos..r.end], r.start + pos);
        new_ranges.push(piece_start..text.len());
        at = r.end;
    }
    push(&mut text, &source[at..], at);
    for (known, _) in known.iter_mut().zip(&edits).filter(|(_, edits)| !edits.is_empty()) {
        *known = Known::default();
    }
    let tail = (layout.tail + text.len()).saturating_sub(source.len());
    Some(Moved { layout: Layout { tail, ..layout.clone() }, text, ranges: new_ranges, map })
}

fn word_in(text: &str, word: &str) -> bool {
    let bytes = text.as_bytes();
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80;
    let mut from = 0;
    while let Some(i) = text[from..].find(word) {
        let (s, e) = (from + i, from + i + word.len());
        if (s == 0 || !ident(bytes[s - 1])) && (e >= bytes.len() || !ident(bytes[e])) {
            return true;
        }
        from = s + 1;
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
        let moved = relocate(&source, &ranges, &layout, &[], false, 0, usize::MAX, &mut known).expect("a function is moved");
        assert!(moved.text[moved.ranges[1].clone()].contains("function moved"), "{}", moved.text);
        // The two pieces of the move are to be read again; the other is as it was.
        assert_eq!(known.iter().map(|k| k.tree.is_some()).collect::<Vec<_>>(), [false, false, true]);
        assert!(known.iter().all(|k| k.tree.is_some() == k.scan.is_some()));
        // The next round moves nothing, and leaves a tree of each piece that is the one of its text.
        assert!(relocate(&moved.text, &moved.ranges, &moved.layout, &[], false, 0, usize::MAX, &mut known).is_none());
        for (known, range) in known.iter().zip(&moved.ranges) {
            let (tree, fresh) = (known.tree.as_ref().expect("a tree"), parser::parse(&moved.text[range.clone()], PIECE).expect("parses"));
            let spans = |p: &parser::Parsed| p.tokens.iter().map(|t| (t.start, t.end)).collect::<Vec<_>>();
            assert_eq!(spans(tree), spans(&fresh));
        }
    }
}
