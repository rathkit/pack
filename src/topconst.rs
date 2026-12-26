//! Constants of the top level of a module, written as the value they have where they are read.
//!
//! `var nullTag = '[object Null]'` in one module and `tag === nullTag` in a function of the same module, or in another module that
//! imports it: the output keeps the name, its declaration and the read, where the value read in place is shorter. The minifier does this for
//! the constants of one text that it can see all the reads of; a bundle is minified in pieces that see only their own reads, so the
//! bundle-wide table is made here, from the modules, before they are written. Nothing is cut here: the bundler writes the value in place
//! of a read, and the declaration goes when nothing reads the name any more (the minifier leaves out a name that one piece declares and
//! no other reads).
//!
//! A constant is a top-level `var`, `let` or `const` of an ES module that is written once, by a declaration whose value is a number (or
//! arithmetic on numbers and earlier constants), a string, `true`, `false` or `null`, and that does not leave the bundle. The text of the value is written for each read, when that is
//! not longer than the name and the declaration (see `worth`).
//!
//! What makes a read unsafe is that it may run before the declaration does. `var` and function declarations are hoisted: a function
//! that is called before `var limit = 42` has run reads `undefined`, and the output must do the same. So a read in a function declaration is
//! written as the value only when nothing before the declaration can reach the function (`Reach`): nothing that runs before it refers to
//! the function, or to anything whose code does, and the module is not in a cycle of imports (a module of the cycle may run first). A read
//! anywhere else must be after the declaration in the text.

use crate::ast::{Ast, NodeId, NodeKind, UnaryOp, flags};
use crate::graph::{Edge, Graph, ModuleId, ModuleKind};
use crate::link::{Binding, Linked};
use crate::module::RequestKind;
use crate::semantic::{ScopeId, Semantic, SymbolId, SymbolKind, scope_flags, symbol_flags};
use crate::define::Const;
use crate::fxhash::{FastMap as HashMap, FastSet as HashSet};

/// The text to write for a read, by module and the symbol that is read (the constant itself, or what an import of it binds).
#[derive(Debug, Default)]
pub struct TopConsts {
    pub values: HashMap<(ModuleId, SymbolId), String>,
    /// The declarators (by module) of constants that every read is written as the value of: they are not written.
    pub dropped: HashSet<(ModuleId, NodeId)>,
    /// The expressions (by module) that join strings of constants, by the one string they make: written as it where the constant is declared.
    pub joined: HashMap<(ModuleId, NodeId), String>,
}

impl TopConsts {
    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && self.joined.is_empty()
    }
}

/// A constant of one module.
struct Candidate {
    symbol: SymbolId,
    /// The value as the module writes it.
    text: String,
    /// The value, when it is a number.
    number: Option<f64>,
    /// The reads in the module itself.
    reads: u32,
    /// Its declarator.
    declarator: NodeId,
    /// For a value made by joining strings: the expression that does, which is written as the joined string where the constant stays.
    joined: Option<NodeId>,
    /// Other modules may read it by name: its value is not written where it is read for this module only.
    shared: bool,
}

/// One declarator, function, class or other statement of the top level, in text order.
#[derive(Default)]
struct Unit {
    /// The top-level names the unit declares (and, for `X.prototype.m = function () {}`, the name `X` the function belongs to).
    declares: Vec<SymbolId>,
    /// The top-level names its code refers to that run when the unit does.
    active: Vec<SymbolId>,
    /// The top-level names referred to by code that only runs when called: function bodies and methods.
    dormant: Vec<SymbolId>,
    /// A function declaration: it is hoisted, so it can run before the text before it has.
    function: bool,
    /// The name of that function.
    name: Option<SymbolId>,
    /// An `await` runs with the unit: other code runs while it waits.
    awaits: bool,
    /// The constant this unit declares, an index into the module's candidates.
    candidate: Option<usize>,
}

