//! Objects that nothing writes: `const config = { debug: false, onError: null }` that every module only reads as `config.debug`.
//!
//! A library keeps its settings in one object that other modules import and read. When no code in the bundle writes to the object, passes it
//! on, spreads it or exports it out of the bundle, a read of a property whose value is `false`, `null` or `undefined` is that value. The
//! reads become the values, the branches they decide are known (`if (config.debug) { ... }`), and the shaker does not count what only those
//! branches use. Rollup does this, and it is where much of its lead on RxJS comes from (`config.useDeprecatedSynchronousErrorHandling`).
//!
//! A declaration is a candidate when it is `var`, `let` or `const` at the top of an ES module, names one plain binding that is written only by
//! its initializer, and the initializer is an object literal of plain properties (no spread, accessor, computed key or `__proto__`, no key
//! twice). It stays one when every reference to the name, here and through the imports that lead to it, is `name.prop` or `name["prop"]` read
//! as a value: not assigned, updated or deleted, and the name is not exported out of the bundle, read by `eval`, or reached by `with`. A
//! property may be called as `name.prop()` when it is a function written in the object that uses neither `this` nor `super`.
//!
//! The same goes for a constant that a module imports: `import { DEV } from "./env.js"` where `env.js` says `export const DEV = false`, or
//! passes on another module's `export default false`. It is `false`, `true`, `null` or `undefined` once its module has run, which is before the
//! importer does unless both are in a cycle of imports. `if (DEV) { ... }` then uses nothing.
//!
//! A `let` or `const` of any scope that nothing assigns after its declaration is its value in the same way, where it is declared
//! (`let invalid = false` in a component that never sets it). It cannot be read before the declaration has run.
//!
//! The same again for a `let` whose every other write is in statements that tree shaking leaves out (`settle`): Svelte's `current_renderer` is
//! `null` in a page, as `push_renderer`, which sets it, is called only behind a flag that is off. That is known once the program has been
//! shaken, so what comes of it needs another round.
//!
//! The result is a table by module and symbol (the declaration's, and each import that leads to it) to the properties with a value that can be
//! written in place of the read.

use std::borrow::Cow;
use crate::ast::{Ast, NodeId, NodeKind, PropKind, VarKind, flags};
use crate::define::{Const, Defines};
use crate::graph::{Edge, Graph, ModuleId, ModuleKind};
use crate::link::{Binding, Linked, exported_bindings};
use crate::module::{ExportSource, ImportName, RequestKind};
use crate::semantic::{Semantic, SymbolId, SymbolKind, scope_flags, symbol_flags};
use crate::fxhash::{FastMap as HashMap, FastSet as HashSet};
use std::sync::Arc;

/// The properties of one object with a value that is known, by property name. For an imported constant: its value, by the name `ITSELF`.
pub type Props = HashMap<String, Const>;
/// See `Props`: not something a property is called.
pub const ITSELF: &str = "\0itself";
/// By symbol of a module.
pub type ModuleTable = HashMap<SymbolId, Props>;

/// The frozen objects of a bundle, by module (the tables are shared with the per-module definitions that read them).
#[derive(Debug, Default)]
pub struct Frozen {
    pub modules: Vec<Arc<ModuleTable>>,
    /// What may turn out to be constant when the program has been shaken.
    late: Arc<Vec<(ModuleId, Late)>>,
    /// Which of `late` are taken to be constant in `modules`.
    settled: Vec<usize>,
}

/// A `let` at the top of a module that begins as a constant and is assigned in functions of the module.
#[derive(Clone, Debug)]
struct Late {
    symbol: SymbolId,
    value: Const,
    /// The statements at the top of the module that assign it, besides its declaration.
    by: Vec<NodeId>,
}

/// Which variables were taken to be constant in the last build of a graph, for the next to begin with.
pub type Settled = Vec<(ModuleId, SymbolId, Const)>;

impl Frozen {
    /// Whether any module has a frozen object.
    pub fn is_empty(&self) -> bool {
        self.modules.iter().all(|m| m.is_empty())
    }

    /// The table of a module, when it has one.
    pub fn of(&self, module: ModuleId) -> Option<&Arc<ModuleTable>> {
        self.modules.get(module.index()).filter(|m| !m.is_empty())
    }
}

/// Values that can be written where `name.prop` was read without a change of meaning in front of `.`, `(` or `[`.
fn replaceable(value: &Const) -> bool {
    matches!(value, Const::Undefined | Const::Null | Const::Bool(_))
}

/// The property a member expression reads: `a.b` or `a["b"]`.
pub fn member_name<'a>(ast: &'a Ast, member: NodeId) -> Option<&'a str> {
    let NodeKind::Member { prop, .. } = ast[member].kind else { return None };
    if ast[member].has(flags::OPTIONAL) {
        return None;
    }
    match ast[prop].kind {
        NodeKind::PropName(a) if !ast[member].has(flags::COMPUTED) => Some(ast.atom(a)),
        NodeKind::Str(a) if ast[member].has(flags::COMPUTED) => Some(ast.atom(a)),
        _ => None,
    }
}

