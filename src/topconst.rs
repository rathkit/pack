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
    /// Second names (`var castRest = baseRest`), by module and the symbol that is read, as in `values`: the name each is written as.
    pub aliases: HashMap<(ModuleId, SymbolId), (ModuleId, SymbolId)>,
    /// The expressions (by module) that join strings of constants, by the one string they make: written as it where the constant is declared.
    pub joined: HashMap<(ModuleId, NodeId), String>,
}

impl TopConsts {
    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && self.joined.is_empty() && self.aliases.is_empty()
    }
}

/// What a second name (`var castRest = baseRest`) is a name for: a name of the same module or what an import binds.
fn alias_of(module: &crate::graph::Module, init: NodeId, settled: &HashSet<SymbolId>) -> Option<SymbolId> {
    let parsed = module.parsed.as_ref()?;
    let (ast, sem) = (&parsed.ast, &parsed.semantic);
    if !matches!(ast[init].kind, NodeKind::Ident(_)) {
        return None;
    }
    let of = sem.symbol_of(init)?;
    let symbol = sem.symbol(of);
    if symbol.scope != sem.root_scope() || symbol.flags & symbol_flags::DYNAMIC != 0 {
        return None;
    }
    (symbol.kind == SymbolKind::Import || is_function(symbol) || settled.contains(&of)).then_some(of)
}

/// A function declaration that nothing assigns to: it is there from the start.
fn is_function(symbol: &crate::semantic::Symbol) -> bool {
    matches!(symbol.kind, SymbolKind::Function | SymbolKind::LexicalFunction) && symbol.writes == 0
}

/// Whether what `symbol` of `module` holds is fixed once the module has run: a function, or a name that only its declaration sets.
fn is_settled(module: &crate::graph::Module, symbol: SymbolId) -> bool {
    let Some(parsed) = module.parsed.as_ref() else { return false };
    let (ast, sem) = (&parsed.ast, &parsed.semantic);
    let found = sem.symbol(symbol);
    if module.kind != ModuleKind::Esm || found.scope != sem.root_scope() || found.flags & symbol_flags::DYNAMIC != 0 || sem.scope(found.scope).flags & scope_flags::HAS_EVAL != 0 {
        return false;
    }
    let NodeKind::Program(body) = ast[ast.root].kind else { return false };
    is_function(found)
        || matches!(found.kind, SymbolKind::Var | SymbolKind::Let | SymbolKind::Const) && found.writes == 1 && ast.list(body).iter().any(|&stmt| {
            let decl = match ast[stmt].kind {
                NodeKind::ExportNamed(export) => ast.export(export).decl.unwrap_or(stmt),
                _ => stmt,
            };
            let NodeKind::VarDecl { decls, .. } = ast[decl].kind else { return false };
            ast.list(decls).iter().any(|&d| matches!(ast[d].kind, NodeKind::VarDeclarator { target, init: Some(_) } if matches!(ast[target].kind, NodeKind::BindingIdent(_)) && sem.symbol_of(target) == Some(symbol)))
        })
}

