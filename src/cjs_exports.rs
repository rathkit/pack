//! The exports of CommonJS modules that nothing reads, left out.
//!
//! A CommonJS module is kept whole: `exports.useState = function () {...};` stays in the bundle when the program only ever reads
//! `React.createElement`. Here the reads of every module's exports are found, and where they all name properties (`require("x").p`, a name
//! bound to `require("x")` that is only used as `name.p`, `import { p } from "x"`, an `import x from "x"` that is only used as `x.p`), the
//! statements `exports.q = value;` of the module that name something else, with a value that does nothing when it is evaluated, are cut.
//! What those statements used goes with them when nothing else uses it (the minifier drops the declarations nothing reads).
//!
//! Anything that is not understood keeps everything: a module whose `exports` is read, passed on or reassigned (other than to another
//! module's exports, `module.exports = require("y")`, which passes the reads on), a `require` that is not a plain call, an object that
//! is used as a whole (`Object.keys(x)`, `x[name]`, `f(x)`), `import()`, `export * from`, a namespace import, an entry point.

use std::sync::{Arc, Mutex, OnceLock};
use crate::ast::{Ast, AssignOp, NodeId, NodeKind, PropKind, UnaryOp, flags};
use crate::graph::{Edge, Graph, Module, ModuleId, ModuleKind};
use crate::module::{ExportSource, ImportName, RequestKind};
use crate::semantic::{Semantic, SymbolId, scope_flags};
use crate::fxhash::{FastMap as HashMap, FastSet as HashSet};
use std::collections::BTreeSet;

/// The spans of the statements to cut, by module.
pub type Cuts = HashMap<ModuleId, Vec<(u32, u32)>>;

/// Which exports are read.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Used {
    All,
    Names(BTreeSet<String>),
}

impl Used {
    fn add(&mut self, other: &Used) -> bool {
        match (&mut *self, other) {
            (Used::All, _) => false,
            (me, Used::All) => {
                *me = Used::All;
                true
            }
            (Used::Names(mine), Used::Names(theirs)) => {
                let before = mine.len();
                mine.extend(theirs.iter().cloned());
                mine.len() != before
            }
        }
    }
}

/// `exports.name = value;` at the top of a module, which can be left out.
struct Candidate {
    name: String,
    span: (u32, u32),
}

/// What is known of how a CommonJS module writes its exports.
#[derive(Default)]
struct Facts {
    /// Every use of `exports` and `module` is one of the forms below, so nothing else can read what the statements write.
    understood: bool,
    /// `exports.__esModule` is set: an import of the default is not the exports object.
    esm_marker: bool,
    /// The requests (specifiers) whose exports are this module's: `module.exports = require("y")`.
    aliases: Vec<String>,
    candidates: Vec<Candidate>,
}

/// Finds the parent of a node. The parser makes a node after its children, and for a small expression right after: most are found by looking at the
/// next few. Only when that fails is the table of all parents made, which takes longer in a very long module than all the rest here.
struct Tree<'a> {
    ast: &'a Ast,
    parent: std::cell::OnceCell<Vec<Option<NodeId>>>,
}

/// How many nodes after a node are looked at.
const NEAR: usize = 24;

impl<'a> Tree<'a> {
    fn new(ast: &'a Ast) -> Tree<'a> {
        Tree { ast, parent: std::cell::OnceCell::new() }
    }

    fn table(&self) -> &[Option<NodeId>] {
        self.parent.get_or_init(|| {
            let ast = self.ast;
            let mut parent = vec![None; ast.node_count() + 2];
            for i in 1..=ast.node_count() {
                let n = ast.node_id(i);
                ast.for_each_child(n, |c| parent[c.index()] = Some(n));
            }
            parent
        })
    }

    fn near(&self, n: NodeId) -> Option<NodeId> {
        let last = (n.index() + NEAR).min(self.ast.node_count());
        (n.index() + 1..=last).map(|i| self.ast.node_id(i)).find(|&p| {
            let mut found = false;
            self.ast.for_each_child(p, |c| found |= c == n);
            found
        })
    }

    fn up(&self, n: NodeId) -> Option<NodeId> {
        match self.parent.get() {
            Some(table) => table[n.index()],
            None => self.near(n).or_else(|| self.table()[n.index()]),
        }
    }
}

/// The parent of `n` and the parent of that, found by going down from the root through the nodes `n` lies inside of: for a few nodes this takes
/// far less than a [`Tree`]. `None` when two nodes of one place (a shorthand property) lead the search past it.
fn parents_of(ast: &Ast, n: NodeId) -> Option<(NodeId, Option<NodeId>)> {
    let place = ast[n].span;
    let (mut at, mut above) = (ast.root, None);
    loop {
        let (mut next, mut found) = (None, false);
        ast.for_each_child(at, |c| {
            found |= c == n;
            if ast[c].span.start <= place.start && place.end <= ast[c].span.end {
                next = Some(c);
            }
        });
        if found {
            return Some((at, above));
        }
        above = Some(at);
        at = next?;
    }
}

/// The references to each symbol of a module, in the order they stand in it.
struct Refs {
    /// By symbol: the index of the first node, or 0.
    first: Vec<u32>,
    /// By node: the index of the next one that refers to the same symbol, or 0.
    next: Vec<u32>,
}

impl Refs {
    fn new(ast: &Ast, sem: &Semantic) -> Refs {
        let mut refs = Refs { first: vec![0; sem.symbols().count()], next: vec![0; ast.node_count() + 1] };
        for i in (1..=ast.node_count()).rev() {
            let n = ast.node_id(i);
            if matches!(ast[n].kind, NodeKind::Ident(_)) {
                if let Some(s) = sem.symbol_of(n) {
                    refs.next[i] = std::mem::replace(&mut refs.first[s.index()], i as u32);
                }
            }
        }
        refs
    }