/// The property a member expression reads, `a.b`, `a["b"]` or `a?.b`.
pub fn member_name_any<'a>(ast: &'a Ast, member: NodeId) -> Option<&'a str> {
    let NodeKind::Member { prop, .. } = ast[member].kind else { return None };
    match ast[prop].kind {
        NodeKind::PropName(a) if !ast[member].has(flags::COMPUTED) => Some(ast.atom(a)),
        NodeKind::Str(a) if ast[member].has(flags::COMPUTED) => Some(ast.atom(a)),
        _ => None,
    }
}

struct Candidate {
    props: Props,
    /// The properties that may be called: functions written in the object that cannot reach it through their receiver.
    callable: HashSet<String>,
    bad: bool,
}

/// The properties of the object literal `init` when it is plain, with the ones whose value is known.
fn plain_object(ast: &Ast, sem: &Semantic, init: NodeId) -> Option<(Props, HashSet<String>)> {
    let NodeKind::Object(list) = ast[init].kind else { return None };
    let mut seen: HashSet<&str> = HashSet::default();
    let mut props = Props::default();
    let mut values = Vec::new();
    for &p in ast.list(list) {
        let NodeKind::Property { key, value, kind: PropKind::Init | PropKind::Method } = ast[p].kind else { return None };
        if ast[p].has(flags::COMPUTED) {
            return None;
        }
        let name = match ast[key].kind {
            NodeKind::PropName(a) | NodeKind::Str(a) if !ast.lossy(a) => ast.atom(a),
            _ => return None,
        };
        if name == "__proto__" || !seen.insert(name) {
            return None;
        }
        values.push((name, value));
        if let Some(c) = Defines::default().eval(ast, sem, value).filter(replaceable) {
            if !ast[p].has(flags::SHORTHAND) {
                props.insert(name.to_string(), c);
            }
        }
    }
    // Looking through the functions is only worth it for an object that has a value to give.
    let callable = if props.is_empty() { HashSet::default() } else { values.into_iter().filter(|&(_, v)| ignores_receiver(ast, v)).map(|(n, _)| n.to_string()).collect() };
    Some((props, callable))
}

/// Whether `value` is a function that does the same whatever it is called on: an arrow function, or a function that mentions neither `this`
/// nor `super` anywhere in it.
fn ignores_receiver(ast: &Ast, value: NodeId) -> bool {
    if !matches!(ast[value].kind, NodeKind::Function { .. }) {
        return false;
    }
    if ast[value].has(flags::ARROW) {
        return true;
    }
    let mut stack = vec![value];
    while let Some(n) = stack.pop() {
        if matches!(ast[n].kind, NodeKind::This | NodeKind::Super) {
            return false;
        }
        ast.for_each_child(n, |child| stack.push(child));
    }
    true
}

/// The plain objects at the top level of a module that nothing assigns again and that have a value to give.
fn objects(parsed: &crate::parser::Parsed) -> Objects {
    let mut found = Vec::new();
    let (ast, sem) = (&parsed.ast, &parsed.semantic);
    let NodeKind::Program(body) = ast[ast.root].kind else { return found };
    for &stmt in ast.list(body) {
        let declaration = match ast[stmt].kind {
            NodeKind::ExportNamed(export) => ast.export(export).decl.unwrap_or(stmt),
            _ => stmt,
        };
        let NodeKind::VarDecl { decls, .. } = ast[declaration].kind else { continue };
        for &d in ast.list(decls) {
            let NodeKind::VarDeclarator { target, init: Some(init) } = ast[d].kind else { continue };
            if !matches!(ast[target].kind, NodeKind::BindingIdent(_)) {
                continue;
            }
            let Some(symbol) = sem.symbol_of(target) else { continue };
            let s = sem.symbol(symbol);
            if !matches!(s.kind, SymbolKind::Var | SymbolKind::Let | SymbolKind::Const) || s.writes != 1 || s.flags & symbol_flags::DYNAMIC != 0 || sem.scope(s.scope).flags & scope_flags::HAS_EVAL != 0 {
                continue;
            }
            let Some((props, callable)) = plain_object(ast, sem, init) else { continue };
            if props.is_empty() {
                continue;
            }
            found.push((symbol, props, callable));
        }
    }
    found
}

/// What another module can import and that is always the same: a variable, or the value of `export default`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Named {
    Symbol(SymbolId),
    Default(NodeId),
}
type Constants = Vec<(Named, Const, bool)>;
type Own = Vec<(SymbolId, Const)>;
/// What was found in a module, and the definitions it was found with.
type InModule = (String, Constants, Vec<Switch>, Own, Vec<Late>);

/// Files with fewer nodes than this are looked through by one thread.
const MANY_NODES: usize = 32 * 1024;