/// A constant of one module.
#[derive(Clone)]
pub struct Candidate {
    symbol: SymbolId,
    /// The value as the module writes it.
    text: String,
    /// How many of its reads stand beside a string in a sum (`'[' + K + ']'`), where the value becomes part of that string. Counted for a string
    /// that it makes a difference to.
    in_sums: u32,
    /// For a second name: what it is a name for, in this module. (It has no text.)
    alias: Option<SymbolId>,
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
                // Written here only if nothing else can read it and it is written at every read anyway: then its declaration goes.
                (!c.shared && worth(c.reads, c.in_sums, length(text))).then_some(())?;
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
    let mut parts = parts.into_iter();
    let mut text = parts.next()?;
    for part in parts {
        text = crate::compress::join_literals(&text, &part)?;
    }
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
    let mut sums: Option<HashMap<SymbolId, u32>> = None;
    let mut settled: HashSet<SymbolId> = HashSet::default();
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
            if !matches!(ast[target].kind, NodeKind::BindingIdent(_)) || dead.contains(&d) {
                continue;
            }
            let Some(sym) = sem.symbol_of(target) else { continue };
            let symbol = sem.symbol(sym);
            // What stands in this declarator may read the names that are set by now, and not its own.
            let alias = alias_of(module, init, &settled);
            if symbol.writes == 1 && matches!(symbol.kind, SymbolKind::Var | SymbolKind::Let | SymbolKind::Const) {
                settled.insert(sym);
            }
            if symbol.scope != root || !matches!(symbol.kind, SymbolKind::Var | SymbolKind::Let | SymbolKind::Const) || symbol.writes - removed_writes.get(&sym).copied().unwrap_or(0) != 1 || symbol.flags & symbol_flags::DYNAMIC != 0 || leaves.contains(&(module.id, sym)) || blocked.contains(&(module.id, sym)) {
                continue;
            }
            let written = literal(ast, &module.source, init).map(|text| (text, if let NodeKind::Num(v) = ast[init].kind { Some(v.get()) } else { None }));
            let (single, number) = written.or_else(|| folded(ast, sem, init, &candidates, &by_symbol)).unzip();
            let number = number.flatten();
            let joined = if single.is_none() { joined_strings(ast, sem, &module.source, init, &candidates, &by_symbol) } else { None };
            let is_joined = joined.is_some();
            let Some(text) = single.or(joined).or_else(|| alias.map(|_| String::new())) else { continue };
            let alias = alias.filter(|_| text.is_empty());
            let quoted = text.starts_with(['"', '\'']);
            let in_sums = if quoted && !worth(symbol.reads, 0, text.len()) && worth(symbol.reads, symbol.reads, text.len()) {
                sums.get_or_insert_with(|| reads_in_sums(ast, sem)).get(&sym).copied().unwrap_or(0)
            } else {
                0
            };
            by_symbol.insert(sym, candidates.len());
            candidates.push(Candidate { symbol: sym, text, in_sums, alias, number, reads: symbol.reads, declarator: d, joined: is_joined.then_some(init), shared: matches!(ast[stmt].kind, NodeKind::ExportNamed(_)) || symbol.flags & symbol_flags::EXPORTED != 0 });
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
pub(crate) fn components(graph: &Graph) -> (Vec<usize>, Vec<usize>) {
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
fn worth(reads: u32, in_sums: u32, length: usize) -> bool {
    // (Beside a string in a sum, the quotes and the `+` go as well.)
    reads <= 1 || reads as usize * length.saturating_sub(2) <= length + 12 + 4 * in_sums as usize
}

/// How often each name is read beside a string literal in a sum.
fn reads_in_sums(ast: &Ast, sem: &Semantic) -> HashMap<SymbolId, u32> {
    let mut out: HashMap<SymbolId, u32> = HashMap::default();
    let string = |n: NodeId| matches!(ast[n].kind, NodeKind::Str(_));
    let sum = |n: NodeId| match ast[n].kind {
        NodeKind::Binary { op: crate::ast::BinOp::Add, left, right } if !ast[n].has(flags::PARENTHESIZED) => Some((left, right)),
        _ => None,
    };
    for node in ast.all() {
        let NodeKind::Binary { op: crate::ast::BinOp::Add, left, right } = node.kind else { continue };
        // `K + "]"`, `"[" + K` and `x + "[" + K`, and `"[" + K + "]"` once: the sum that `K` is the right side of counts it.
        let (beside, name) = match sum(left) {
            Some((_, last)) => (last, right),
            None if matches!(ast[left].kind, NodeKind::Ident(_)) && string(right) => (right, left),
            None => (left, right),
        };
        if matches!(ast[name].kind, NodeKind::Ident(_)) && string(beside) {
            if let Some(sym) = sem.symbol_of(name) {
                *out.entry(sym).or_default() += 1;
            }
        }
    }
    out
}

/// A second name: what it is a name for, where it is declared, how often it is read, and what the imports of it bind.
struct Second {
    of: (ModuleId, SymbolId),
    declarator: NodeId,
    reads: u32,
    imports: Vec<(ModuleId, SymbolId)>,
}

/// When each module runs, for those that run in turn when the bundle does: what the entry imports, each after its own imports. `None` for a
/// module that `import()` or `require()` loads and for what it imports, which run when they are asked for.
fn turns(graph: &Graph) -> Vec<Option<u32>> {
    let count = graph.modules.len();
    let mut lazy = vec![false; count];
    let mut asked: Vec<ModuleId> = Vec::new();
    for module in &graph.modules {
        for (request, edge) in module.record.requests.iter().zip(&module.edges) {
            if let (Edge::Module(target), true) = (edge, request.kind != RequestKind::Static || module.kind != ModuleKind::Esm) {
                asked.push(*target);
            }
        }
    }
    while let Some(id) = asked.pop() {
        if !std::mem::replace(&mut lazy[id.index()], true) {
            asked.extend(graph.modules[id.index()].edges.iter().filter_map(|edge| if let Edge::Module(target) = edge { Some(*target) } else { None }));
        }
    }
    let mut turns = vec![None; count];
    let (mut seen, mut turn) = (vec![false; count], 0);
    for &entry in &graph.entries {
        let mut stack: Vec<(ModuleId, usize)> = Vec::new();
        if !std::mem::replace(&mut seen[entry.index()], true) {
            stack.push((entry, 0));
        }
        while let Some((id, next)) = stack.pop() {
            let module = &graph.modules[id.index()];
            let child = (next..module.edges.len()).find_map(|at| match module.edges[at] {
                Edge::Module(target) if module.record.requests[at].kind == RequestKind::Static && !seen[target.index()] => Some((at, target)),
                _ => None,
            });
            if let Some((at, target)) = child {
                stack.push((id, at + 1));
                seen[target.index()] = true;
                stack.push((target, 0));
            } else {
                turns[id.index()] = (!lazy[id.index()]).then_some(turn);
                turn += 1;
            }
        }
    }
    turns
}

/// Whether something inside `module` has the name of its top-level `symbol` as well (`function f(first) { return second(first); }`): there
/// the name is not that symbol, and the bundler expects no read of it. (What another module reads by an import is looked after.)
fn is_shadowed(module: &crate::graph::Module, symbol: SymbolId) -> bool {
    module.parsed.as_ref().is_none_or(|p| {
        let name = p.semantic.symbol(symbol).name;
        p.semantic.symbols().any(|(id, other)| id != symbol && other.name == name)
    })
}

/// What the tree of a module says of a name that has a second one. Kept with the module: the next build may find its tree let go.
#[derive(Clone, Copy)]
pub struct Named {
    settled: bool,
    imported: bool,
    /// See `is_shadowed`.
    shadowed: bool,
}

fn named(module: &crate::graph::Module, symbol: SymbolId) -> Named {
    *module.memo.named.lock().unwrap().entry(symbol).or_insert_with(|| {
        let imported = module.parsed.as_ref().is_some_and(|p| p.semantic.symbol(symbol).kind == SymbolKind::Import);
        Named { settled: is_settled(module, symbol), imported, shadowed: is_shadowed(module, symbol) }
    })
}

/// A default export that is a value: the node, the name it is (`export default K;`), or its text when that is `true`, `false` or `null`.
pub struct DefaultValue {
    node: NodeId,
    name: Option<SymbolId>,
    text: Option<String>,
}

fn default_values(module: &crate::graph::Module) -> &[DefaultValue] {
    module.memo.default_values.get_or_init(|| {
        let nodes = module.record.exports.iter().filter_map(|export| if let crate::module::ExportSource::DefaultValue(node) = export.source { Some(node) } else { None });
        let of = |node: NodeId| {
            let parsed = module.parsed.as_ref()?;
            let text = Some(node).filter(|&n| matches!(parsed.ast[n].kind, NodeKind::Bool(_) | NodeKind::Null)).and_then(|n| literal(&parsed.ast, &module.source, n));
            Some(DefaultValue { node, name: parsed.semantic.symbol_of(node), text })
        };
        nodes.filter_map(of).collect()
    })
}

/// The constants of the bundle that are written as their values: the table of what to write where. `one_file`: the output is one file that one
/// entry runs, so when each module runs is known. With several files a value is as good where it is read (the module that declares it has run,
/// in whichever file it is), but the first of several equal constants may be in a file that the others' files do not load.
pub fn analyze(graph: &Graph, linked: &Linked, shaken: &crate::shake::Shaken, one_file: bool) -> TopConsts {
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
    // What JSX is written with is read by no import that is in the program's text.
    for module in &graph.modules {
        let Some(Edge::Module(runtime)) = module.record.jsx_runtime.and_then(|index| module.edges.get(index)) else { continue };
        for name in ["jsx", "jsxs", "jsxDEV", "Fragment"] {
            if let Some(Binding::Symbol { module: at, symbol }) = crate::link::resolve_export(graph, *runtime, name) {
                leaves.insert((at, symbol));
            }
        }
    }
    // `export default K;` is written by a path that does not take the name's place.
    let mut blocked: HashSet<(ModuleId, SymbolId)> = HashSet::default();
    for module in &graph.modules {
        blocked.extend(default_values(module).iter().filter_map(|value| Some((module.id, value.name?))));
    }
    let (comp, size) = components(graph);
    let mut found: HashMap<(ModuleId, SymbolId), Candidate> = HashMap::default();
    let modules: Vec<&crate::graph::Module> = graph.modules.iter().filter(|m| m.kind == ModuleKind::Esm && m.parsed.is_some() && shaken.modules[m.id.index()].included).collect();
    let constants = |i: usize| {
        let (module, shake) = (modules[i], &shaken.modules[modules[i].id.index()]);
        let cyclic = size[module.id.index()] > 1;
        let find = || module_constants(module, shake, &leaves, &blocked, cyclic);
        // The digest looks through what is known of all modules: that is for the few whose tree may be gone.
        if !graph.keeps_modules || module.source.len() < crate::bundle::TREE_WORTH_DROPPING && module.parsed.as_ref().is_some_and(|t| t.held().is_some()) {
            return find();
        }
        let digest = {
            use std::hash::{Hash, Hasher};
            let own = |set: &HashSet<(ModuleId, SymbolId)>| {
                let mut own: Vec<usize> = set.iter().filter(|(m, _)| *m == module.id).map(|(_, s)| s.index()).collect();
                own.sort_unstable();
                own
            };
            let mut h = crate::fxhash::FxHasher::default();
            (crate::paramconst::module_digest(module, shake), own(&leaves), own(&blocked), cyclic).hash(&mut h);
            h.finish()
        };
        let mut kept = module.memo.constants.lock().unwrap();
        if let Some((_, found)) = kept.as_ref().filter(|(d, _)| *d == digest) {
            return found.to_vec();
        }
        let found = find();
        *kept = Some((digest, std::sync::Arc::new(found.clone())));
        found
    };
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
        if module.kind != ModuleKind::Esm || !shaken.modules[module.id.index()].included {
            continue;
        }
        for value in default_values(module) {
            if let Some(text) = &value.text {
                defaults.insert((module.id, value.node), (text.clone(), Vec::new()));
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
        let Some(tree) = importer.parsed.as_ref() else { continue };
        for (&symbol, binding) in imports {
            if let Binding::DefaultValue { module: at, node } = binding {
                // In a cycle the importer may run before the value is there.
                if let Some(default) = defaults.get_mut(&(*at, *node)).filter(|_| comp[m] != comp[at.index()] && !blocked.contains(&(importer.id, symbol))) {
                    default.1.push((importer.id, symbol, tree.reads_of_import(symbol)));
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
            readers.entry((*at, *target)).or_default().push((importer.id, symbol, tree.reads_of_import(symbol)));
        }
    }
    let turns = if one_file { turns(graph) } else { vec![None; graph.modules.len()] };
    // The constants that keep their names, by when they are declared.
    let mut kept = Vec::new();
    let mut seconds: HashMap<(ModuleId, SymbolId), Second> = HashMap::default();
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
        if let Some(of) = candidate.alias {
            let target = match linked.binding(at, of) {
                Some(&Binding::Symbol { module, symbol }) if comp[module.index()] != comp[at.index()] && named(&graph.modules[module.index()], symbol).settled => (module, symbol),
                None if !named(&graph.modules[at.index()], of).imported && !named(&graph.modules[at.index()], of).shadowed => (at, of),
                _ => continue,
            };
            seconds.insert((at, symbol), Second { of: target, declarator: candidate.declarator, reads, imports: imports.into_iter().map(|(m, s, _)| (m, s)).collect() });
            continue;
        }
        if !worth(reads, candidate.in_sums, length(&candidate.text)) {
            if let Some(turn) = turns[at.index()] {
                let text = crate::compress::requote(&candidate.text).unwrap_or(candidate.text);
                kept.push(((turn, candidate.declarator.index()), text, (at, symbol), candidate.declarator, imports.into_iter().map(|(m, s, _)| (m, s)).collect::<Vec<_>>()));
            }
            continue;
        }
        table.values.insert((at, symbol), candidate.text.clone());
        table.dropped.insert((at, candidate.declarator));
        for (m, s, _) in imports {
            table.values.insert((m, s), candidate.text.clone());
        }
    }
    // The same constant of several modules (lodash has the pieces of its regular expressions in three): the later ones are second names of the
    // first, which is there before they would be.
    kept.sort_unstable_by_key(|&(when, ..)| when);
    let mut firsts: HashMap<String, (ModuleId, SymbolId)> = HashMap::default();
    for (_, text, own, declarator, imports) in kept {
        match firsts.entry(text) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(own);
            }
            std::collections::hash_map::Entry::Occupied(first) => {
                let first = *first.get();
                if first.0 == own.0 && named(&graph.modules[first.0.index()], first.1).shadowed {
                    continue;
                }
                table.aliases.extend(imports.into_iter().chain([own]).map(|read| (read, first)));
                table.dropped.insert((own.0, declarator));
            }
        }
    }
    // The second names, each after what it is a name for: that may be a second name itself, or a constant that is not declared any more.
    let mut left: Vec<(ModuleId, SymbolId)> = seconds.keys().copied().collect();
    left.sort_unstable_by_key(|&(module, symbol)| (module.index(), symbol.index()));
    while let Some(&own) = left.last() {
        let Some(second) = seconds.get(&own) else {
            left.pop();
            continue;
        };
        if seconds.contains_key(&second.of) && second.of != own {
            left.push(second.of);
            continue;
        }
        left.pop();
        let Some(Second { of, declarator, reads, imports }) = seconds.remove(&own) else { continue };
        let names = imports.into_iter().chain([own]);
        if let Some(text) = table.values.get(&of).cloned() {
            if worth(reads, 0, length(&text)) {
                table.values.extend(names.map(|name| (name, text.clone())));
                table.dropped.insert((own.0, declarator));
            }
            continue;
        }
        let first = table.aliases.get(&of).copied().unwrap_or(of);
        table.aliases.extend(names.map(|name| (name, first)));
        table.dropped.insert((own.0, declarator));
    }
    for (text, imports) in defaults.into_values() {
        let reads = imports.iter().map(|r| r.2).sum::<u32>();
        if reads > 0 && worth(reads, 0, length(&text)) {
            for (m, s, _) in imports {
                table.values.insert((m, s), text.clone());
            }
        }
    }
    table
}
