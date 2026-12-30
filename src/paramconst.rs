//! Parameters that have the same value at every call: an `options` that no caller passes is `undefined` everywhere in the function.
//!
//! A library written as `function addDays(date, amount, options) { return constructFrom(options?.in || date, ...) }` takes the options for
//! callers outside; inside a bundle where nobody passes them, `options?.in || date` is `date`. Rollup knows this, and it is where most of its
//! lead over other bundlers comes from on libraries of that style.
//!
//! The analysis is a constant propagation over the calls of the bundle: a function declared at the top of an ES module is a candidate when
//! every reference to it (in its own module, and through the imports that lead to it) is the callee of a call with no spread, it is not
//! exported out of the bundle, it does not read `arguments` and nothing in it calls `eval`. For each parameter that is a plain name, with no
//! default, never assigned, the value is what the arguments at all the calls are: nothing at all is `undefined`, and a call inside another
//! candidate function passes the value of its parameter when that is known. The values form a lattice (nothing seen yet, one constant, not
//! constant) and are joined over the calls until they stop changing.
//!
//! The result is a table of `(module, parameter symbol)` to the value. The bundler writes the value in place of each read of the parameter
//! when it minifies; the parameter and the arguments stay, so a wrong guess could not change what is passed, only what is read.

use crate::ast::{Ast, BinOp, NodeId, NodeKind, flags};
use crate::define::{Const, Defines};
use crate::graph::{Edge, Graph, ModuleId, ModuleKind};
use crate::link::{Binding, Linked, resolve_export};
use crate::module::{ExportSource, ImportName, RequestKind};
use crate::semantic::{Semantic, SymbolId, scope_flags};
use crate::fxhash::FastMap as HashMap;

/// What the analysis found: the parameters that have one value, and the parameters that are an object at every call whose properties have
/// one value (`options?.representation` where every caller writes `{ representation: 'date' }` or passes nothing).
#[derive(Debug, Default)]
pub struct ParamConsts {
    /// The value of a parameter, by module and the symbol of the parameter.
    pub values: HashMap<(ModuleId, SymbolId), Const>,
    /// The properties of an object parameter.
    pub props: HashMap<(ModuleId, SymbolId), PropFacts>,
    /// The calls (by module and node) of a function that is only ever called, whose last arguments are `undefined`: how many. They
    /// are not written, as the function cannot tell a missing argument from one that is `undefined`.
    pub trailing: HashMap<(ModuleId, NodeId), usize>,
}

impl ParamConsts {
    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && self.props.is_empty() && self.trailing.is_empty()
    }
}

/// The properties of a parameter that is an object (or nothing) at every call.
#[derive(Clone, Debug, Default)]
pub struct PropFacts {
    /// A property that has one value in every object that is passed.
    pub props: HashMap<String, Const>,
    /// A property that does not: it is read as it is.
    pub varies: crate::fxhash::FastSet<String>,
    /// Some call passes nothing (or `undefined`): `p?.k` is `undefined` there and `p.k` is an error.
    pub nothing: bool,
}