/// The `let`s and `const`s of a module, in any scope, that have one constant value.
fn own_constants(tree: &crate::parser::Parsed, defines: &Defines) -> Own {
    let (ast, sem) = (&tree.ast, &tree.semantic);
    enum Found {
        Constant(NodeId, SymbolId, Const),
        /// What `for (let x of all)` declares has no value of its own there.
        Loop(NodeId),
    }
    let found = crate::par::gather(ast.node_count(), MANY_NODES, |range| {
        let mut found = Vec::new();
        for n in range.map(|i| ast.node_id(i + 1)) {
            match ast[n].kind {
                NodeKind::ForIn { left, .. } | NodeKind::ForOf { left, .. } => found.push(Found::Loop(left)),
                NodeKind::VarDecl { kind: VarKind::Let | VarKind::Const, decls } => {
                    for &d in ast.list(decls) {
                        let NodeKind::VarDeclarator { target, init } = ast[d].kind else { continue };
                        // Nearly every initializer is something else: only what can be one of these values is worked out.
                        if init.is_some_and(|i| !matches!(ast[i].kind, NodeKind::Bool(_) | NodeKind::Null | NodeKind::Ident(_) | NodeKind::Member { .. } | NodeKind::Unary { .. } | NodeKind::Binary { .. })) {
                            continue;
                        }
                        let Some(symbol) = matches!(ast[target].kind, NodeKind::BindingIdent(_)).then(|| sem.symbol_of(target)).flatten() else { continue };
                        let s = sem.symbol(symbol);
                        if s.reads == 0 || s.writes != init.is_some() as u32 || s.flags & symbol_flags::DYNAMIC != 0 || sem.scope(s.scope).flags & scope_flags::HAS_EVAL != 0 {
                            continue;
                        }
                        let value = match init {
                            Some(init) => defines.eval(ast, sem, init).filter(replaceable),
                            None => Some(Const::Undefined),
                        };
                        found.extend(value.map(|value| Found::Constant(n, symbol, value)));
                    }
                }
                _ => {}
            }
        }
        found
    });
    let loops: HashSet<NodeId> = found.iter().filter_map(|f| if let Found::Loop(left) = f { Some(*left) } else { None }).collect();
    found.into_iter().filter_map(|f| if let Found::Constant(of, symbol, value) = f { (!loops.contains(&of)).then_some((symbol, value)) } else { None }).collect()
}

/// The constants a module exports, or may (which names leave it is the linker's to say).
fn constants(module: &crate::graph::Module, tree: &crate::parser::Parsed, defines: &Defines) -> Constants {
    let mut found = Vec::new();
    let (ast, sem) = (&tree.ast, &tree.semantic);
    let NodeKind::Program(body) = ast[ast.root].kind else { return found };
    if module.record.exports.is_empty() || sem.scope(sem.root_scope()).flags & scope_flags::HAS_EVAL != 0 {
        return found;
    }
    let value = |node: NodeId| defines.eval(ast, sem, node).filter(replaceable);
    for export in &module.record.exports {
        if let ExportSource::DefaultValue(node) = export.source {
            found.extend(value(node).map(|v| (Named::Default(node), v, false)));
        }
    }
    for &stmt in ast.list(body) {
        let declaration = match ast[stmt].kind {
            NodeKind::ExportNamed(export) => ast.export(export).decl.unwrap_or(stmt),
            _ => stmt,
        };
        let NodeKind::VarDecl { decls, .. } = ast[declaration].kind else { continue };
        for &d in ast.list(decls) {
            let NodeKind::VarDeclarator { target, init: Some(init) } = ast[d].kind else { continue };
            let Some(symbol) = matches!(ast[target].kind, NodeKind::BindingIdent(_)).then(|| sem.symbol_of(target)).flatten() else { continue };
            let s = sem.symbol(symbol);
            if s.writes == 1 && s.flags & symbol_flags::DYNAMIC == 0 {
                found.extend(value(init).map(|v| (Named::Symbol(symbol), v, matches!(s.kind, SymbolKind::Let | SymbolKind::Const))));
            }
        }
    }
    found
}

/// The switches whose functions no module imports, and that do not leave the bundle.
fn never_switched(graph: &Graph, linked: &Linked, maybe: Vec<(ModuleId, Switch)>) -> Vec<(ModuleId, Switch)> {
    if maybe.is_empty() {
        return maybe;
    }
    let mut called: HashMap<(ModuleId, SymbolId), bool> = maybe.iter().flat_map(|(m, s)| s.by.iter().map(|&f| ((*m, f), false))).collect();
    for binding in linked.links.imports.iter().flat_map(|imports| imports.values()) {
        if let Binding::Symbol { module, symbol } = binding {
            if let Some(called) = called.get_mut(&(*module, *symbol)) {
                *called = true;
            }
        }
    }
    for name in leaving(graph, &called, &exposed(graph)) {
        called.insert(name, true);
    }
    maybe.into_iter().filter(|(m, s)| s.by.iter().all(|&f| !called[&(*m, f)])).collect()
}