    fn of<'a>(&'a self, ast: &'a Ast, symbol: SymbolId) -> impl Iterator<Item = NodeId> + 'a {
        let step = |i: u32| (i != 0).then_some(i);
        std::iter::successors(step(self.first[symbol.index()]), move |&i| step(self.next[i as usize])).map(|i| ast.node_id(i as usize))
    }
}

fn is_global(ast: &Ast, sem: &Semantic, n: NodeId, name: &str) -> bool {
    matches!(ast[n].kind, NodeKind::Ident(a) if ast.atom(a) == name) && sem.symbol_of(n).is_none()
}

/// `object.name`, written without brackets: the name.
fn static_member<'a>(ast: &'a Ast, n: NodeId) -> Option<(NodeId, &'a str)> {
    let NodeKind::Member { object, prop } = ast[n].kind else { return None };
    if ast[n].has(flags::COMPUTED) || ast[n].has(flags::OPTIONAL) {
        return None;
    }
    let NodeKind::PropName(a) = ast[prop].kind else { return None };
    Some((object, ast.atom(a)))
}

/// `require("x")`: the specifier.
fn require_call<'a>(ast: &'a Ast, sem: &Semantic, n: NodeId) -> Option<&'a str> {
    let NodeKind::Call { callee, args } = ast[n].kind else { return None };
    if ast[n].has(flags::OPTIONAL) || !is_global(ast, sem, callee, "require") {
        return None;
    }
    let [arg] = ast.list(args) else { return None };
    match ast[*arg].kind {
        NodeKind::Str(a) => Some(ast.atom(a)),
        _ => None,
    }
}

/// The names a CommonJS module seems to export, read from its source as Node does for `import { name } from "./file.cjs"`: what is assigned to
/// `exports.name`, listed in an object that becomes `module.exports` or defined with `Object.defineProperty`, and those of the modules whose
/// exports it passes on. `default` and `__esModule` are left out. A name computed when the program runs is not found.
pub fn names_in_source(graph: &Graph, module: ModuleId) -> BTreeSet<String> {
    let (mut names, mut seen, mut stack) = (BTreeSet::new(), HashSet::default(), vec![module]);
    while let Some(id) = stack.pop() {
        let module = graph.module(id);
        let Some(parsed) = module.parsed.as_ref().filter(|_| module.kind == ModuleKind::CommonJs && seen.insert(id)) else { continue };
        let (ast, sem) = (&parsed.ast, &parsed.semantic);
        // (By its name alone, as Node: the `exports` of a UMD wrapper is a parameter.)
        let is_exports = |n: NodeId| match ast[n].kind {
            NodeKind::Ident(a) => ast.atom(a) == "exports",
            _ => static_member(ast, n).is_some_and(|(object, name)| name == "exports" && is_global(ast, sem, object, "module")),
        };
        let mut pass_on = |n: NodeId| {
            if let Some(spec) = require_call(ast, sem, n) {
                stack.extend(module.record.requests.iter().zip(&module.edges).filter_map(|(r, e)| if let Edge::Module(m) = e { (r.specifier == spec).then_some(*m) } else { None }));
            }
        };
        for i in 1..=ast.node_count() {
            match ast[ast.node_id(i)].kind {
                NodeKind::Assign { op: AssignOp::Assign, target, value } => {
                    if is_exports(target) {
                        pass_on(value);
                        let NodeKind::Object(props) = ast[value].kind else { continue };
                        for &p in ast.list(props) {
                            match ast[p].kind {
                                NodeKind::Property { key, .. } if !ast[p].has(flags::COMPUTED) => {
                                    if let NodeKind::PropName(a) | NodeKind::Str(a) = ast[key].kind {
                                        names.insert(ast.atom(a).to_string());
                                    }
                                }
                                NodeKind::Spread(from) => pass_on(from),
                                _ => {}
                            }
                        }
                    } else if let Some((_, name)) = static_member(ast, target).filter(|(object, _)| is_exports(*object)) {
                        names.insert(name.to_string());
                    }
                }
                NodeKind::Call { callee, args } => match ast.list(args) {
                    // `Object.defineProperty(exports, "name", ..)`
                    [first, second, _] if is_exports(*first) && static_member(ast, callee).is_some_and(|(o, name)| name == "defineProperty" && is_global(ast, sem, o, "Object")) => {
                        if let NodeKind::Str(a) = ast[*second].kind {
                            names.insert(ast.atom(a).to_string());
                        }
                    }
                    // `__exportStar(require("./other"), exports)`, as TypeScript writes `export *`.
                    [first, second] if is_exports(*second) => pass_on(*first),
                    _ => {}
                },
                _ => {}
            }
        }
    }
    names.remove("default");
    names.remove("__esModule");
    names
}