impl PropFacts {
    /// The value of `p.k` (or `p?.k` when `optional`) at every call, when it is one.
    pub fn read(&self, key: &str, optional: bool) -> Option<Const> {
        if self.varies.contains(key) {
            return None;
        }
        let value = self.props.get(key).cloned().unwrap_or(Const::Undefined);
        if !self.nothing {
            return Some(value);
        }
        // Where nothing is passed, `p?.k` is `undefined`, so it is one value only when the objects have `undefined` there too; `p.k` is an error.
        (optional && value == Const::Undefined).then_some(value)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Lat {
    /// No call has been seen that passes anything yet.
    Bottom,
    One(Const),
    /// An object written out at every call (or nothing, for some): what each property is.
    Obj(Box<ObjLat>),
    Many,
}

#[derive(Clone, Debug, PartialEq)]
struct ObjLat {
    props: std::collections::BTreeMap<String, Lat>,
    /// Some call passes nothing or `undefined`.
    nothing: bool,
}

fn join(a: &Lat, b: &Lat) -> Lat {
    match (a, b) {
        (Lat::Bottom, x) | (x, Lat::Bottom) => x.clone(),
        (Lat::One(x), Lat::One(y)) if x == y => Lat::One(x.clone()),
        (Lat::Obj(x), Lat::Obj(y)) => {
            // A property one object has and the other does not is `undefined` in the other.
            let mut props = std::collections::BTreeMap::new();
            for key in x.props.keys().chain(y.props.keys()) {
                let missing = Lat::One(Const::Undefined);
                props.insert(key.clone(), join(x.props.get(key).unwrap_or(&missing), y.props.get(key).unwrap_or(&missing)));
            }
            Lat::Obj(Box::new(ObjLat { props, nothing: x.nothing || y.nothing }))
        }
        (Lat::Obj(x), Lat::One(Const::Undefined)) | (Lat::One(Const::Undefined), Lat::Obj(x)) => Lat::Obj(Box::new(ObjLat { props: x.props.clone(), nothing: true })),
        _ => Lat::Many,
    }
}

struct Candidate {
    module: ModuleId,
    /// The symbol of the function's name.
    symbol: SymbolId,
    /// The symbol of each parameter that is a plain name, in order; `None` for any other kind (a default, a rest, a pattern).
    params: Vec<Option<SymbolId>>,
    /// For each of them, whether something assigns it.
    written: Vec<bool>,
    /// The function has a rest parameter, which collects the arguments after the others (and sees how many there are).
    rest: bool,
    state: Vec<Lat>,
    /// Parameter by parameter: something in the function other than a read of a property uses it (it could be changed there).
    used_whole: Vec<bool>,
    bad: bool,
}

struct Site<'a> {
    module: ModuleId,
    candidate: usize,
    call: NodeId,
    args: &'a [Arg],
    /// How many of the last arguments are `undefined`.
    trailing: usize,
}

/// What a rebuild keeps of a module between builds. Each part is kept with the digest of everything it was made from, and made again when
/// that is not what the module is now.
#[derive(Default)]
pub struct ModuleFacts {
    decls: Option<(u64, std::sync::Arc<Vec<Decl>>)>,
    walk: Option<(u64, std::sync::Arc<Walk>)>,
}

/// A function declared at the top of a module that could be told its parameters' values.
pub struct Decl {
    symbol: SymbolId,
    /// The symbol of each parameter that is a plain name, in order.
    params: Vec<Option<SymbolId>>,
    /// For each of them, whether something assigns it.
    written: Vec<bool>,
    rest: bool,
    /// It reads `arguments` or calls `eval`.
    bad: bool,
}

/// A call of a candidate: the function, the call, its arguments, and how many of the last ones are `undefined`.
type Called = ((ModuleId, SymbolId), NodeId, Vec<Arg>, usize);

/// What the references to candidate functions in one module say, by the function's module and symbol (the numbers of candidates change
/// from one build to the next).
#[derive(Default)]
pub struct Walk {
    sites: Vec<Called>,
    /// The functions something other than a call refers to.
    bad: Vec<(ModuleId, SymbolId)>,
    /// The parameters of this module's functions that are used as a whole.
    used_whole: Vec<SymbolId>,
}

/// How many times a rebuild used what a module kept instead of reading the module again (for tests).
pub static REUSED_FACTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A digest of what the two passes below read of a module besides the names that lead to candidates: the text, and which statements stay.
pub(crate) fn module_digest(module: &crate::graph::Module, shake: &crate::shake::ModuleShake) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = crate::fxhash::FxHasher::default();
    module.id.index().hash(&mut h);
    match module.stamp {
        Some(stamp) => stamp.hash(&mut h),
        None => module.source.hash(&mut h),
    }
    (shake.included, shake.demand_known).hash(&mut h);
    for (part, live) in shake.parts.iter().zip(&shake.live) {
        (part.stmt.index(), *live).hash(&mut h);
    }
    h.finish()
}