/// Puts the constants that each module imports into its table.
fn add_constants(graph: &Graph, linked: &Linked, found: Vec<Option<Arc<InModule>>>, tables: &mut [ModuleTable]) {
    // With whether it is a `let` or `const`.
    let mut known: HashMap<(ModuleId, Named), (Const, bool)> = HashMap::default();
    let mut maybe: Vec<(ModuleId, Switch)> = Vec::new();
    let itself = |value: Const| -> Props { std::iter::once((ITSELF.to_string(), value)).collect() };
    for (module, found) in graph.modules.iter().zip(&found) {
        let Some((_, found, switches, own, _)) = found.as_deref() else { continue };
        tables[module.id.index()].extend(own.iter().map(|(symbol, value)| (*symbol, itself(value.clone()))));
        known.extend(found.iter().map(|(name, value, lexical)| ((module.id, *name), (value.clone(), *lexical))));
        maybe.extend(switches.iter().map(|s| (module.id, s.clone())));
    }
    for (module, switch) in never_switched(graph, linked, maybe) {
        // (A `let` is not there to be read before its declaration has run, so what the module itself reads is the value too.)
        tables[module.index()].insert(switch.symbol, itself(switch.value.clone()));
        known.insert((module, Named::Symbol(switch.symbol)), (switch.value, true));
    }
    if known.is_empty() {
        return;
    }
    let (component, _) = crate::topconst::components(graph);
    for (m, imports) in linked.links.imports.iter().enumerate() {
        for (&symbol, binding) in imports {
            let (at, name) = match *binding {
                Binding::Symbol { module, symbol } => (module, Named::Symbol(symbol)),
                Binding::DefaultValue { module, node } => (module, Named::Default(node)),
                _ => continue,
            };
            // A module of the cycle may run before the constant is there. (A `let` or `const` cannot be read then: that is an error.)
            if let Some((value, _)) = known.get(&(at, name)).filter(|(_, lexical)| *lexical || component[m] != component[at.index()]) {
                tables[m].insert(symbol, itself(value.clone()));
            }
        }
    }
}

/// A variable with a constant value that is assigned again only in functions at the top level that their module does not use: when no other
/// module does either, nothing ever assigns it. (Svelte's `async_mode_flag`, which only `enable_async_mode_flag()` changes.)
#[derive(Clone)]
struct Switch {
    symbol: SymbolId,
    value: Const,
    /// The functions that assign it.
    by: Vec<SymbolId>,
}

/// The switches of a module.
fn switches(tree: &crate::parser::Parsed, defines: &Defines) -> Vec<Switch> {
    let (ast, sem) = (&tree.ast, &tree.semantic);
    let NodeKind::Program(body) = ast[ast.root].kind else { return Vec::new() };
    if sem.scope(sem.root_scope()).flags & scope_flags::HAS_EVAL != 0 {
        return Vec::new();
    }
    let inner = |stmt: NodeId| match ast[stmt].kind {
        NodeKind::ExportNamed(export) => ast.export(export).decl.unwrap_or(stmt),
        _ => stmt,
    };
    // Only what nothing in the module calls is looked through, which is little. (A function nothing exports is dead code of the module's own.)
    let mut idle: Vec<(SymbolId, NodeId)> = Vec::new();
    for &stmt in ast.list(body) {
        let function = inner(stmt);
        if let NodeKind::Function { name: Some(name), .. } = ast[function].kind {
            if let Some(symbol) = sem.symbol_of(name).filter(|&s| ast[function].has(flags::DECL) && sem.symbol(s).reads == 0 && sem.symbol(s).writes <= 1) {
                idle.push((symbol, function));
            }
        }
        let NodeKind::VarDecl { decls, .. } = ast[function].kind else { continue };
        for &d in ast.list(decls) {
            let NodeKind::VarDeclarator { target, init: Some(init) } = ast[d].kind else { continue };
            if let (NodeKind::Function { .. }, Some(symbol)) = (ast[init].kind, sem.symbol_of(target)) {
                if matches!(ast[target].kind, NodeKind::BindingIdent(_)) && sem.symbol(symbol).reads == 0 && sem.symbol(symbol).writes == 1 {
                    idle.push((symbol, init));
                }
            }
        }
    }
    if idle.is_empty() {
        return Vec::new();
    }
    let mut writes: HashMap<SymbolId, Vec<SymbolId>> = HashMap::default();
    for (name, function) in idle {
        let mut stack = vec![function];
        while let Some(n) = stack.pop() {
            if matches!(ast[n].kind, NodeKind::Ident(_)) && ast[n].has(flags::ASSIGNED) {
                if let Some(symbol) = sem.symbol_of(n).filter(|&s| sem.symbol(s).scope == sem.root_scope()) {
                    writes.entry(symbol).or_default().push(name);
                }
            }
            ast.for_each_child(n, |child| stack.push(child));
        }
    }
    if writes.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for &stmt in ast.list(body) {
        let NodeKind::VarDecl { decls, .. } = ast[inner(stmt)].kind else { continue };
        for &d in ast.list(decls) {
            let NodeKind::VarDeclarator { target, init } = ast[d].kind else { continue };
            let Some(symbol) = matches!(ast[target].kind, NodeKind::BindingIdent(_)).then(|| sem.symbol_of(target)).flatten() else { continue };
            let Some(by) = writes.get(&symbol) else { continue };
            let s = sem.symbol(symbol);
            // (Its declaration is a write when it has a value.)
            if s.kind != SymbolKind::Let || s.writes as usize != by.len() + init.is_some() as usize || s.flags & symbol_flags::DYNAMIC != 0 {
                continue;
            }
            let value = match init {
                Some(init) => defines.eval(ast, sem, init).filter(replaceable),
                None => Some(Const::Undefined),
            };
            found.extend(value.map(|value| Switch { symbol, value, by: by.clone() }));
        }
    }
    found
}