struct Scan<'a> {
    ast: &'a Ast,
    sem: &'a Semantic,
    root: ScopeId,
    unit: Unit,
    /// Reads of candidates: the candidate, the identifier, and the unit it is in (filled in by the caller).
    hits: Vec<(usize, NodeId)>,
    by_symbol: &'a HashMap<SymbolId, usize>,
}

impl Scan<'_> {
    /// `dormant`: the code only runs when called. `storage`: a function (or class) here is a value that is stored, not one that is called
    /// where it stands (`var f = function () {}` and `{ m() {} }` against `run(function () {})`).
    fn visit(&mut self, n: NodeId, dormant: bool, storage: bool) {
        let (ast, sem) = (self.ast, self.sem);
        match ast[n].kind {
            NodeKind::Ident(_) => {
                if let Some(sym) = sem.symbol_of(n) {
                    if sem.symbol(sym).scope == self.root {
                        if dormant {
                            self.unit.dormant.push(sym);
                        } else {
                            self.unit.active.push(sym);
                        }
                        if let Some(&c) = self.by_symbol.get(&sym) {
                            self.hits.push((c, n));
                        }
                    }
                }
            }
            NodeKind::Function { params, body, .. } => {
                let inside = dormant || storage;
                for &p in ast.list(params) {
                    self.visit(p, inside, false);
                }
                self.visit(body, inside, false);
            }
            NodeKind::Class { superclass, members, .. } => {
                if let Some(s) = superclass {
                    self.visit(s, dormant, false);
                }
                let stored = dormant || storage;
                for &m in ast.list(members) {
                    match ast[m].kind {
                        NodeKind::ClassMethod { key, value, .. } => {
                            if ast[m].has(flags::COMPUTED) {
                                self.visit(key, dormant, false);
                            }
                            self.visit(value, dormant, stored);
                        }
                        NodeKind::ClassField { key, value } => {
                            if ast[m].has(flags::COMPUTED) {
                                self.visit(key, dormant, false);
                            }
                            if let Some(v) = value {
                                // An instance field runs when an instance is made; a static one when the class is.
                                self.visit(v, dormant || (stored && !ast[m].has(flags::STATIC)), false);
                            }
                        }
                        _ => self.visit(m, dormant, false),
                    }
                }
            }
            NodeKind::Object(list) | NodeKind::Array(list) => {
                for &e in ast.list(list) {
                    match ast[e].kind {
                        NodeKind::Property { key, value, .. } => {
                            if ast[e].has(flags::COMPUTED) {
                                self.visit(key, dormant, false);
                            }
                            self.visit(value, dormant, storage);
                        }
                        _ => self.visit(e, dormant, storage),
                    }
                }
            }
            NodeKind::Await(inner) => {
                if !dormant {
                    self.unit.awaits = true;
                }
                self.visit(inner, dormant, false);
            }
            _ => ast.for_each_child(n, |c| self.visit(c, dormant, false)),
        }
    }
}

/// The symbols a binding pattern declares.
fn binding_symbols(ast: &Ast, sem: &Semantic, n: NodeId, out: &mut Vec<SymbolId>) {
    if matches!(ast[n].kind, NodeKind::BindingIdent(_)) {
        if let Some(s) = sem.symbol_of(n) {
            out.push(s);
        }
        return;
    }
    ast.for_each_child(n, |c| binding_symbols(ast, sem, c, out));
}

/// The root of `a.b.c`: the name `a` when it is a name of the top level.
fn root_name(ast: &Ast, sem: &Semantic, root: ScopeId, mut n: NodeId) -> Option<SymbolId> {
    loop {
        match ast[n].kind {
            NodeKind::Member { object, .. } => n = object,
            NodeKind::Ident(_) => return sem.symbol_of(n).filter(|&s| sem.symbol(s).scope == root),
            _ => return None,
        }
    }
}