/// The functions declared at the top of a module that tree shaking keeps.
fn declarations(module: &crate::graph::Module, shake: &crate::shake::ModuleShake) -> Vec<Decl> {
    let mut out = Vec::new();
    let Some(parsed) = module.parsed.as_ref() else { return out };
    let (ast, sem) = (&parsed.ast, &parsed.semantic);
    let NodeKind::Program(body) = ast[ast.root].kind else { return out };
    let dead = dead_statements(shake);
    for &stmt in ast.list(body) {
        if dead.contains(&stmt) {
            continue;
        }
        let declaration = match ast[stmt].kind {
            NodeKind::ExportNamed(export) => ast.export(export).decl.unwrap_or(stmt),
            _ => stmt,
        };
        let NodeKind::Function { name: Some(name), params, body } = ast[declaration].kind else { continue };
        if !ast[declaration].has(flags::DECL) {
            continue;
        }
        let Some(symbol) = sem.symbol_of(name) else { continue };
        let list = ast.list(params);
        let plain: Vec<Option<SymbolId>> = list.iter().map(|&p| if matches!(ast[p].kind, NodeKind::BindingIdent(_)) { sem.symbol_of(p) } else { None }).collect();
        if plain.iter().all(Option::is_none) {
            continue;
        }
        // Calls with one more argument than there are parameters are fine; `arguments` and `eval` can read any of them.
        let bad = reads_arguments(ast, sem, body) || has_eval(sem, plain.iter().flatten().next().copied());
        let rest = list.iter().any(|&p| matches!(ast[p].kind, NodeKind::Rest(_)));
        let written = plain.iter().map(|p| p.is_some_and(|s| sem.symbol(s).writes != 0)).collect();
        out.push(Decl { symbol, params: plain, written, rest, bad });
    }
    out
}

/// The top-level statements of a module that tree shaking leaves out, and, of a declaration that stays, the declarators it leaves out.
pub(crate) fn dead_statements(shake: &crate::shake::ModuleShake) -> crate::fxhash::FastSet<NodeId> {
    if !shake.demand_known {
        return Default::default();
    }
    let parts = || shake.parts.iter().zip(&shake.live);
    let live: crate::fxhash::FastSet<NodeId> = parts().filter(|(_, l)| **l).map(|(part, _)| part.stmt).collect();
    parts().filter(|(_, l)| !**l).filter_map(|(part, _)| if live.contains(&part.stmt) { part.declarator } else { Some(part.stmt) }).collect()
}