/// The variables of a module that are constant if some of its statements are not in the bundle.
fn late(tree: &crate::parser::Parsed, defines: &Defines) -> Vec<Late> {
    let (ast, sem) = (&tree.ast, &tree.semantic);
    let NodeKind::Program(body) = ast[ast.root].kind else { return Vec::new() };
    if sem.scope(sem.root_scope()).flags & scope_flags::HAS_EVAL != 0 {
        return Vec::new();
    }
    let mut found: Vec<Late> = Vec::new();
    // Whether the declaration is a write.
    let mut declared: Vec<u32> = Vec::new();
    for &stmt in ast.list(body) {
        let declaration = match ast[stmt].kind {
            NodeKind::ExportNamed(export) => ast.export(export).decl.unwrap_or(stmt),
            _ => stmt,
        };
        let NodeKind::VarDecl { kind: VarKind::Let, decls } = ast[declaration].kind else { continue };
        for &d in ast.list(decls) {
            let NodeKind::VarDeclarator { target, init } = ast[d].kind else { continue };
            let Some(symbol) = matches!(ast[target].kind, NodeKind::BindingIdent(_)).then(|| sem.symbol_of(target)).flatten() else { continue };
            let s = sem.symbol(symbol);
            if s.writes <= init.is_some() as u32 || s.flags & symbol_flags::DYNAMIC != 0 {
                continue;
            }
            let value = match init {
                Some(init) => defines.eval(ast, sem, init).filter(replaceable),
                None => Some(Const::Undefined),
            };
            if let Some(value) = value {
                found.push(Late { symbol, value, by: Vec::new() });
                declared.push(init.is_some() as u32);
            }
        }
    }
    if found.is_empty() {
        return found;
    }
    let of: HashMap<SymbolId, usize> = found.iter().enumerate().map(|(i, l)| (l.symbol, i)).collect();
    let stmts = ast.list(body);
    let writes = crate::par::gather(ast.node_count(), MANY_NODES, |range| {
        let ids = range.map(|i| ast.node_id(i + 1)).filter(|&n| matches!(ast[n].kind, NodeKind::Ident(_)) && ast[n].has(flags::ASSIGNED));
        ids.filter_map(|n| Some((*of.get(&sem.symbol_of(n)?)?, n))).collect()
    });
    let mut counted = vec![0u32; found.len()];
    for (at, n) in writes {
        let start = ast[n].span.start;
        let after = stmts.partition_point(|&s| ast[s].span.start <= start);
        counted[at] += 1;
        if after > 0 && !found[at].by.contains(&stmts[after - 1]) {
            found[at].by.push(stmts[after - 1]);
        }
    }
    // Every write has to be one of those: another kind (a declaration written twice, a loop's variable) is not looked into.
    let mut at = 0;
    found.retain(|late| {
        at += 1;
        sem.symbol(late.symbol).writes == counted[at - 1] + declared[at - 1]
    });
    found
}

impl Frozen {
    /// Which variables are constant, now that it is known what is in the bundle: every statement that writes one is a declaration that is left out.
    /// (Not a statement that is left out because nothing reads what it writes: that may be so only because the reads became the value.)
    fn constant_in(&self, shaken: &[Arc<crate::shake::ModuleShake>]) -> Vec<usize> {
        let gone = |module: &crate::shake::ModuleShake, stmt: NodeId| {
            let mut parts = module.parts.iter().zip(&module.live).filter(|(part, _)| part.stmt == stmt).peekable();
            parts.peek().is_some() && parts.all(|(part, live)| !live && part.on.is_none() && !part.effects)
        };
        let constant = |(module, late): &(ModuleId, Late)| {
            let module = &shaken[module.index()];
            module.included && late.by.iter().all(|&stmt| gone(module, stmt))
        };
        (0..self.late.len()).filter(|&i| constant(&self.late[i])).collect()
    }

    /// The table for another round of tree shaking, and the modules it is another one for. `None` when this one holds and there is no more to know.
    /// `first` is the table that takes nothing to be constant.
    pub fn settle(&self, first: &Frozen, graph: &Graph, linked: &Linked, shaken: &[Arc<crate::shake::ModuleShake>]) -> Option<Frozen> {
        if self.late.is_empty() {
            return None;
        }
        let constant = self.constant_in(shaken);
        // What was taken to be constant from the last build is not any more: from the beginning.
        if !self.settled.iter().all(|i| constant.contains(i)) {
            return Some(Frozen { modules: first.modules.clone(), late: self.late.clone(), settled: Vec::new() });
        }
        // One that nothing in the bundle reads would change nothing.
        let read = |i: &usize| shaken[self.late[*i].0.index()].demanded.contains(&self.late[*i].1.symbol);
        let more: Vec<usize> = constant.into_iter().filter(|i| !self.settled.contains(i) && read(i)).collect();
        if std::env::var_os("RATHKIT_TIMING").is_some() && !more.is_empty() {
            let named = |&i: &usize| graph.modules[self.late[i].0.index()].parsed.as_ref().map_or(String::new(), |tree| tree.name_of(self.late[i].1.symbol).to_string());
            eprintln!("  never change: {}", more.iter().map(named).collect::<Vec<_>>().join(", "));
        }
        (!more.is_empty()).then(|| self.with(more, linked))
    }