/// A value whose evaluation does nothing but make the value.
fn plain_value(ast: &Ast, n: NodeId) -> bool {
    match ast[n].kind {
        NodeKind::Function { .. } | NodeKind::Num(_) | NodeKind::Str(_) | NodeKind::Bool(_) | NodeKind::Null | NodeKind::BigInt(_) | NodeKind::Ident(_) => true,
        // `exports.name = other.name;` reads a property of an object that is a name.
        NodeKind::Member { object, .. } => static_member(ast, n).is_some() && matches!(ast[object].kind, NodeKind::Ident(_)),
        NodeKind::Template { exprs, .. } => ast.list(exprs).is_empty(),
        NodeKind::Unary { op, arg } => !matches!(op, UnaryOp::Delete) && matches!(ast[arg].kind, NodeKind::Num(_) | NodeKind::Str(_) | NodeKind::Bool(_) | NodeKind::Null),
        NodeKind::Array(items) => ast.list(items).iter().all(|&e| matches!(ast[e].kind, NodeKind::Hole) || plain_value(ast, e)),
        NodeKind::Object(props) => ast.list(props).iter().all(|&p| match ast[p].kind {
            NodeKind::Property { key, value, kind: PropKind::Init | PropKind::Method } => matches!(ast[key].kind, NodeKind::PropName(_) | NodeKind::Str(_) | NodeKind::Num(_)) && !ast[p].has(flags::COMPUTED) && plain_value(ast, value),
            _ => false,
        }),
        _ => false,
    }
}

/// What was found in a module, for the next build that has the same module.
#[derive(Default)]
pub struct Kept {
    facts: OnceLock<Arc<Facts>>,
    /// What it reads, for the statements that were cut from it.
    reads: Mutex<Vec<(Spans, Arc<Reads>)>>,
}

type Spans = Vec<(u32, u32)>;
type Reads = HashMap<usize, Read>;

/// How many answers to `reads` are kept of a module: a build asks for one a round, and there are seldom more than two.
const READS_KEPT: usize = 4;

/// `reads` without what stands in the `cut` statements, from the last build when it asked the same.
fn reads_without<'a>(graph: &Graph, module: &'a Module, looked: &Looked<'a>, cut: &[(u32, u32)]) -> Arc<Reads> {
    let find = || Arc::new(reads(module, looked, &|at| cut.iter().any(|&(a, b)| a <= at && at < b)));
    if !graph.keeps_modules {
        return find();
    }
    if let Some((_, found)) = module.memo.exports.reads.lock().unwrap().iter().find(|(spans, _)| spans == cut) {
        return found.clone();
    }
    let found = find();
    let mut kept = module.memo.exports.reads.lock().unwrap();
    if kept.len() == READS_KEPT {
        kept.remove(0);
    }
    kept.push((cut.to_vec(), found.clone()));
    found
}