/// The value of a literal that is one token, as the module writes it.
fn literal(ast: &Ast, source: &str, n: NodeId) -> Option<String> {
    if ast[n].has(flags::PARENTHESIZED) || !matches!(ast[n].kind, NodeKind::Num(_) | NodeKind::Str(_) | NodeKind::Bool(_) | NodeKind::Null) {
        return None;
    }
    let (start, end) = (ast[n].span.start as usize, ast[n].span.end as usize);
    let text = source.get(start..end)?;
    // A string is written between quotes, and the scan of the text for a line break is not worth one that does.
    (!text.is_empty() && !text.contains('\n')).then(|| text.to_string())
}

/// Arithmetic that has one value (`1 << 4`, `-1`, `0 / 0`), as that value is written, and the value when it is a number. Names of earlier
/// number constants may be in it (`MAX - 1`): one is declared before this value and written once, so it is the same wherever this is read.
/// A fraction can be long and is left alone.
fn folded(ast: &Ast, sem: &Semantic, n: NodeId, candidates: &[Candidate], by_symbol: &HashMap<SymbolId, usize>) -> Option<(String, Option<f64>)> {
    fn number(ast: &Ast, sem: &Semantic, n: NodeId, start: u32, candidates: &[Candidate], by_symbol: &HashMap<SymbolId, usize>, depth: u8) -> Option<f64> {
        let inner = |n: NodeId| if depth < 20 { number(ast, sem, n, start, candidates, by_symbol, depth + 1) } else { None };
        match ast[n].kind {
            NodeKind::Num(v) => Some(v.get()),
            NodeKind::Ident(_) => {
                let c = candidates.get(*by_symbol.get(&sem.symbol_of(n)?)?)?;
                c.number.filter(|_| ast[c.declarator].span.end <= start)
            }
            NodeKind::Unary { op: UnaryOp::Neg, arg } => inner(arg).map(|v| -v),
            NodeKind::Unary { op: UnaryOp::BitNot, arg } => inner(arg).map(|v| !crate::define::to_int32(v) as f64),
            NodeKind::Binary { op, left, right } => match crate::define::arithmetic(op, &Const::Num(inner(left)?), &Const::Num(inner(right)?))? {
                Const::Num(v) => Some(v),
                _ => None,
            },
            _ => None,
        }
    }
    if !matches!(ast[n].kind, NodeKind::Binary { .. } | NodeKind::Unary { .. }) {
        return None;
    }
    if let Some(v) = number(ast, sem, n, ast[n].span.start, candidates, by_symbol, 0) {
        // (In parentheses what is an operation: it may be read beside another. The minifier leaves them out where they mean nothing.)
        let text = if v.is_nan() {
            "(0 / 0)".to_string()
        } else if v.is_infinite() {
            if v > 0.0 { "(1 / 0)" } else { "(-1 / 0)" }.to_string()
        } else if v.fract() != 0.0 || v.abs() >= 1e15 || (v == 0.0 && v.is_sign_negative()) {
            return None;
        } else if v < 0.0 {
            format!("({v})")
        } else {
            format!("{v}")
        };
        return Some((text, Some(v)));
    }
    match crate::define::Defines::default().fold(ast, sem, n)? {
        Const::Bool(v) => Some((v.to_string(), None)),
        _ => None,
    }
}

/// How long a value is where it is written: `true` as `!0`, and an operation without the parentheses and spaces.
fn length(text: &str) -> usize {
    match text {
        "true" | "false" => 2,
        "(0 / 0)" | "(1 / 0)" => 3,
        "(-1 / 0)" => 4,
        _ if text.starts_with('(') => text.len() - 2,
        _ => text.len(),
    }
}