    /// Whether what is taken to be constant is so in a program shaken with it.
    pub fn holds(&self, shaken: &[Arc<crate::shake::ModuleShake>]) -> bool {
        let constant = self.constant_in(shaken);
        self.settled.iter().all(|i| constant.contains(i))
    }

    fn with(&self, more: Vec<usize>, linked: &Linked) -> Frozen {
        let itself = |value: &Const| -> Props { std::iter::once((ITSELF.to_string(), value.clone())).collect() };
        let known: HashMap<(ModuleId, SymbolId), &Const> = more.iter().map(|&i| ((self.late[i].0, self.late[i].1.symbol), &self.late[i].1.value)).collect();
        let mut modules = self.modules.clone();
        for (&(module, symbol), value) in &known {
            Arc::make_mut(&mut modules[module.index()]).insert(symbol, itself(value));
        }
        for (m, imports) in linked.links.imports.iter().enumerate() {
            for (&symbol, binding) in imports {
                let Binding::Symbol { module, symbol: target } = *binding else { continue };
                // (Also in a cycle of modules: a `let` cannot be read before it is there.)
                if let Some(value) = known.get(&(module, target)) {
                    Arc::make_mut(&mut modules[m]).insert(symbol, itself(value));
                }
            }
        }
        let mut settled = self.settled.clone();
        settled.extend(more);
        Frozen { modules, late: self.late.clone(), settled }
    }

    /// The table that takes to be constant what was so in the last build, where that is still a candidate.
    pub fn as_before(&self, before: &Settled, linked: &Linked) -> Option<Frozen> {
        let again: Vec<usize> = (0..self.late.len()).filter(|&i| before.iter().any(|(m, s, v)| *m == self.late[i].0 && *s == self.late[i].1.symbol && *v == self.late[i].1.value)).collect();
        (!again.is_empty()).then(|| self.with(again, linked))
    }

    pub fn settled(&self) -> Settled {
        self.settled.iter().map(|&i| (self.late[i].0, self.late[i].1.symbol, self.late[i].1.value.clone())).collect()
    }
}

/// What was found in a module, for the next build that has the same module.
#[derive(Default)]
pub struct Kept {
    /// The constants others can import, and the definitions of the build that made them.
    constants: std::sync::Mutex<Option<Arc<InModule>>>,
    objects: std::sync::OnceLock<Objects>,
    /// Which of the names that lead to an object are used for more than to read it, and what the names were and what they may call.
    misused: std::sync::Mutex<Option<(Asked, Vec<SymbolId>)>>,
}

type Objects = Vec<(SymbolId, Props, HashSet<String>)>;
type Asked = Vec<(SymbolId, Vec<String>)>;

/// The frozen objects of the bundle and the constants its modules import. Empty when there are none.
pub fn analyze(graph: &Graph, linked: &Linked) -> Frozen {
    let (objects, constants) = look_through(graph);
    let late: Vec<(ModuleId, Late)> = graph.modules.iter().zip(&constants).filter_map(|(m, found)| Some((m.id, found.as_deref()?))).flat_map(|(id, found)| found.4.iter().map(move |l| (id, l.clone()))).collect();
    let mut tables = frozen_objects(graph, linked, objects);
    add_constants(graph, linked, constants, &mut tables);
    if tables.iter().all(|t| t.is_empty()) && late.is_empty() {
        return Frozen::default();
    }
    Frozen { modules: tables.into_iter().map(Arc::new).collect(), late: Arc::new(late), settled: Vec::new() }
}

/// What each module has of its own: its objects, and its constants. Nothing found in one module depends on another, so when there is much to
/// look through (a first build) it is done side by side, both in one go.
fn look_through(graph: &Graph) -> (Vec<Option<Cow<'_, Objects>>>, Vec<Option<Arc<InModule>>>) {
    let settings = if graph.keeps_modules { format!("{:?}", graph.defines) } else { String::new() };
    let find = |i: usize| {
        let module = &graph.modules[i];
        let (ModuleKind::Esm, Some(tree)) = (module.kind, module.parsed.as_ref()) else { return (None, None) };
        let look = || Arc::new((settings.clone(), constants(module, tree, &graph.defines), switches(tree, &graph.defines), own_constants(tree, &graph.defines), late(tree, &graph.defines)));
        if !graph.keeps_modules {
            return (Some(Cow::Owned(objects(tree))), Some(look()));
        }
        let mut kept = module.memo.frozen.constants.lock().unwrap();
        if kept.as_ref().is_none_or(|k| k.0 != settings) {
            *kept = Some(look());
        }
        (Some(Cow::Borrowed(module.memo.frozen.objects.get_or_init(|| objects(tree)))), kept.clone())
    };
    // In a rebuild nearly every module has them already, and reading those costs less than starting threads.
    let rebuild = graph.keeps_modules && graph.modules.iter().any(|m| m.memo.frozen.constants.lock().unwrap().is_some());
    let n = graph.modules.len();
    let size = |i: usize| graph.modules[i].source.len();
    let found = if !rebuild && crate::par::worth_it(n, (0..n).map(size).sum()) { crate::par::map_big_first(n, size, find) } else { (0..n).map(find).collect() };
    found.into_iter().unzip()
}