/// What a CommonJS module does with `exports` and `module`.
fn facts(module: &Module) -> Facts {
    let mut facts = Facts::default();
    let Some(parsed) = &module.parsed else { return facts };
    let (ast, sem) = (&parsed.ast, &parsed.semantic);
    if sem.scope(sem.root_scope()).flags & scope_flags::HAS_EVAL != 0 {
        return facts;
    }
    let tree = Tree::new(ast);
    let mut asked = 0;
    let body = match ast[ast.root].kind {
        NodeKind::Program(l) => ast.list(l).to_vec(),
        _ => return facts,
    };
    // The statements `exports.name = value;` of the top level, and the uses of `exports` they account for.
    let mut accounted: HashSet<NodeId> = HashSet::default();
    for &stmt in &body {
        let NodeKind::ExprStmt(e) = ast[stmt].kind else { continue };
        if let NodeKind::Assign { op: AssignOp::Assign, target, value } = ast[e].kind {
            if let Some((object, name)) = static_member(ast, target) {
                if is_global(ast, sem, object, "exports") {
                    accounted.insert(object);
                    if name == "__esModule" {
                        facts.esm_marker = true;
                    } else if plain_value(ast, value) {
                        facts.candidates.push(Candidate { name: name.to_string(), span: (ast[stmt].span.start, ast[stmt].span.end) });
                    }
                }
            }
        }
        // `Object.defineProperty(exports, "__esModule", { value: true });`
        if let NodeKind::Call { callee, args } = ast[e].kind {
            let list = ast.list(args);
            if let (Some((obj, "defineProperty")), [first, second, _]) = (static_member(ast, callee), list) {
                if is_global(ast, sem, obj, "Object") && is_global(ast, sem, *first, "exports") && matches!(ast[*second].kind, NodeKind::Str(a) if ast.atom(a) == "__esModule") {
                    accounted.insert(*first);
                    facts.esm_marker = true;
                }
            }
        }
    }
    for &n in sem.unresolved() {
        let NodeKind::Ident(a) = ast[n].kind else { continue };
        match ast.atom(a) {
            "exports" => {
                if !accounted.contains(&n) {
                    return facts;
                }
            }
            "module" => {
                // `module.exports = require("y")` anywhere.
                asked += 1;
                let (above, over) = match (asked <= 8).then(|| parents_of(ast, n)).flatten() {
                    Some((above, over)) => (Some(above), over),
                    None => (tree.up(n), tree.up(n).and_then(|p| tree.up(p))),
                };
                let alias = above.filter(|&m| static_member(ast, m).is_some_and(|(o, name)| o == n && name == "exports")).zip(over).and_then(|(m, a)| match ast[a].kind {
                    NodeKind::Assign { op: AssignOp::Assign, target, value } if target == m => require_call(ast, sem, value),
                    _ => None,
                });
                match alias {
                    Some(spec) => facts.aliases.push(spec.to_string()),
                    None => return facts,
                }
            }
            "arguments" => return facts,
            _ => {}
        }
    }
    if this_in_assigned(ast) {
        return facts;
    }
    facts.understood = true;
    facts
}

/// How the other modules read the exports of one CommonJS module, from what one module does with its requests.
enum Read {
    All,
    Names(Vec<String>),
    /// `module.exports = require(..)` of the reader: its exports are this module's.
    Alias,
    /// As `Names`, from a default or namespace import or a `require` that is bound to a name: the exports object itself is read.
    Object(Vec<String>),
}

/// The names the references of `symbol` read, when they are all `symbol.name`; `None` when it is used in any other way (`defs` are the
/// references that assign the value this is about).
fn names_read(tree: &Tree, sem: &Semantic, refs: &Refs, symbol: SymbolId, defs: &HashSet<NodeId>, cut: &dyn Fn(NodeId) -> bool) -> Option<Vec<String>> {
    let ast = tree.ast;
    let mut names = Vec::new();
    for r in refs.of(ast, symbol) {
        if defs.contains(&r) || cut(r) {
            continue;
        }
        let p = tree.up(r)?;
        let (object, name) = static_member(ast, p)?;
        if object != r {
            return None;
        }
        // Deleting it, or writing it, changes what the other readers find.
        if let Some(g) = tree.up(p) {
            if matches!(ast[g].kind, NodeKind::Unary { op: UnaryOp::Delete, .. }) || matches!(ast[g].kind, NodeKind::Assign { target, .. } if target == p) || matches!(ast[g].kind, NodeKind::Update { .. }) {
                return None;
            }
        }
        names.push(name.to_string());
    }
    let _ = sem;
    Some(names)
}

/// Whether one of the first uses of `require` is anything but `require("x")`. `false` when that is not known: the caller then looks at all of them.
fn require_escapes(ast: &Ast, sem: &Semantic) -> bool {
    sem.unresolved().iter().filter(|&&n| is_global(ast, sem, n, "require")).take(16).any(|&n| match parents_of(ast, n) {
        Some((p, _)) => !(matches!(ast[p].kind, NodeKind::Call { callee, .. } if callee == n) && require_call(ast, sem, p).is_some()),
        None => false,
    })
}

/// Whether there is a `this` in a function that a statement assigns, which may be an export and be calling the other ones, or in none at all.
///
/// The parser makes a node after those inside of it, so the first function that is come to around a `this` is the one it belongs to, and the
/// statement comes after the function.
fn this_in_assigned(ast: &Ast) -> bool {
    // Those whose function has not been come to, and the functions that have one.
    let mut open: Vec<u32> = Vec::new();
    let mut having: HashSet<NodeId> = HashSet::default();
    for n in Ast::numbered(0..ast.node_count()) {
        match ast[n].kind {
            NodeKind::This => open.push(ast[n].span.start),
            NodeKind::Function { .. } if !open.is_empty() && !ast[n].has(flags::ARROW) => {
                let (before, span) = (open.len(), ast[n].span);
                open.retain(|&at| at < span.start || span.end <= at);
                if open.len() < before {
                    having.insert(n);
                }
            }
            NodeKind::ExprStmt(e) if !having.is_empty() => {
                if matches!(ast[e].kind, NodeKind::Assign { value, .. } if having.contains(&value)) {
                    return true;
                }
            }
            _ => {}
        }
    }
    !open.is_empty()
}