/// Strings and names of earlier string constants joined with `+` (`'[' + astral + ']'`), as the one string they make. Every piece has the
/// same quote, so the text between the quotes is joined as it stands. Only names declared before this value (their declarator ends before it
/// starts) and written once are used: the value is the same wherever it is read.
fn joined_strings(ast: &Ast, sem: &Semantic, source: &str, n: NodeId, candidates: &[Candidate], by_symbol: &HashMap<SymbolId, usize>) -> Option<String> {
    fn pieces(ast: &Ast, sem: &Semantic, source: &str, n: NodeId, start: u32, candidates: &[Candidate], by_symbol: &HashMap<SymbolId, usize>, out: &mut Vec<String>) -> Option<()> {
        match ast[n].kind {
            NodeKind::Binary { op: crate::ast::BinOp::Add, left, right } => {
                pieces(ast, sem, source, left, start, candidates, by_symbol, out)?;
                pieces(ast, sem, source, right, start, candidates, by_symbol, out)
            }
            NodeKind::Str(_) => {
                out.push(literal(ast, source, n)?);
                Some(())
            }
            NodeKind::Ident(_) if !ast[n].has(flags::PARENTHESIZED) => {
                let c = candidates.get(*by_symbol.get(&sem.symbol_of(n)?)?)?;
                let text = c.text.as_str();
                // A string constant (not a number or a boolean), whose declaration comes first.
                (text.starts_with('"') || text.starts_with('\'')).then_some(())?;
                (ast[c.declarator].span.end <= start).then_some(())?;
                // Written here only if this is the one place it is read, and nothing else can read it.
                (c.reads <= 1 && !c.shared).then_some(())?;
                out.push(c.text.clone());
                Some(())
            }
            _ => None,
        }
    }
    if !matches!(ast[n].kind, NodeKind::Binary { op: crate::ast::BinOp::Add, .. }) {
        return None;
    }
    let mut parts = Vec::new();
    pieces(ast, sem, source, n, ast[n].span.start, candidates, by_symbol, &mut parts)?;
    let quote = parts.first()?.chars().next()?;
    let mut text = String::from(quote);
    for part in &parts {
        (part.len() >= 2 && part.starts_with(quote) && part.ends_with(quote)).then_some(())?;
        text.push_str(&part[1..part.len() - 1]);
    }
    text.push(quote);
    Some(text)
}