fn frozen_objects(graph: &Graph, linked: &Linked, found: Vec<Option<Cow<'_, Objects>>>) -> Vec<ModuleTable> {
    let mut tables: Vec<ModuleTable> = vec![ModuleTable::default(); graph.modules.len()];
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut by_symbol: HashMap<(ModuleId, SymbolId), usize> = HashMap::default();
    for (module, found) in graph.modules.iter().zip(&found) {
        let Some(found) = found else { continue };
        for (symbol, props, callable) in found.iter() {
            by_symbol.insert((module.id, *symbol), candidates.len());
            candidates.push(Candidate { props: props.clone(), callable: callable.clone(), bad: false });
        }
    }
    if candidates.is_empty() {
        return tables;
    }
    // The names that lead to a candidate: its own, and the imports in other modules that resolve to it.
    let mut local: Vec<HashMap<SymbolId, usize>> = vec![HashMap::default(); graph.modules.len()];
    for (&(module, symbol), &c) in &by_symbol {
        local[module.index()].insert(symbol, c);
    }
    for (m, imports) in linked.links.imports.iter().enumerate() {
        for (&symbol, binding) in imports {
            if let Binding::Symbol { module, symbol: target } = binding {
                if let Some(&c) = by_symbol.get(&(*module, *target)) {
                    local[m].insert(symbol, c);
                }
            }
        }
    }
    let exposed = exposed(graph);
    for symbol in leaving(graph, &by_symbol, &exposed) {
        candidates[by_symbol[&symbol]].bad = true;
    }
    // Every reference must be a read of a property, or a call of one that cannot reach the object. The statements are looked at one by one, so
    // those of all modules are shared out.
    let mut work: Vec<(&crate::graph::Module, &[NodeId])> = Vec::new();
    let asked = |m: usize| -> Asked {
        let sorted = |names: &HashSet<String>| {
            let mut names: Vec<String> = names.iter().cloned().collect();
            names.sort_unstable();
            names
        };
        let mut names: Asked = local[m].iter().map(|(&symbol, &c)| (symbol, sorted(&candidates[c].callable))).collect();
        names.sort_unstable_by_key(|(symbol, _)| symbol.index());
        names
    };
    let mut misused_in: Vec<(usize, Vec<SymbolId>)> = Vec::new();
    let mut bytes = 0;
    for module in &graph.modules {
        let m = module.id.index();
        if graph.keeps_modules && !local[m].is_empty() {
            if let Some((_, found)) = module.memo.frozen.misused.lock().unwrap().as_ref().filter(|(names, _)| *names == asked(m)) {
                misused_in.push((m, found.clone()));
                continue;
            }
        }
        let Some(parsed) = module.parsed.as_ref().filter(|_| !local[module.id.index()].is_empty()) else { continue };
        let NodeKind::Program(body) = parsed.ast[parsed.ast.root].kind else { continue };
        bytes += module.source.len();
        work.extend(crate::shake::statement_ranges(&parsed.ast, parsed.ast.list(body), 64 << 10).into_iter().map(|range| (module, range)));
    }
    let misused = |i: usize| -> Vec<SymbolId> {
        let (module, statements) = work[i];
        let (names, parsed) = (&local[module.id.index()], module.parsed.as_ref().expect("it has statements"));
        let (ast, sem) = (&parsed.ast, &parsed.semantic);
        let mut bad = Vec::new();
        let mut stack: Vec<(NodeId, Option<NodeId>, Option<NodeId>)> = statements.iter().map(|&s| (s, Some(ast.root), None)).collect();
        while let Some((n, parent, grand)) = stack.pop() {
            if matches!(ast[n].kind, NodeKind::Ident(_)) {
                if let Some((symbol, &c)) = sem.symbol_of(n).and_then(|s| Some((s, names.get(&s)?))) {
                    if !is_plain_read(ast, n, parent, grand, &candidates[c].callable) {
                        bad.push(symbol);
                    }
                }
            }
            ast.for_each_child(n, |child| stack.push((child, Some(n), parent)));
        }
        bad
    };
    let bad: Vec<Vec<SymbolId>> = if crate::par::worth_it(work.len(), bytes) { crate::par::map(work.len(), misused) } else { (0..work.len()).map(misused).collect() };
    // The stretches of one module follow each other.
    let mut looked: Vec<(usize, Vec<SymbolId>)> = Vec::new();
    for ((module, _), symbols) in work.iter().zip(bad) {
        match looked.last_mut().filter(|(m, _)| *m == module.id.index()) {
            Some((_, all)) => all.extend(symbols),
            None => looked.push((module.id.index(), symbols)),
        }
    }
    if graph.keeps_modules {
        for (m, symbols) in &looked {
            *graph.modules[*m].memo.frozen.misused.lock().unwrap() = Some((asked(*m), symbols.clone()));
        }
    }
    for (m, symbols) in misused_in.into_iter().chain(looked) {
        for symbol in symbols {
            candidates[local[m][&symbol]].bad = true;
        }
    }
    for (m, names) in local.iter().enumerate() {
        for (&symbol, &c) in names {
            if !candidates[c].bad {
                tables[m].insert(symbol, candidates[c].props.clone());
            }
        }
    }
    tables
}