/// What was found about a module for one round and serves the next.
#[derive(Default)]
struct Looked<'a> {
    tree: std::cell::OnceCell<Tree<'a>>,
    refs: std::cell::OnceCell<Refs>,
}

/// What one module reads of the CommonJS modules it requests or imports, by request.
fn reads<'a>(module: &'a Module, looked: &Looked<'a>, cut: &dyn Fn(u32) -> bool) -> HashMap<usize, Read> {
    let mut out: HashMap<usize, Read> = HashMap::default();
    let Some(parsed) = &module.parsed else { return out };
    let (ast, sem) = (&parsed.ast, &parsed.semantic);
    let record = &module.record;
    let all = |out: &mut HashMap<usize, Read>, i: usize| {
        out.insert(i, Read::All);
    };
    let merge = |out: &mut HashMap<usize, Read>, i: usize, add: Read| {
        let slot = out.remove(&i);
        let merged = match (slot, add) {
            (Some(Read::All), _) | (_, Read::All) => Read::All,
            (Some(Read::Names(mut a)), Read::Names(b)) => {
                a.extend(b);
                Read::Names(a)
            }
            (Some(Read::Object(mut a)), Read::Object(b)) | (Some(Read::Names(mut a)), Read::Object(b)) | (Some(Read::Object(mut a)), Read::Names(b)) => {
                a.extend(b);
                Read::Object(a)
            }
            (Some(Read::Alias), Read::Alias) => Read::Alias,
            // An alias and a read of names in one module: take everything.
            (Some(_), _) => Read::All,
            (None, add) => add,
        };
        out.insert(i, merged);
    };
    for (i, request) in record.requests.iter().enumerate() {
        if !matches!(request.kind, RequestKind::Static | RequestKind::Require) {
            all(&mut out, i);
        }
    }
    // JSX turns into calls of the runtime's functions, which the source never names.
    if let Some(i) = record.jsx_runtime {
        merge(&mut out, i, Read::Names(["jsx", "jsxs", "jsxDEV", "Fragment"].map(String::from).to_vec()));
    }
    // The parts of `export ... from` and `export *`.
    for e in &record.exports {
        if let ExportSource::Indirect { request, .. } = &e.source {
            all(&mut out, *request);
        }
    }
    for &i in &record.star_exports {
        all(&mut out, i);
    }
    // Without a `require` or a default import nothing below looks at the tree.
    if !record.requests.iter().any(|r| r.kind == RequestKind::Require) && !record.imports.iter().any(|e| matches!(e.name, ImportName::Default)) {
        for entry in &record.imports {
            match &entry.name {
                ImportName::Named(name) => merge(&mut out, entry.request, Read::Names(vec![name.clone()])),
                _ => all(&mut out, entry.request),
            }
        }
        return out;
    }
    // A `require` that is not a plain call may read any of them, and then only the default imports are left to look at: in a very long module the
    // table of parents takes far longer than finding that one.
    if !record.imports.iter().any(|e| matches!(e.name, ImportName::Default)) && require_escapes(ast, sem) {
        for entry in &record.imports {
            match &entry.name {
                ImportName::Named(name) => merge(&mut out, entry.request, Read::Names(vec![name.clone()])),
                _ => all(&mut out, entry.request),
            }
        }
        for (i, request) in record.requests.iter().enumerate() {
            if request.kind == RequestKind::Require {
                all(&mut out, i);
            }
        }
        return out;
    }
    let tree = looked.tree.get_or_init(|| Tree::new(ast));
    // The references to the names the module binds, found once.
    let refs = || looked.refs.get_or_init(|| Refs::new(ast, sem));
    let in_cut = |n: NodeId| cut(ast[n].span.start);
    // `import`s.
    for entry in &record.imports {
        match &entry.name {
            ImportName::Named(name) => merge(&mut out, entry.request, Read::Names(vec![name.clone()])),
            ImportName::Default => match names_read(tree, sem, refs(), entry.local, &HashSet::default(), &in_cut) {
                Some(names) => merge(&mut out, entry.request, Read::Object(names)),
                None => all(&mut out, entry.request),
            },
            ImportName::Namespace => all(&mut out, entry.request),
        }
    }
    // `require("x")`.
    let mut by_request: HashMap<usize, ()> = HashMap::default();
    let mut escapes = false;
    let mut requires: Vec<NodeId> = sem.unresolved().iter().copied().filter(|&n| is_global(ast, sem, n, "require")).collect();
    requires.sort_unstable_by_key(|n| n.index());
    for name in requires {
        // Only `require("x")` is understood.
        match tree.up(name).filter(|&p| matches!(ast[p].kind, NodeKind::Call { callee, .. } if callee == name) && require_call(ast, sem, p).is_some()) {
            None => escapes = true,
            Some(n) => {
                let Some(spec) = require_call(ast, sem, n) else { continue };
                let Some(request) = record.request_index(spec, RequestKind::Require) else { continue };
                by_request.insert(request, ());
                if cut(ast[n].span.start) {
                    merge(&mut out, request, Read::Names(Vec::new()));
                    continue;
                }
                let Some(p) = tree.up(n) else {
                    all(&mut out, request);
                    continue;
                };
                match ast[p].kind {
                    NodeKind::Member { object, .. } if object == n => match static_member(ast, p) {
                        Some((_, name)) => merge(&mut out, request, Read::Names(vec![name.to_string()])),
                        None => all(&mut out, request),
                    },
                    NodeKind::ExprStmt(_) => merge(&mut out, request, Read::Names(Vec::new())),
                    NodeKind::VarDeclarator { target, init: Some(init) } if init == n && matches!(ast[target].kind, NodeKind::BindingIdent(_)) => match sem.symbol_of(target).and_then(|s| names_read(tree, sem, refs(), s, &HashSet::default(), &in_cut)) {
                        Some(names) => merge(&mut out, request, Read::Object(names)),
                        None => all(&mut out, request),
                    },
                    NodeKind::Assign { op: AssignOp::Assign, target, value } if value == n => {
                        if static_member(ast, target).is_some_and(|(o, name)| name == "exports" && is_global(ast, sem, o, "module")) {
                            merge(&mut out, request, Read::Alias);
                        } else if let (NodeKind::Ident(_), Some(s)) = (ast[target].kind, sem.symbol_of(target)) {
                            // `x = require("y")` in more than one place binds the same name: all the places are what the name is.
                            let defs: HashSet<NodeId> = refs().of(ast, s).filter(|&r| tree.up(r).is_some_and(|a| matches!(ast[a].kind, NodeKind::Assign { target: t, value, .. } if t == r && require_call(ast, sem, value).is_some()))).collect();
                            match names_read(tree, sem, refs(), s, &defs, &in_cut) {
                                Some(names) => merge(&mut out, request, Read::Object(names)),
                                None => all(&mut out, request),
                            }
                        } else {
                            all(&mut out, request);
                        }
                    }
                    _ => all(&mut out, request),
                }
            }
        }
    }
    if escapes {
        for (i, request) in record.requests.iter().enumerate() {
            if request.kind == RequestKind::Require {
                all(&mut out, i);
            }
        }
    }
    // A request that is made some way that is not looked at: everything.
    for (i, request) in record.requests.iter().enumerate() {
        if request.kind == RequestKind::Require && !by_request.contains_key(&i) {
            out.entry(i).or_insert(Read::All);
        }
    }
    out
}