/// What a module's constants are, and which of them every read of is safe to write as the value.
fn module_constants(module: &crate::graph::Module, shake: &crate::shake::ModuleShake, leaves: &HashSet<(ModuleId, SymbolId)>, blocked: &HashSet<(ModuleId, SymbolId)>, cyclic: bool) -> Vec<Candidate> {
    let Some(parsed) = module.parsed.as_ref() else { return Vec::new() };
    let (ast, sem) = (&parsed.ast, &parsed.semantic);
    let root = sem.root_scope();
    if sem.scope(root).flags & scope_flags::HAS_EVAL != 0 {
        return Vec::new();
    }
    let NodeKind::Program(body) = ast[ast.root].kind else { return Vec::new() };
    let dead = crate::paramconst::dead_statements(shake);
    // Writes in statements that tree shaking removes are not in the bundle: `export let on = false` with a function that sets it, which
    // nothing calls, is a constant.
    let mut removed_writes: HashMap<SymbolId, u32> = HashMap::default();
    let mut inside: Vec<NodeId> = dead.iter().copied().collect();
    while let Some(n) = inside.pop() {
        if matches!(ast[n].kind, NodeKind::Ident(_)) && ast[n].has(flags::ASSIGNED) {
            if let Some(sym) = sem.symbol_of(n) {
                *removed_writes.entry(sym).or_default() += 1;
            }
        }
        ast.for_each_child(n, |child| inside.push(child));
    }
    // The constants.
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut by_symbol: HashMap<SymbolId, usize> = HashMap::default();
    for &stmt in ast.list(body) {
        if dead.contains(&stmt) {
            continue;
        }
        let decl = match ast[stmt].kind {
            NodeKind::ExportNamed(export) => ast.export(export).decl.unwrap_or(stmt),
            _ => stmt,
        };
        let NodeKind::VarDecl { decls, .. } = ast[decl].kind else { continue };
        for &d in ast.list(decls) {
            let NodeKind::VarDeclarator { target, init: Some(init) } = ast[d].kind else { continue };
            if !matches!(ast[target].kind, NodeKind::BindingIdent(_)) {
                continue;
            }
            let Some(sym) = sem.symbol_of(target) else { continue };
            let symbol = sem.symbol(sym);
            if symbol.scope != root || !matches!(symbol.kind, SymbolKind::Var | SymbolKind::Let | SymbolKind::Const) || symbol.writes - removed_writes.get(&sym).copied().unwrap_or(0) != 1 || symbol.flags & symbol_flags::DYNAMIC != 0 || leaves.contains(&(module.id, sym)) || blocked.contains(&(module.id, sym)) {
                continue;
            }
            let written = literal(ast, &module.source, init).map(|text| (text, if let NodeKind::Num(v) = ast[init].kind { Some(v.get()) } else { None }));
            let (single, number) = written.or_else(|| folded(ast, sem, init, &candidates, &by_symbol)).unzip();
            let number = number.flatten();
            let joined = if single.is_none() { joined_strings(ast, sem, &module.source, init, &candidates, &by_symbol) } else { None };
            let is_joined = joined.is_some();
            let Some(text) = single.or(joined) else { continue };
            by_symbol.insert(sym, candidates.len());
            candidates.push(Candidate { symbol: sym, text, number, reads: symbol.reads, declarator: d, joined: is_joined.then_some(init), shared: matches!(ast[stmt].kind, NodeKind::ExportNamed(_)) || symbol.flags & symbol_flags::EXPORTED != 0 });
        }
    }
    if candidates.is_empty() {
        return candidates;
    }
    // The units of the top level, in text order, with what each refers to.
    let mut units: Vec<Unit> = Vec::new();
    let mut hits: Vec<(usize, NodeId, usize)> = Vec::new();
    for &stmt in ast.list(body) {
        if dead.contains(&stmt) {
            continue;
        }
        let stmt = match ast[stmt].kind {
            NodeKind::ExportNamed(export) => ast.export(export).decl.unwrap_or(stmt),
            NodeKind::ExportDefault(inner) => inner,
            _ => stmt,
        };
        let mut scan = |unit: Unit, at: usize, f: &dyn Fn(&mut Scan)| -> Unit {
            let mut s = Scan { ast, sem, root, unit, hits: Vec::new(), by_symbol: &by_symbol };
            f(&mut s);
            hits.extend(s.hits.iter().map(|&(c, n)| (c, n, at)));
            s.unit
        };
        match ast[stmt].kind {
            NodeKind::VarDecl { decls, .. } => {
                for &d in ast.list(decls) {
                    let mut unit = Unit::default();
                    if let NodeKind::VarDeclarator { target, init } = ast[d].kind {
                        binding_symbols(ast, sem, target, &mut unit.declares);
                        if let Some(sym) = sem.symbol_of(target) {
                            unit.candidate = by_symbol.get(&sym).copied().filter(|&c| matches!(ast[target].kind, NodeKind::BindingIdent(_)) && candidates[c].symbol == sym);
                        }
                        let unit = scan(unit, units.len(), &|s| {
                            if !matches!(ast[target].kind, NodeKind::BindingIdent(_)) {
                                s.visit(target, false, false);
                            }
                            if let Some(i) = init {
                                s.visit(i, false, true);
                            }
                        });
                        units.push(unit);
                    }
                }
            }
            NodeKind::Function { name, .. } if ast[stmt].has(flags::DECL) => {
                let mut unit = Unit { function: true, ..Unit::default() };
                unit.name = name.and_then(|n| sem.symbol_of(n));
                unit.declares.extend(unit.name);
                let unit = scan(unit, units.len(), &|s| s.visit(stmt, true, false));
                units.push(unit);
            }
            NodeKind::Class { name, .. } if ast[stmt].has(flags::DECL) => {
                let mut unit = Unit::default();
                unit.declares.extend(name.and_then(|n| sem.symbol_of(n)));
                let unit = scan(unit, units.len(), &|s| s.visit(stmt, false, true));
                units.push(unit);
            }
            NodeKind::ExprStmt(e) => {
                let mut unit = Unit::default();
                // `X.prototype.m = function () {}`: the function is a part of `X`, run when something of `X` is used.
                let stored = match ast[e].kind {
                    NodeKind::Assign { op: crate::ast::AssignOp::Assign, target, value } if matches!(ast[value].kind, NodeKind::Function { .. } | NodeKind::Class { .. }) => root_name(ast, sem, root, target).map(|r| (r, target, value)),
                    _ => None,
                };
                let unit = match stored {
                    Some((owner, target, value)) => {
                        unit.declares.push(owner);
                        scan(unit, units.len(), &|s| {
                            s.visit(target, false, false);
                            s.visit(value, false, true);
                        })
                    }
                    None => scan(unit, units.len(), &|s| s.visit(stmt, false, false)),
                };
                units.push(unit);
            }
            _ => {
                let unit = scan(Unit::default(), units.len(), &|s| s.visit(stmt, false, false));
                units.push(unit);
            }
        }
    }
    // What a name that is reached brings with it: what the code that runs when it is used refers to.
    let mut dormant_of: HashMap<SymbolId, Vec<SymbolId>> = HashMap::default();
    for unit in &units {
        for &d in &unit.declares {
            dormant_of.entry(d).or_default().extend(unit.dormant.iter().copied());
        }
    }
    let mut reads: Vec<Vec<(NodeId, usize)>> = vec![Vec::new(); candidates.len()];
    for &(c, n, at) in &hits {
        reads[c].push((n, at));
    }
    let mut reach: HashSet<SymbolId> = HashSet::default();
    let mut reach_all = false;
    let mut ok = vec![false; candidates.len()];
    // Where each declaration ends: a read in text before that is a read before the value is there.
    let mut declarator_end: Vec<u32> = vec![0; candidates.len()];
    for &stmt in ast.list(body) {
        let decl = match ast[stmt].kind {
            NodeKind::ExportNamed(export) => ast.export(export).decl.unwrap_or(stmt),
            _ => stmt,
        };
        if let NodeKind::VarDecl { decls, .. } = ast[decl].kind {
            for &d in ast.list(decls) {
                if let NodeKind::VarDeclarator { target, .. } = ast[d].kind {
                    if let Some(&c) = sem.symbol_of(target).and_then(|s| by_symbol.get(&s)) {
                        declarator_end[c] = ast[d].span.end;
                    }
                }
            }
        }
    }
    // The units in order: before each declaration, what has run so far is known.
    for unit in &units {
        if let Some(c) = unit.candidate {
            ok[c] = reads[c].iter().all(|&(n, at)| {
                let holder = &units[at];
                if holder.function {
                    !cyclic && !reach_all && !holder.name.is_some_and(|f| reach.contains(&f))
                } else {
                    ast[n].span.start >= declarator_end[c]
                }
            });
        }
        if unit.awaits {
            reach_all = true;
        }
        let mut stack: Vec<SymbolId> = unit.active.clone();
        while let Some(s) = stack.pop() {
            if reach.insert(s) {
                if let Some(more) = dormant_of.get(&s) {
                    stack.extend(more.iter().copied());
                }
            }
        }
    }
    candidates.into_iter().zip(ok).filter(|(_, ok)| *ok).map(|(c, _)| c).collect()
}