/// The modules whose exports leave the bundle: an entry, a module loaded another way, or a module taken whole as a namespace.
fn exposed(graph: &Graph) -> Vec<bool> {
    let mut exposed = vec![false; graph.modules.len()];
    for &entry in &graph.entries {
        exposed[entry.index()] = true;
    }
    for module in &graph.modules {
        for (request, edge) in module.record.requests.iter().zip(&module.edges) {
            if let Edge::Module(target) = edge {
                if request.kind != RequestKind::Static {
                    exposed[target.index()] = true;
                }
            }
        }
        for import in &module.record.imports {
            if import.name == ImportName::Namespace {
                if let Some(Edge::Module(target)) = module.edges.get(import.request) {
                    exposed[target.index()] = true;
                }
            }
        }
        for export in &module.record.exports {
            if let ExportSource::Indirect { request, name: ImportName::Namespace } = &export.source {
                if let Some(Edge::Module(target)) = module.edges.get(*request) {
                    exposed[target.index()] = true;
                }
            }
        }
    }
    exposed
}

/// Which of these names are exported out of the bundle.
fn leaving<T>(graph: &Graph, names: &HashMap<(ModuleId, SymbolId), T>, exposed: &[bool]) -> Vec<(ModuleId, SymbolId)> {
    // Listing every name of an exposed module and following each takes long for a library that is taken whole as a namespace, so only
    // the names one of these can have on its way out are followed.
    let names_out = exported_as(graph, names);
    let mut found = Vec::new();
    for module in graph.modules.iter().filter(|m| exposed[m.id.index()]) {
        if !names_out.is_empty() {
            for binding in exported_bindings(graph, module.id, |name| names_out.contains(name)) {
                if let Binding::Symbol { module: at, symbol } = binding {
                    found.push((at, symbol));
                }
            }
        }
        for export in &module.record.exports {
            if let ExportSource::Local(symbol) = export.source {
                found.push((module.id, symbol));
            }
        }
    }
    found.retain(|name| names.contains_key(name));
    found
}

/// Every name a candidate can be exported under: what its own module exports it as, and whatever that is renamed to by the modules that
/// pass it on. A name some other value also has is in the set too, which only means it is looked up.
fn exported_as<'a, T>(graph: &'a Graph, candidates: &HashMap<(ModuleId, SymbolId), T>) -> HashSet<&'a str> {
    let mut names: HashSet<&str> = HashSet::default();
    for module in &graph.modules {
        for export in &module.record.exports {
            if matches!(export.source, ExportSource::Local(s) if candidates.contains_key(&(module.id, s))) {
                names.insert(&export.exported);
            }
        }
    }
    fn plain(name: &ImportName) -> Option<&str> {
        match name {
            ImportName::Default => Some("default"),
            ImportName::Named(n) => Some(n),
            ImportName::Namespace => None,
        }
    }
    let mut grew = !names.is_empty();
    while grew {
        grew = false;
        for module in &graph.modules {
            let imported: HashMap<SymbolId, &ImportName> = module.record.imports.iter().map(|i| (i.local, &i.name)).collect();
            for export in &module.record.exports {
                let from = match &export.source {
                    ExportSource::Indirect { name, .. } => plain(name),
                    ExportSource::Local(s) => imported.get(s).and_then(|n| plain(n)),
                    ExportSource::DefaultValue(_) => None,
                };
                if from.is_some_and(|f| names.contains(f)) && names.insert(&export.exported) {
                    grew = true;
                }
            }
        }
    }
    names
}

/// Whether the identifier `n` is read as `n.prop` where the property is only read (not assigned, updated or deleted), or called where
/// `callable` has it.
fn is_plain_read(ast: &Ast, n: NodeId, parent: Option<NodeId>, grand: Option<NodeId>, callable: &HashSet<String>) -> bool {
    let Some(p) = parent else { return false };
    let NodeKind::Member { object, .. } = ast[p].kind else { return false };
    if object != n || member_name(ast, p).is_none() {
        return false;
    }
    let Some(g) = grand else { return true };
    match ast[g].kind {
        NodeKind::Assign { target, .. } => target != p,
        NodeKind::Update { arg, .. } => arg != p,
        NodeKind::Unary { op: crate::ast::UnaryOp::Delete, arg } => arg != p,
        NodeKind::Call { callee, .. } => callee != p || member_name(ast, p).is_some_and(|name| callable.contains(name)),
        NodeKind::New { callee, .. } => callee != p,
        NodeKind::TaggedTemplate { tag, .. } => tag != p,
        // `[config.a] = x`, `for (config.a of y)` and the like write the property.
        NodeKind::ArrayPattern(_) | NodeKind::ObjectPattern(_) | NodeKind::PatternProp { .. } | NodeKind::ForIn { .. } | NodeKind::ForOf { .. } => false,
        _ => true,
    }
}