/// What leaves the bundle: every module an entry, a module loaded another way, or a module taken whole as a namespace exports.
pub(crate) fn exposed_modules(graph: &Graph) -> Vec<bool> {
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

/// The parameters of the bundle that have one value at every call. Empty when there is nothing to say.
pub fn analyze(graph: &Graph, linked: &Linked, shaken: &crate::shake::Shaken) -> ParamConsts {
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut by_symbol: HashMap<(ModuleId, SymbolId), usize> = HashMap::default();
    // In a rebuild almost every module has what the last one found, and reading that costs less than starting threads. A build that keeps nothing
    // needs no digests either.
    let keeps = graph.keeps_modules;
    let rebuild = keeps && graph.modules.iter().any(|m| m.memo.param_facts.lock().unwrap().decls.is_some());
    let side_by_side = |bytes: usize, count: usize| !rebuild && crate::par::worth_it(count, bytes);
    // A function tree shaking left out is not written, so nothing it would be told matters.
    let modules: Vec<&crate::graph::Module> = graph.modules.iter().filter(|m| m.kind == ModuleKind::Esm && m.parsed.is_some() && shaken.modules[m.id.index()].included).collect();
    let declared = |k: usize| {
        let (module, shake) = (modules[k], &shaken.modules[modules[k].id.index()]);
        if !keeps {
            return std::sync::Arc::new(declarations(module, shake));
        }
        let digest = module_digest(module, shake);
        let mut kept = module.memo.param_facts.lock().unwrap();
        match &kept.decls {
            Some((d, decls)) if *d == digest => {
                REUSED_FACTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                decls.clone()
            }
            _ => {
                let decls = std::sync::Arc::new(declarations(module, shake));
                kept.decls = Some((digest, decls.clone()));
                decls
            }
        }
    };
    let split = side_by_side(modules.iter().map(|m| m.source.len()).sum(), modules.len());
    let decls: Vec<_> = if split { crate::par::map_big_first(modules.len(), |i| modules[i].source.len(), declared) } else { (0..modules.len()).map(declared).collect() };
    for (module, decls) in modules.iter().zip(decls) {
        for decl in decls.iter() {
            by_symbol.insert((module.id, decl.symbol), candidates.len());
            candidates.push(Candidate { module: module.id, symbol: decl.symbol, state: vec![Lat::Bottom; decl.params.len()], used_whole: vec![false; decl.params.len()], params: decl.params.clone(), written: decl.written.clone(), rest: decl.rest, bad: decl.bad });
        }
    }
    if candidates.is_empty() {
        return ParamConsts::default();
    }
    // `export default addDays;` gives the function a second name, the one `import addDays from './addDays'` binds: the expression that is exported.
    let mut default_alias: HashMap<(ModuleId, NodeId), usize> = HashMap::default();
    for module in &graph.modules {
        let Some(tree) = module.parsed.as_ref() else { continue };
        for export in &module.record.exports {
            if let ExportSource::DefaultValue(node) = export.source {
                if let Some(&c) = tree.semantic.symbol_of(node).and_then(|s| by_symbol.get(&(module.id, s))) {
                    default_alias.insert((module.id, node), c);
                }
            }
        }
    }
    // The names that lead to a candidate: its own, and the imports in other modules that resolve to it.
    let mut local: Vec<HashMap<SymbolId, usize>> = vec![HashMap::default(); graph.modules.len()];
    for (&(module, symbol), &c) in &by_symbol {
        local[module.index()].insert(symbol, c);
    }
    for (m, imports) in linked.links.imports.iter().enumerate() {
        for (&symbol, binding) in imports {
            match binding {
                Binding::Symbol { module, symbol: target } => {
                    if let Some(&c) = by_symbol.get(&(*module, *target)) {
                        local[m].insert(symbol, c);
                    }
                }
                Binding::DefaultValue { module, node } => {
                    if let Some(&c) = default_alias.get(&(*module, *node)) {
                        local[m].insert(symbol, c);
                    }
                }
                _ => {}
            }
        }
    }
    let exposed = exposed_modules(graph);
    for module in &graph.modules {
        if !exposed[module.id.index()] {
            continue;
        }
        for (_, binding) in linked.exports(graph, module.id) {
            match *binding {
                Binding::Symbol { module: at, symbol } => {
                    if let Some(&c) = by_symbol.get(&(at, symbol)) {
                        candidates[c].bad = true;
                    }
                }
                Binding::DefaultValue { module: at, node } => {
                    if let Some(&c) = default_alias.get(&(at, node)) {
                        candidates[c].bad = true;
                    }
                }
                _ => {}
            }
        }
        for (&(at, _), &c) in default_alias.iter().filter(|((at, _), _)| *at == module.id) {
            let _ = at;
            candidates[c].bad = true;
        }
        // A module that is not ES (CommonJS, JSON) is not a candidate, and one that exports a name by a path the lookup above cannot follow
        // keeps the functions it names out.
        for export in &module.record.exports {
            if let ExportSource::Local(symbol) = export.source {
                if let Some(&c) = by_symbol.get(&(module.id, symbol)) {
                    candidates[c].bad = true;
                }
            }
        }
    }
    // JSX calls functions that the source never names (the classic factory and fragment, the automatic runtime's exports), so what those
    // calls pass is not known. Outside development the runtime's `jsx` and `jsxs` are passed a tag, props and perhaps a key, and no more.
    for module in &graph.modules {
        let Some(parsed) = module.parsed.as_ref().filter(|p| p.uses_jsx) else { continue };
        let jsx = graph.jsx_of(module);
        if jsx.automatic {
            let Some(Edge::Module(target)) = module.record.jsx_runtime.and_then(|r| module.edges.get(r)) else { continue };
            for name in ["jsx", "jsxs", "jsxDEV", "Fragment"] {
                if name == "jsxDEV" && !jsx.dev {
                    continue;
                }
                let called = match resolve_export(graph, *target, name) {
                    Some(Binding::Symbol { module: at, symbol }) => by_symbol.get(&(at, symbol)),
                    Some(Binding::DefaultValue { module: at, node }) => default_alias.get(&(at, node)),
                    _ => None,
                };
                let Some(&c) = called else { continue };
                if jsx.dev || name == "Fragment" {
                    candidates[c].bad = true;
                    continue;
                }
                for (i, state) in candidates[c].state.iter_mut().enumerate() {
                    *state = join(state, &if i < 3 { Lat::Many } else { Lat::One(Const::Undefined) });
                }
            }
        } else {
            for path in [&jsx.factory, &jsx.fragment] {
                let root = path.split('.').next().unwrap_or("");
                let symbol = parsed.ast.find_atom(root).and_then(|atom| parsed.semantic.lookup_local(parsed.semantic.root_scope(), atom));
                if let Some(&c) = symbol.and_then(|s| local[module.id.index()].get(&s)) {
                    candidates[c].bad = true;
                }
            }
        }
    }
    // The symbol of each parameter, to find the value a call passes when it passes a parameter on.
    let mut param_at: HashMap<(ModuleId, SymbolId), (usize, usize)> = HashMap::default();
    for (c, candidate) in candidates.iter().enumerate() {
        for (i, p) in candidate.params.iter().enumerate() {
            if let Some(symbol) = p {
                param_at.insert((candidate.module, *symbol), (c, i));
            }
        }
    }
    // Every reference to a candidate must be a call.
    // Only code that stays in the output counts: a call in a statement that tree shaking left out does not happen.
    let naming: Vec<&crate::graph::Module> = graph.modules.iter().filter(|m| !local[m.id.index()].is_empty() && m.parsed.is_some() && shaken.modules[m.id.index()].included).collect();
    let walked = |k: usize| {
        let module = naming[k];
        let (names, shake) = (&local[module.id.index()], &shaken.modules[module.id.index()]);
        let walk = || std::sync::Arc::new(walk_module(module, shake, names, &candidates, &param_at));
        if !keeps {
            return walk();
        }
        // What the walk finds depends on the module, on which statements stay, and on which names lead to which functions.
        let mut leading: Vec<(usize, usize, usize)> = names.iter().map(|(s, &c)| (s.index(), candidates[c].module.index(), candidates[c].symbol.index())).collect();
        leading.sort_unstable();
        let digest = {
            use std::hash::{Hash, Hasher};
            let mut h = crate::fxhash::FxHasher::default();
            (module_digest(module, shake), leading).hash(&mut h);
            h.finish()
        };
        let mut kept = module.memo.param_facts.lock().unwrap();
        match &kept.walk {
            Some((d, walk)) if *d == digest => {
                REUSED_FACTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                walk.clone()
            }
            _ => {
                let walk = walk();
                kept.walk = Some((digest, walk.clone()));
                walk
            }
        }
    };
    let split = side_by_side(naming.iter().map(|m| m.source.len()).sum(), naming.len());
    let found: Vec<_> = if split { crate::par::map_big_first(naming.len(), |i| naming[i].source.len(), walked) } else { (0..naming.len()).map(walked).collect() };
    let walks: Vec<(ModuleId, std::sync::Arc<Walk>)> = naming.iter().map(|m| m.id).zip(found).collect();
    let mut sites: Vec<Site> = Vec::new();
    for (module, walk) in &walks {
        for (target, call, args, trailing) in &walk.sites {
            sites.push(Site { module: *module, candidate: by_symbol[target], call: *call, args, trailing: *trailing });
        }
        for target in &walk.bad {
            candidates[by_symbol[target]].bad = true;
        }
        for symbol in &walk.used_whole {
            let (c, i) = param_at[&(*module, *symbol)];
            candidates[c].used_whole[i] = true;
        }
    }
    // What a function that is left out would be told is not asked for by anything below.
    sites.retain(|site| !candidates[site.candidate].bad);
    // Joined over the calls until nothing changes (each value moves up a lattice of three levels, so this ends).
    for _ in 0..64 {
        let mut changed = false;
        for site in &sites {
            let count = candidates[site.candidate].params.len();
            for i in 0..count {
                // `Many` is the top: no call changes it any more.
                if candidates[site.candidate].params[i].is_none() || matches!(candidates[site.candidate].state[i], Lat::Many) {
                    continue;
                }
                let value = match site.args.get(i) {
                    Some(arg) => value_of(site.module, arg, &candidates, &param_at),
                    None => Lat::One(Const::Undefined),
                };
                let joined = join(&candidates[site.candidate].state[i], &value);
                if joined != candidates[site.candidate].state[i] {
                    candidates[site.candidate].state[i] = joined;
                    changed = true;
                }
            }
        }
        if !changed {
            let mut out = ParamConsts::default();
            for candidate in candidates.iter().filter(|c| !c.bad) {
                for (i, p) in candidate.params.iter().enumerate() {
                    let Some(symbol) = p else { continue };
                    if candidate.written[i] {
                        continue;
                    }
                    match &candidate.state[i] {
                        Lat::One(value) if replaceable(value) => {
                            out.values.insert((candidate.module, *symbol), value.clone());
                        }
                        Lat::Obj(object) if !candidate.used_whole[i] => {
                            let mut facts = PropFacts { nothing: object.nothing, ..PropFacts::default() };
                            for (key, lat) in &object.props {
                                match lat {
                                    Lat::One(value) if property_value(value) => {
                                        facts.props.insert(key.clone(), value.clone());
                                    }
                                    _ => {
                                        facts.varies.insert(key.clone());
                                    }
                                }
                            }
                            out.props.insert((candidate.module, *symbol), facts);
                        }
                        _ => {}
                    }
                }
            }
            // The last arguments of a call that are `undefined`, where the function is only ever called and cannot count what it is given.
            for site in &sites {
                if !candidates[site.candidate].rest && site.trailing > 0 {
                    out.trailing.insert((site.module, site.call), site.trailing);
                }
            }
            return out;
        }
    }
    ParamConsts::default()
}

/// What the references to candidate functions in a module say (see `Walk`).
fn walk_module(module: &crate::graph::Module, shake: &crate::shake::ModuleShake, names: &HashMap<SymbolId, usize>, candidates: &[Candidate], param_at: &HashMap<(ModuleId, SymbolId), (usize, usize)>) -> Walk {
    let mut walk = Walk::default();
    let Some(parsed) = module.parsed.as_ref() else { return walk };
    let (ast, sem) = (&parsed.ast, &parsed.semantic);
    let dead = dead_statements(shake);
    let mut stack: Vec<(NodeId, Option<NodeId>, Option<NodeId>)> = vec![(ast.root, None, None)];
    while let Some((n, parent, grand)) = stack.pop() {
        if matches!(ast[n].kind, NodeKind::Ident(_)) {
            // A parameter that is used as a whole (passed on to code that is not a candidate, returned, written to) can be changed where the
            // analysis cannot see; one that is only read property by property, or passed on to a candidate, cannot.
            if let Some(symbol) = sem.symbol_of(n).filter(|s| param_at.contains_key(&(module.id, *s))) {
                let reads_property = parent.is_some_and(|p| match ast[p].kind {
                    NodeKind::Member { object, .. } if object == n && crate::frozen::member_name_any(ast, p).is_some() => !grand.is_some_and(|g| match ast[g].kind {
                        NodeKind::Assign { target, .. } => target == p,
                        NodeKind::Update { arg, .. } | NodeKind::Unary { op: crate::ast::UnaryOp::Delete, arg } => arg == p,
                        NodeKind::ArrayPattern(_) | NodeKind::ObjectPattern(_) | NodeKind::PatternProp { .. } | NodeKind::ForIn { .. } | NodeKind::ForOf { .. } => true,
                        _ => false,
                    }),
                    NodeKind::Call { callee, args } => callee != n && ast.list(args).contains(&n) && !ast[p].has(flags::OPTIONAL) && matches!(ast[callee].kind, NodeKind::Ident(_)) && sem.symbol_of(callee).is_some_and(|s| names.contains_key(&s)),
                    _ => false,
                });
                if !reads_property {
                    walk.used_whole.push(symbol);
                }
            }
            if let Some(&c) = sem.symbol_of(n).and_then(|s| names.get(&s)) {
                let target = (candidates[c].module, candidates[c].symbol);
                match parent.map(|p| (p, ast[p].kind)) {
                    Some((p, NodeKind::Call { callee, args })) if callee == n && !ast[p].has(flags::OPTIONAL) && !ast.list(args).iter().any(|&a| matches!(ast[a].kind, NodeKind::Spread(_))) => {
                        let args = ast.list(args);
                        let trailing = args.iter().rev().take_while(|&&a| !ast[a].has(flags::PARENTHESIZED) && Defines::default().fold(ast, sem, a) == Some(Const::Undefined)).count();
                        walk.sites.push((target, p, args.iter().map(|&a| arg_of(ast, sem, a, 0)).collect(), trailing));
                    }
                    // `export default f;`: the other names it gives the function are followed above, and a module that is exposed marks it.
                    Some((_, NodeKind::ExportDefault(value))) if value == n => {}
                    _ => walk.bad.push(target),
                }
            }
        }
        ast.for_each_child(n, |child| {
            if !dead.contains(&child) {
                stack.push((child, Some(n), parent));
            }
        });
    }
    walk
}

/// Values that can be written where a name was read without a change of meaning in front of `.`, `(` or `[`.
fn replaceable(value: &Const) -> bool {
    matches!(value, Const::Undefined | Const::Null | Const::Bool(_))
}

/// Values of a property that can be written where `p.k` was read: what `replaceable` allows, and strings and numbers (a number is written in
/// parentheses, so `5.x` is not a problem).
fn property_value(value: &Const) -> bool {
    match value {
        Const::Num(n) => n.is_finite(),
        Const::Str(_) => true,
        _ => replaceable(value),
    }
}

/// Whether `eval` is called in the function (the scope of its parameter, or one inside it).
fn has_eval(sem: &Semantic, any_param: Option<SymbolId>) -> bool {
    any_param.is_some_and(|p| sem.scope(sem.symbol(p).scope).flags & scope_flags::HAS_EVAL != 0)
}

/// Whether the function body mentions `arguments` (other than as a name it declares).
fn reads_arguments(ast: &Ast, sem: &Semantic, body: NodeId) -> bool {
    // Few files do, and one that does not has no such name.
    if ast.find_atom("arguments").is_none() {
        return false;
    }
    let mut stack = vec![body];
    while let Some(n) = stack.pop() {
        if let NodeKind::Ident(name) = ast[n].kind {
            if ast.atom(name) == "arguments" {
                return true;
            }
        }
        // A nested function that is not an arrow has an `arguments` of its own.
        if let NodeKind::Function { .. } = ast[n].kind {
            if !ast[n].has(flags::ARROW) && n != body {
                continue;
            }
        }
        ast.for_each_child(n, |c| stack.push(c));
    }
    let _ = sem;
    false
}

/// An argument as far as this analysis reads it, so that no later step needs the syntax tree it was written in.
enum Arg {
    Value(Const),
    /// A name that may be a parameter of a candidate, and that nothing assigns.
    Name(SymbolId),
    /// `a?.b.c`: what stands before each `?.`, from the last to the first.
    Chain(Vec<Arg>),
    /// An object written out: what each of its properties is.
    Object(Vec<(String, Arg)>),
    Logic(BinOp, Box<[Arg; 2]>),
    Conditional(Box<[Arg; 3]>),
    Unknown,
}

/// What the argument expression `node` is, as far as it can have a value that is known.
fn arg_of(ast: &Ast, sem: &Semantic, node: NodeId, depth: u16) -> Arg {
    // A chain of 50,000 `||` is a tree that deep: past a few levels nothing is known.
    if depth > 40 {
        return Arg::Unknown;
    }
    if let Some(c) = Defines::default().fold(ast, sem, node) {
        return Arg::Value(c);
    }
    let again = |n: NodeId| arg_of(ast, sem, n, depth + 1);
    match ast[node].kind {
        NodeKind::Ident(_) => match sem.symbol_of(node) {
            Some(s) if sem.symbol(s).writes == 0 => Arg::Name(s),
            _ => Arg::Unknown,
        },
        NodeKind::Chain(inner) => {
            let mut before = Vec::new();
            let mut at = inner;
            loop {
                let next = match ast[at].kind {
                    NodeKind::Member { object, .. } => object,
                    NodeKind::Call { callee, .. } => callee,
                    _ => break,
                };
                if ast[at].has(flags::OPTIONAL) {
                    before.push(again(next));
                }
                at = next;
            }
            if before.is_empty() { Arg::Unknown } else { Arg::Chain(before) }
        }
        // An object inside it is not followed.
        NodeKind::Object(list) => {
            let mut props: Vec<(String, Arg)> = Vec::new();
            let mut seen: crate::fxhash::FastSet<&str> = Default::default();
            for &p in ast.list(list) {
                let NodeKind::Property { key, value, kind: crate::ast::PropKind::Init } = ast[p].kind else { return Arg::Unknown };
                if ast[p].has(flags::COMPUTED) {
                    return Arg::Unknown;
                }
                let name = match ast[key].kind {
                    NodeKind::PropName(a) | NodeKind::Str(a) if !ast.lossy(a) => ast.atom(a),
                    _ => return Arg::Unknown,
                };
                if name == "__proto__" || !seen.insert(name) {
                    return Arg::Unknown;
                }
                props.push((name.to_string(), if matches!(ast[value].kind, NodeKind::Object(_)) { Arg::Unknown } else { again(value) }));
            }
            Arg::Object(props)
        }
        NodeKind::Binary { op: op @ (BinOp::LogAnd | BinOp::LogOr | BinOp::Nullish), left, right } => match again(left) {
            Arg::Unknown => Arg::Unknown,
            left => Arg::Logic(op, Box::new([left, again(right)])),
        },
        NodeKind::Conditional { test, cons, alt } => match again(test) {
            Arg::Unknown => Arg::Unknown,
            test => Arg::Conditional(Box::new([test, again(cons), again(alt)])),
        },
        _ => Arg::Unknown,
    }
}

/// What an argument is worth, given what is known of the parameters it may pass on.
fn value_of(module: ModuleId, arg: &Arg, candidates: &[Candidate], param_at: &HashMap<(ModuleId, SymbolId), (usize, usize)>) -> Lat {
    let again = |a: &Arg| value_of(module, a, candidates, param_at);
    match arg {
        Arg::Value(c) => Lat::One(c.clone()),
        Arg::Name(symbol) => match param_at.get(&(module, *symbol)) {
            Some(&(c, i)) if !candidates[c].bad => candidates[c].state[i].clone(),
            _ => Lat::Many,
        },
        // Nothing when the first `?.` finds `null` or `undefined`.
        Arg::Chain(before) => {
            for a in before {
                match again(a) {
                    Lat::One(Const::Undefined | Const::Null) => return Lat::One(Const::Undefined),
                    Lat::Bottom => return Lat::Bottom,
                    _ => {}
                }
            }
            Lat::Many
        }
        Arg::Object(list) => {
            let mut props = std::collections::BTreeMap::new();
            for (name, value) in list {
                let lat = match again(value) {
                    Lat::Obj(_) => Lat::Many,
                    other => other,
                };
                props.insert(name.clone(), lat);
            }
            Lat::Obj(Box::new(ObjLat { props, nothing: false }))
        }
        Arg::Logic(op, sides) => match again(&sides[0]) {
            Lat::One(c) => {
                let keeps_left = match op {
                    BinOp::LogAnd => !c.truthy(),
                    BinOp::LogOr => c.truthy(),
                    _ => !matches!(c, Const::Undefined | Const::Null),
                };
                if keeps_left { Lat::One(c) } else { again(&sides[1]) }
            }
            other => other,
        },
        Arg::Conditional(parts) => match again(&parts[0]) {
            Lat::One(c) => again(if c.truthy() { &parts[1] } else { &parts[2] }),
            other => other,
        },
        Arg::Unknown => Lat::Many,
    }
}