/// The statements to cut from the CommonJS modules of the bundle. `included` says which modules are in it.
pub fn plan(graph: &Graph, included: &(dyn Fn(ModuleId) -> bool + Sync)) -> Cuts {
    let n = graph.modules.len();
    // Only CommonJS modules are cut: most programs of ES modules end here.
    let may_be_cut = |m: &Module| m.kind == ModuleKind::CommonJs && included(m.id) && !graph.entries.contains(&m.id);
    if !graph.modules.iter().any(may_be_cut) {
        return Cuts::default();
    }
    // What a module reads is of interest only where it imports one of them.
    let imports_commonjs = |m: &Module| m.edges.iter().any(|e| matches!(e, Edge::Module(t) if graph.module(*t).kind == ModuleKind::CommonJs && included(*t)));
    // What each module has to cut and what each reads, for the first round, are looked for side by side: one big module is most of some programs.
    enum Found<'g> {
        Facts(usize, Arc<Facts>),
        Reads(usize, Arc<Reads>, Box<Looked<'g>>),
    }
    let mut work: Vec<(&Module, bool)> = Vec::new();
    for m in &graph.modules {
        work.extend(may_be_cut(m).then_some((m, true)));
        work.extend((included(m.id) && imports_commonjs(m)).then_some((m, false)));
    }
    let one = |k: usize| match work[k] {
        (m, true) => Found::Facts(m.id.index(), if graph.keeps_modules { m.memo.exports.facts.get_or_init(|| Arc::new(facts(m))).clone() } else { Arc::new(facts(m)) }),
        (m, false) => {
            let looked = Box::<Looked>::default();
            Found::Reads(m.id.index(), reads_without(graph, m, &looked, &[]), looked)
        }
    };
    let bytes = work.iter().map(|(m, _)| m.source.len()).sum();
    let found: Vec<Found> = if crate::par::worth_it(work.len(), bytes) { crate::par::map_big_first(work.len(), |k| work[k].0.source.len(), one) } else { (0..work.len()).map(one).collect() };
    let mut facts_of: Vec<Option<Arc<Facts>>> = (0..n).map(|_| None).collect();
    let mut reads_of: Vec<Option<Arc<Reads>>> = (0..n).map(|_| None).collect();
    let mut looked_at: Vec<Option<Box<Looked>>> = (0..n).map(|_| None).collect();
    for f in found {
        match f {
            Found::Facts(i, facts) => facts_of[i] = Some(facts),
            Found::Reads(i, reads, looked) => {
                reads_of[i] = Some(reads);
                looked_at[i] = Some(looked);
            }
        }
    }
    // Does `exports.__esModule` possibly make the default import of the module something other than its exports?
    fn esm_marker(graph: &Graph, facts_of: &[Option<Arc<Facts>>], id: ModuleId, seen: &mut Vec<ModuleId>) -> bool {
        if seen.contains(&id) {
            return true;
        }
        seen.push(id);
        let Some(f) = facts_of[id.index()].as_ref() else { return true };
        if !f.understood || f.esm_marker {
            return true;
        }
        let module = graph.module(id);
        f.aliases.iter().any(|spec| match module.record.request_index(spec, RequestKind::Require).map(|i| &module.edges[i]) {
            Some(Edge::Module(t)) => esm_marker(graph, facts_of, *t, seen),
            _ => true,
        })
    }
    let mut cuts: Cuts = HashMap::default();
    // Each round finds what is read, leaving out the reads in the statements the last round cut, and what to cut from that.
    for _ in 0..8 {
        let mut used: Vec<Used> = (0..n).map(|_| Used::Names(BTreeSet::new())).collect();
        for &e in &graph.entries {
            used[e.index()] = Used::All;
        }
        let mut aliases: Vec<(ModuleId, ModuleId)> = Vec::new();
        for m in &graph.modules {
            let Some(read) = &reads_of[m.id.index()] else { continue };
            for (i, edge) in m.edges.iter().enumerate() {
                let Edge::Module(t) = edge else { continue };
                if graph.module(*t).kind != ModuleKind::CommonJs || !included(*t) {
                    continue;
                }
                match read.get(&i) {
                    None => {}
                    Some(Read::All) => {
                        used[t.index()] = Used::All;
                    }
                    Some(Read::Names(names)) => {
                        used[t.index()].add(&Used::Names(names.iter().cloned().collect()));
                    }
                    Some(Read::Object(names)) => {
                        // The default is the exports object only when `__esModule` is not set anywhere it comes from.
                        if esm_marker(graph, &facts_of, *t, &mut Vec::new()) && !matches!(m.kind, ModuleKind::CommonJs) {
                            used[t.index()] = Used::All;
                        } else {
                            used[t.index()].add(&Used::Names(names.iter().cloned().collect()));
                        }
                    }
                    Some(Read::Alias) => aliases.push((m.id, *t)),
                }
            }
        }
        // `module.exports = require("y")`: what is read of the module is read of `y`.
        loop {
            let mut changed = false;
            for &(from, to) in &aliases {
                let add = used[from.index()].clone();
                changed |= used[to.index()].add(&add);
            }
            if !changed {
                break;
            }
        }
        let mut next: Cuts = HashMap::default();
        for m in &graph.modules {
            let (Some(f), Used::Names(names)) = (&facts_of[m.id.index()], &used[m.id.index()]) else { continue };
            if !f.understood || !f.aliases.is_empty() {
                continue;
            }
            let spans: Vec<(u32, u32)> = f.candidates.iter().filter(|c| !names.contains(&c.name) && c.name != "default").map(|c| c.span).collect();
            if !spans.is_empty() {
                next.insert(m.id, spans);
            }
        }
        if next == cuts {
            break;
        }
        // What a module reads is another only where what is cut from it is.
        for m in &graph.modules {
            let Some(looked) = looked_at[m.id.index()].as_deref() else { continue };
            if next.get(&m.id) != cuts.get(&m.id) {
                reads_of[m.id.index()] = Some(reads_without(graph, m, looked, next.get(&m.id).map_or(&[], |spans| spans)));
            }
        }
        cuts = next;
    }
    cuts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::{ParseOptions, parse};

    const TEXT: &str = "var a = require('a'), b; b = require('b'); exports.x = a.x; module.exports = { a, module, b: [a, b, (a)] };
        function f(a, { b = a, c: d }) { a.b.c(d, b, ...a); for (const a of b) if (a) module.exports[a] = `${a}${b}`; return () => ({ a, b, exports }); }
        class K extends a.Base { [b] = a; static m(module) { return module.exports; } } export_: while (a) { b++; break export_; } typeof module !== 'undefined' && (module.exports = f);";

    #[test]
    fn parents_found_from_the_root_are_the_ones_of_the_table() {
        let parsed = parse(TEXT, ParseOptions::new(false)).expect("parses");
        let ast = &parsed.ast;
        let tree = Tree::new(ast);
        let mut found = 0;
        for &n in parsed.semantic.unresolved() {
            if let Some((parent, above)) = parents_of(ast, n) {
                assert_eq!((Some(parent), above), (tree.up(n), tree.up(parent)), "{:?}", ast[n].span);
                found += 1;
            }
        }
        assert!(found >= 6, "{found} found");
    }

    /// In every file of the fixtures: a parent found close by is the one the table has.
    #[test]
    fn parents_found_close_by_are_the_ones_of_the_table() {
        let mut folders = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures"))];
        let (mut near, mut all) = (0, 0);
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                if !path.extension().is_some_and(|e| e == "js" || e == "mjs" || e == "cjs") {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&path) else { continue };
                let Ok(parsed) = parse(&text, ParseOptions::new(true)).or_else(|_| parse(&text, ParseOptions::new(false))) else { continue };
                let tree = Tree::new(&parsed.ast);
                for i in 1..=parsed.ast.node_count() {
                    let n = parsed.ast.node_id(i);
                    all += 1;
                    if let Some(p) = tree.near(n) {
                        assert_eq!(Some(p), tree.table()[i], "{}: {:?}", path.display(), parsed.ast[n]);
                        near += 1;
                    }
                }
            }
        }
        assert!(near > 1000 && near * 10 > all * 8, "{near} of {all}");
    }

    /// `this_in_assigned`, by going up from each `this`.
    fn this_in_assigned_slowly(ast: &Ast) -> bool {
        let tree = Tree::new(ast);
        let plain = |f: NodeId| matches!(ast[f].kind, NodeKind::Function { .. }) && !ast[f].has(flags::ARROW);
        Ast::numbered(0..ast.node_count()).filter(|&n| matches!(ast[n].kind, NodeKind::This)).any(|n| {
            let up = |n: NodeId| tree.table()[n.index()];
            let Some(function) = std::iter::successors(up(n), |&p| up(p)).find(|&p| plain(p)) else { return true };
            up(function).is_some_and(|a| matches!(ast[a].kind, NodeKind::Assign { value, .. } if value == function) && up(a).is_some_and(|s| matches!(ast[s].kind, NodeKind::ExprStmt(_))))
        })
    }

    #[test]
    fn this_in_an_assigned_function_is_found() {
        let cases = [
            ("exports.a = function () { return this.b; };", true),
            ("exports.a = function () { return () => this.b; };", true),
            ("exports.a = function () { function f() { return this; } };", false),
            ("exports.a = function () { class K { x = this.y; } };", true),
            ("exports.a = function () { class K { m() { return this; } } };", false),
            ("exports.a = (function () { return this; })();", false),
            ("var a = function () { return this; };", false),
            ("exports.a = function (b = this) {};", true),
            ("exports.a = () => this;", true),
            ("exports.a = function () { var o = { f: function () { this.x; }, g: this }; };", true),
            ("function K() { this.x = 1; } K.prototype.f = function () { return 1; };", false),
        ];
        for (text, expected) in cases {
            let ast = parse(text, ParseOptions::new(false)).expect("parses").ast;
            assert_eq!((this_in_assigned(&ast), this_in_assigned_slowly(&ast)), (expected, expected), "{text}");
        }
        let mut folders = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures"))];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|e| e == "js" || e == "mjs" || e == "cjs") {
                    let Ok(text) = std::fs::read_to_string(&path) else { continue };
                    let Ok(parsed) = parse(&text, ParseOptions::new(true)).or_else(|_| parse(&text, ParseOptions::new(false))) else { continue };
                    assert_eq!(this_in_assigned(&parsed.ast), this_in_assigned_slowly(&parsed.ast), "{}", path.display());
                }
            }
        }
    }

    #[test]
    fn a_require_that_is_not_a_plain_call_is_found() {
        for (text, expected) in [("require('a').b; f(require('c'))", false), ("require('a'); f(require)", true), ("require(name)", true), ("typeof require", true), ("function g(require) { require(name); }", false), ("x = { require }", true)] {
            let parsed = parse(text, ParseOptions::new(false)).expect("parses");
            // A shorthand property may not be decided here; what is said to escape has to.
            let found = require_escapes(&parsed.ast, &parsed.semantic);
            assert!(found == expected || (text.contains('{') && !found), "{text}");
        }
    }

    #[test]
    fn references_are_listed_in_order() {
        let parsed = parse(TEXT, ParseOptions::new(false)).expect("parses");
        let (ast, sem) = (&parsed.ast, &parsed.semantic);
        let refs = Refs::new(ast, sem);
        let mut total = 0;
        for (symbol, _) in sem.symbols() {
            let expected: Vec<NodeId> = (1..=ast.node_count()).map(|i| ast.node_id(i)).filter(|&n| matches!(ast[n].kind, NodeKind::Ident(_)) && sem.symbol_of(n) == Some(symbol)).collect();
            assert_eq!(refs.of(ast, symbol).collect::<Vec<_>>(), expected);
            total += expected.len();
        }
        assert!(total > 15, "{total} references");
    }
}