/// The strongly connected components of the static imports: the component of each module, and the number of modules in each. A module
/// in a component of more than one (or one that imports itself) is in a cycle.
fn components(graph: &Graph) -> (Vec<usize>, Vec<usize>) {
    let n = graph.modules.len();
    let edges: Vec<Vec<usize>> = graph
        .modules
        .iter()
        .map(|m| m.record.requests.iter().zip(&m.edges).filter(|(r, _)| r.kind == RequestKind::Static).filter_map(|(_, e)| if let Edge::Module(t) = e { Some(t.index()) } else { None }).collect())
        .collect();
    let (mut index, mut low) = (vec![usize::MAX; n], vec![0usize; n]);
    let (mut on, mut stack, mut comp) = (vec![false; n], Vec::new(), vec![usize::MAX; n]);
    let (mut counter, mut count) = (0usize, 0usize);
    for start in 0..n {
        if index[start] != usize::MAX {
            continue;
        }
        let mut work: Vec<(usize, usize)> = vec![(start, 0)];
        while let Some(&mut (v, ref mut next)) = work.last_mut() {
            if *next == 0 {
                index[v] = counter;
                low[v] = counter;
                counter += 1;
                stack.push(v);
                on[v] = true;
            }
            if let Some(&w) = edges[v].get(*next) {
                *next += 1;
                if index[w] == usize::MAX {
                    work.push((w, 0));
                } else if on[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            work.pop();
            if low[v] == index[v] {
                while let Some(w) = stack.pop() {
                    on[w] = false;
                    comp[w] = count;
                    if w == v {
                        break;
                    }
                }
                count += 1;
            }
            if let Some(&(parent, _)) = work.last() {
                low[parent] = low[parent].min(low[v]);
            }
        }
    }
    let mut size = vec![0usize; count];
    for &c in &comp {
        size[c] += 1;
    }
    let self_import: Vec<bool> = (0..n).map(|v| edges[v].contains(&v)).collect();
    let size_of: Vec<usize> = (0..n).map(|v| if self_import[v] { size[comp[v]].max(2) } else { size[comp[v]] }).collect();
    (comp, size_of)
}

/// Whether a constant of `length` characters read `reads` times is written where it is read. One read always is (the declaration goes). For
/// more, the value written each time costs `length - 2` more than the name, against the declaration's `length + 3`; the allowance is wider
/// than that (`length + 12`) because the repeats of a short value compress and the gzip size is smaller with it (measured on the workloads of
/// the benchmark: it is never larger raw).
fn worth(reads: u32, length: usize) -> bool {
    reads <= 1 || reads as usize * length.saturating_sub(2) <= length + 12
}

/// The constants of the bundle that are written as their values: the table of what to write where.
pub fn analyze(graph: &Graph, linked: &Linked, shaken: &crate::shake::Shaken) -> TopConsts {
    // What leaves the bundle by name: those constants stay as they are.
    let exposed = crate::paramconst::exposed_modules(graph);
    let mut leaves: HashSet<(ModuleId, SymbolId)> = HashSet::default();
    for module in &graph.modules {
        if exposed[module.id.index()] {
            for (_, binding) in linked.exports(graph, module.id) {
                if let Binding::Symbol { module: at, symbol } = *binding {
                    leaves.insert((at, symbol));
                }
            }
        }
    }
    // `export default K;` is written by a path that does not take the name's place.
    let mut blocked: HashSet<(ModuleId, SymbolId)> = HashSet::default();
    for module in &graph.modules {
        let Some(parsed) = module.parsed.as_ref() else { continue };
        for export in &module.record.exports {
            if let crate::module::ExportSource::DefaultValue(node) = export.source {
                if let Some(sym) = parsed.semantic.symbol_of(node) {
                    blocked.insert((module.id, sym));
                }
            }
        }
    }
    let (comp, size) = components(graph);
    let mut found: HashMap<(ModuleId, SymbolId), Candidate> = HashMap::default();
    let modules: Vec<&crate::graph::Module> = graph.modules.iter().filter(|m| m.kind == ModuleKind::Esm && m.parsed.is_some() && shaken.modules[m.id.index()].included).collect();
    let constants = |i: usize| module_constants(modules[i], &shaken.modules[modules[i].id.index()], &leaves, &blocked, size[modules[i].id.index()] > 1);
    // A rebuild has little else to do, and starting threads would be most of it.
    let split = !graph.keeps_modules && crate::par::worth_it(modules.len(), modules.iter().map(|m| m.source.len()).sum());
    let candidates: Vec<Vec<Candidate>> = if split { crate::par::map_big_first(modules.len(), |i| modules[i].source.len(), constants) } else { (0..modules.len()).map(constants).collect() };
    for (module, candidates) in modules.iter().zip(candidates) {
        found.extend(candidates.into_iter().map(|c| ((module.id, c.symbol), c)));
    }
    // `export default false`, `true` or `null`: the importers' reads take the value, so that what it decides can be left out. The
    // declaration has no declarator to drop here and may stay (a namespace object reads it), so a longer value is not written: it
    // would be in the output twice.
    let mut defaults: HashMap<(ModuleId, NodeId), (String, Vec<(ModuleId, SymbolId, u32)>)> = HashMap::default();
    for module in &graph.modules {
        let Some(parsed) = module.parsed.as_ref() else { continue };
        if module.kind != ModuleKind::Esm || !shaken.modules[module.id.index()].included {
            continue;
        }
        for export in &module.record.exports {
            if let crate::module::ExportSource::DefaultValue(node) = export.source {
                if let Some(text) = literal(&parsed.ast, &module.source, node).filter(|_| matches!(parsed.ast[node].kind, NodeKind::Bool(_) | NodeKind::Null)) {
                    defaults.insert((module.id, node), (text, Vec::new()));
                }
            }
        }
    }
    let mut table = TopConsts::default();
    if found.is_empty() && defaults.is_empty() {
        return table;
    }
    // The names other modules read it by: what an import of it binds.
    let mut readers: HashMap<(ModuleId, SymbolId), Vec<(ModuleId, SymbolId, u32)>> = HashMap::default();
    let mut rejected: HashSet<(ModuleId, SymbolId)> = HashSet::default();
    for (m, imports) in linked.links.imports.iter().enumerate() {
        let importer = &graph.modules[m];
        if imports.is_empty() || !shaken.modules[m].included {
            continue;
        }
        let Some(parsed) = importer.parsed.as_ref() else { continue };
        for (&symbol, binding) in imports {
            if let Binding::DefaultValue { module: at, node } = binding {
                // In a cycle the importer may run before the value is there.
                if let Some(default) = defaults.get_mut(&(*at, *node)).filter(|_| comp[m] != comp[at.index()] && !blocked.contains(&(importer.id, symbol))) {
                    default.1.push((importer.id, symbol, parsed.semantic.symbol(symbol).reads));
                }
                continue;
            }
            let Binding::Symbol { module: at, symbol: target } = binding else { continue };
            if !found.contains_key(&(*at, *target)) {
                continue;
            }
            // A module of the cycle may run before the constant is there.
            if comp[m] == comp[at.index()] || blocked.contains(&(importer.id, symbol)) {
                rejected.insert((*at, *target));
                continue;
            }
            readers.entry((*at, *target)).or_default().push((importer.id, symbol, parsed.semantic.symbol(symbol).reads));
        }
    }
    for ((at, symbol), candidate) in found {
        if rejected.contains(&(at, symbol)) {
            continue;
        }
        if let Some(init) = candidate.joined {
            table.joined.insert((at, init), candidate.text.clone());
        }
        let imports = readers.remove(&(at, symbol)).unwrap_or_default();
        let reads = candidate.reads + imports.iter().map(|r| r.2).sum::<u32>();
        // Nothing reads it by a name: it is left to tree shaking, and may be read in a way that is not seen here.
        if reads == 0 {
            continue;
        }
        if !worth(reads, length(&candidate.text)) {
            continue;
        }
        table.values.insert((at, symbol), candidate.text.clone());
        table.dropped.insert((at, candidate.declarator));
        for (m, s, _) in imports {
            table.values.insert((m, s), candidate.text.clone());
        }
    }
    for (text, imports) in defaults.into_values() {
        let reads = imports.iter().map(|r| r.2).sum::<u32>();
        if reads > 0 && worth(reads, length(&text)) {
            for (m, s, _) in imports {
                table.values.insert((m, s), text.clone());
            }
        }
    }
    table
}
