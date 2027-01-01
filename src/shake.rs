//! Tree-shaking: working out which modules and which top-level statements the bundle needs.
//!
//! Each ES module's top level is split into *parts*, one per statement. A part records what
//! it declares, which module-level names it uses, and whether running it can have effects
//! ([`crate::purity`]). Liveness spreads from the roots:
//!
//! - everything the entry points export;
//! - every part with effects, in every module that ends up in the bundle;
//! - the targets of `import()` and `require()`, which are kept whole.
//!
//! A live part makes the declarations it uses live, following imports through the linker's
//! bindings to the module that really declares them. A module joins the bundle when one of
//! its parts is live, or when a module in the bundle imports it and its package does not
//! promise `"sideEffects": false`. CommonJS and JSON modules are kept whole.
//!
//! Granularity is the statement: `const a = 1, b = f();` is one part. Splitting declarators
//! is a later refinement.

use crate::fxhash::FastMap as HashMap;

use crate::ast::NodeId;
use crate::enums::EnumTable;
use crate::graph::{Edge, Graph, ModuleId, ModuleKind};
use crate::link::{Binding, Linked, resolve_export};
use crate::module::RequestKind;
use crate::purity::Purity;
use crate::semantic::{SymbolId, SymbolKind};

/// A top-level statement of an ES module.
#[derive(Clone, Debug)]
pub struct Part {
    pub stmt: NodeId,
    /// Module-level symbols the statement declares.
    pub declares: Vec<SymbolId>,
    pub uses: Vec<Use>,
    /// Running the statement can do something besides define values.
    pub effects: bool,
    /// For `export default <expression>`: the expression, which is what a
    /// [`Binding::DefaultValue`] names.
    pub default_value: Option<NodeId>,
    /// For one declarator of a `var`/`let`/`const` that has several: that declarator. The part is the declarator, `stmt` the whole declaration.
    pub declarator: Option<NodeId>,
    /// For `X = value;` where `X` is a variable of this module, and for `X.p = value;` where `X` is a fresh object, function or class of this module and the value is free of effects: `X`. The statement
    /// only matters when something that stays reads `X`; it is its own part, kept with `X` and not with the effects.
    pub on: Option<SymbolId>,
}

/// A statement inside a function that writes a variable of the module (`X = value;`), or a property of a fresh object of it (`X.p = value;`, see
/// `Part::on`): it stays when `X` and the statement around it stay, and what the value uses is used only then.
#[derive(Clone, Debug)]
pub struct Conditional {
    pub stmt: NodeId,
    /// `None` for a call that does nothing (`onMount(() => { .. })` where that is an empty function): it never stays.
    pub on: Option<SymbolId>,
    /// The part it is in, by its place in `ModuleShake::parts`. (The conditionals of a module are in the order of these.)
    pub part: usize,
    pub uses: Vec<Use>,
}

/// A module-level name a statement refers to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Use {
    Symbol(SymbolId),
    /// `ns.name`, where `ns` may be a namespace import: only that one export is needed.
    Member(SymbolId, String),
    /// `ns.a.b` (or deeper), where `ns` may be a namespace import and `a` a namespace that `ns` re-exports (`export * as a`): only that
    /// export of the innermost namespace is needed. The names are in order and there are at least two.
    Path(SymbolId, Vec<String>),
    /// `"name" in ns`, where `ns` may be a namespace import: no export is needed where the answer is known (see `link::has_export`).
    Has(SymbolId, String),
}

#[derive(Clone, Debug, Default)]
pub struct ModuleShake {
    /// The module is part of the bundle.
    pub included: bool,
    pub parts: std::sync::Arc<Vec<Part>>,
    /// Parallel to `parts`: the statement stays.
    pub live: Vec<bool>,
    /// Module-level symbols that something that stays asks for. A declaration kept for what its
    /// initializer does, whose name is not here, does not need the name.
    pub demanded: crate::fxhash::FastSet<SymbolId>,
    /// `demanded` is complete (tree shaking ran); without it every name must be assumed to be used.
    pub demand_known: bool,
    /// The writes of properties inside functions that stay only with the object they write (see `Conditional`), and which of them do.
    pub conditionals: std::sync::Arc<Vec<Conditional>>,
    pub conditional_live: Vec<bool>,
    /// The statements of `conditionals` that do not stay: the writer leaves them out.
    pub removed: crate::fxhash::FastSet<NodeId>,
}

#[derive(Debug)]
pub struct Shaken {
    /// Shared with what the graph keeps for the next build.
    pub modules: Vec<std::sync::Arc<ModuleShake>>,
    /// The enum members the bundle replaces by their values; the parts do not use the enums for them.
    pub enums: EnumTable,
    /// The reads of properties of objects that nothing writes were folded into their values (see `frozen`): the bundle writes them so.
    pub frozen_folded: bool,
}

impl Shaken {
    pub fn included_modules(&self) -> usize {
        self.modules.iter().filter(|m| m.included).count()
    }

    pub fn part_counts(&self) -> (usize, usize) {
        let live = self.modules.iter().map(|m| m.live.iter().filter(|&&l| l).count()).sum();
        let total = self.modules.iter().map(|m| m.parts.len()).sum();
        (live, total)
    }
}

/// Keeps everything: every module and every statement. For comparing a bundle with and
/// without shaking.
pub fn keep_everything(graph: &Graph) -> Shaken {
    // Without the linker's help a module's parts depend on the module alone (and the build's definitions), so a module that is kept
    // from a build to the next keeps them (watching, and the development server, which does not shake).
    let settings = format!("{:?}", (&graph.defines, &graph.pure_calls));
    let parts = |i: usize| {
        let m = &graph.modules[i];
        if !graph.keeps_modules {
            return build_parts(graph, m.id, None, None);
        }
        let kept = m.memo.parts.get_or_init(|| (settings.clone(), build_parts(graph, m.id, None, None)));
        if kept.0 == settings { kept.1.clone() } else { build_parts(graph, m.id, None, None) }
    };
    let n = graph.modules.len();
    let unsplit = graph.modules.iter().filter(|m| !graph.keeps_modules || m.memo.parts.get().is_none()).map(|m| m.source.len()).sum();
    let mut modules: Vec<ModuleShake> = if crate::par::worth_it(n, unsplit) { crate::par::map_big_first(n, |i| graph.modules[i].source.len(), parts) } else { (0..n).map(parts).collect() };
    for module in &mut modules {
        module.included = true;
        module.live = vec![true; module.parts.len()];
        module.conditional_live = vec![true; module.conditionals.len()];
    }
    Shaken { modules: modules.into_iter().map(std::sync::Arc::new).collect(), enums: EnumTable::empty(), frozen_folded: false }
}

/// Decides what to keep, starting from the graph's entry points.
pub fn shake(graph: &Graph, linked: &Linked) -> Shaken {
    shake_entries(graph, linked, true)
}

/// How often a program is shaken at the most (see `shake_entries`).
pub const ROUNDS: usize = 8;

/// `entry_exports` false: nobody reads what the entries export (an iife with no global name), so only their effects are kept.
///
/// What is left out can show that a variable never changes (see `frozen::settle`), which leads to more that is left out. Then the program is
/// shaken again: only modules that read such a variable are looked at anew.
pub fn shake_entries(graph: &Graph, linked: &Linked, entry_exports: bool) -> Shaken {
    if graph.keeps_modules {
        // A rebuild begins with what the last build came to, which nearly always holds.
        let before = std::mem::take(&mut *graph.kept_settled.lock().unwrap());
        if let Some(frozen) = linked.first_frozen(graph).as_before(&before, linked) {
            linked.settle(frozen);
        }
    }
    let mut made: Vec<Option<Tables>> = Vec::new();
    let mut enums = None;
    loop {
        let shaken = shake_once(graph, linked, entry_exports, enums.take(), &mut made);
        let frozen = linked.frozen(graph);
        let Some(next) = frozen.settle(linked.first_frozen(graph), graph, linked, &shaken.modules) else {
            if graph.keeps_modules {
                *graph.kept_settled.lock().unwrap() = frozen.settled();
            }
            return shaken;
        };
        // The parts of a module that reads none of them are what they were.
        for (i, made) in made.iter_mut().enumerate() {
            if frozen.modules.get(i) != next.modules.get(i) {
                *made = None;
            }
        }
        if !linked.settle(next) {
            // More could be known, but what is known holds; if it does not, nothing is taken to be known. (Neither was ever seen.)
            return if linked.frozen(graph).holds(&shaken.modules) { shaken } else { keep_everything(graph) };
        }
        enums = Some(shaken.enums);
    }
}

/// One round. `before` has the parts of the modules from the round before, where they are still right, and has them all afterwards.
fn shake_once(graph: &Graph, linked: &Linked, entry_exports: bool, enums: Option<EnumTable>, before: &mut Vec<Option<Tables>>) -> Shaken {
    // The `const` and function declarations of every module, so that a purity check can follow an imported name to its value or its body.
    let declared = |i: usize| {
        let module = &graph.modules[i];
        module.memo.declared.get_or_init(|| crate::purity::Declared { consts: top_level_consts(graph, module.id), functions: top_level_functions(graph, module.id) })
    };
    // In a rebuild almost every module has its tables already, and reading them costs less than starting threads.
    let rebuild = graph.keeps_modules && graph.modules.iter().any(|m| m.memo.declared.get().is_some());
    let n = graph.modules.len();
    let (enums, declared): (EnumTable, Vec<&crate::purity::Declared>) = if let Some(enums) = enums {
        (enums, (0..n).map(declared).collect())
    } else if !rebuild && crate::par::worth_it(n, graph.modules.iter().map(|m| m.source.len()).sum()) {
        // The table of objects that nothing writes is asked for by every thread below. Made by the first of them, the others would wait for it.
        let tables = || crate::par::join(|| EnumTable::build(graph), || linked.frozen(graph)).0;
        crate::par::join(tables, || crate::par::map(n, declared))
    } else {
        (EnumTable::build(graph), (0..n).map(declared).collect())
    };
    let world = crate::purity::World { graph, linked, declared: &declared };
    // Each module's parts depend on nothing the others make, so a big program is split up side by side. The map from a symbol to the
    // parts that declare it is made there too: it reads only that module's parts.
    // A large module's parts are kept with it from a build to the next, for as long as everything they were made from is the same.
    let settings = graph.keeps_modules.then(|| {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        format!("{:?}", (&graph.defines, &graph.pure_calls)).hash(&mut h);
        enums.digest().hash(&mut h);
        h.finish()
    });
    // What was kept is looked up first, on this thread: threads are started only for the modules that have to be split up again, and in a
    // rebuild those are few.
    let kept: Vec<Result<usize, u64>> = (0..n).map(|i| settings.map_or(Err(0), |settings| kept_parts(graph, linked, i, settings))).collect();
    before.resize_with(n, || None);
    let missing: Vec<usize> = (0..n).filter(|&i| kept[i].is_err() && before[i].is_none()).collect();
    let build = |k: usize| -> Tables {
        let i = missing[k];
        let of_module = || {
            let module = build_parts(graph, graph.modules[i].id, Some((&enums, linked)), Some(&world));
            let (by_symbol, cond_by_symbol) = (std::sync::Arc::new(parts_by_symbol(&module)), std::sync::Arc::new(conditionals_by_symbol(&module)));
            (module, by_symbol, cond_by_symbol)
        };
        match &kept[i] {
            Err(sig) if settings.is_some() => keep_parts(graph, linked, i, *sig, of_module),
            _ => of_module(),
        }
    };
    let count = missing.len();
    let bytes = missing.iter().map(|&i| graph.modules[i].source.len()).sum();
    let made: Vec<Tables> = if crate::par::worth_it(count, bytes) { crate::par::map_big_first(count, |k| graph.modules[missing[k]].source.len(), build) } else { (0..count).map(build).collect() };
    if graph.keeps_modules {
        if let Some(modules) = kept_answer(graph, linked, entry_exports, &kept, &missing, &made) {
            return Shaken { modules, enums, frozen_folded: true };
        }
    }
    let mut made = made.into_iter();
    let built: Vec<Tables> = (0..n)
        .map(|i| match kept[i] {
            Ok(_) => graph.modules[i].memo.shaken.lock().unwrap().as_ref().expect("looked at above").tables.clone(),
            Err(_) => before[i].take().unwrap_or_else(|| made.next().expect("one for each module that was not kept")),
        })
        .collect();
    *before = built.iter().cloned().map(Some).collect();
    let mut modules = Vec::with_capacity(n);
    let (mut by_symbol, mut cond_by_symbol) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for (module, by, cond) in built {
        modules.push(module);
        by_symbol.push(by);
        cond_by_symbol.push(cond);
    }
    let mut shaker = Shaker { graph, linked, modules: &mut modules, by_symbol, cond_by_symbol, work: Vec::new(), exports_done: vec![false; graph.modules.len()], full: vec![false; graph.modules.len()] };
    for &entry in &graph.entries {
        shaker.work.push(Work::Module(entry));
        // A module that is not ES keeps all it has: its code runs when it is asked for.
        if entry_exports || graph.module(entry).kind != crate::graph::ModuleKind::Esm {
            shaker.work.push(Work::AllExports(entry));
        }
    }
    shaker.run();
    for module in &mut modules {
        module.demand_known = true;
        module.removed = removed_by(module);
    }
    let modules: Vec<std::sync::Arc<ModuleShake>> = modules.into_iter().map(std::sync::Arc::new).collect();
    if graph.keeps_modules {
        let jsx = (graph.jsx.automatic, graph.jsx.factory.clone(), graph.jsx.fragment.clone());
        *graph.kept_shake.lock().unwrap() = Some(Answer { links: linked.links.clone(), entry_exports, jsx, modules: modules.clone() });
    }
    Shaken { modules, enums, frozen_folded: true }
}

/// The statements of `conditionals` that do not stay.
fn removed_by(module: &ModuleShake) -> crate::fxhash::FastSet<NodeId> {
    module.conditionals.iter().zip(&module.conditional_live).filter(|(_, live)| !**live).map(|(c, _)| c.stmt).collect()
}

/// How many builds took the answer of the last one, which statements stay (for tests).
pub static REUSED_ANSWERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// What tree shaking came to in the last build of a graph, kept with the graph. `graph::patch` drops it when a file read again differs in
/// what `Shaker` reads of a module besides its parts.
pub struct Answer {
    links: std::sync::Arc<crate::link::Links>,
    entry_exports: bool,
    jsx: (bool, String, String),
    modules: Vec<std::sync::Arc<ModuleShake>>,
}

/// The answer of the last build, when following the names again would come to it: imports lead where they led, and the statements of every
/// module declare and use the same names. `kept` has the parts each module kept, `made` the new ones of `missing`.
fn kept_answer(graph: &Graph, linked: &Linked, entry_exports: bool, kept: &[Result<usize, u64>], missing: &[usize], made: &[Tables]) -> Option<Vec<std::sync::Arc<ModuleShake>>> {
    let mut slot = graph.kept_shake.lock().unwrap();
    let answer = slot.as_mut()?;
    let jsx = (answer.jsx.0, answer.jsx.1.as_str(), answer.jsx.2.as_str());
    if !std::sync::Arc::ptr_eq(&answer.links, &linked.links) || answer.entry_exports != entry_exports || jsx != (graph.jsx.automatic, &graph.jsx.factory, &graph.jsx.fragment) || answer.modules.len() != kept.len() {
        return None;
    }
    let same_parts = kept.iter().zip(&answer.modules).all(|(k, was)| k.is_err() || *k == Ok(std::sync::Arc::as_ptr(&was.parts) as usize));
    if !same_parts || !missing.iter().zip(made).all(|(&i, (now, ..))| parts_alike(now, &answer.modules[i])) {
        return None;
    }
    for (&i, (now, ..)) in missing.iter().zip(made) {
        // The statements are those of the new text; which of them stay is what it was.
        let was = &answer.modules[i];
        let mut module = ModuleShake { parts: now.parts.clone(), conditionals: now.conditionals.clone(), ..ModuleShake::clone(was) };
        module.removed = removed_by(&module);
        answer.modules[i] = std::sync::Arc::new(module);
    }
    REUSED_ANSWERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Some(answer.modules.clone())
}

/// Whether two readings of a module are the same to `Shaker`: the same statements in what they declare, use and do, wherever in the file.
fn parts_alike(a: &ModuleShake, b: &ModuleShake) -> bool {
    let part = |(p, q): (&Part, &Part)| p.declares == q.declares && p.uses == q.uses && p.effects == q.effects && p.default_value == q.default_value && p.on == q.on;
    let conditional = |(p, q): (&Conditional, &Conditional)| p.on == q.on && p.part == q.part && p.uses == q.uses;
    a.parts.len() == b.parts.len() && a.conditionals.len() == b.conditionals.len() && a.parts.iter().zip(b.parts.iter()).all(part) && a.conditionals.iter().zip(b.conditionals.iter()).all(conditional)
}

/// How many modules kept the parts of the last build (for tests).
pub static REUSED_PARTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The parts of a module, and what they were made from besides its own text.
pub struct Kept {
    /// The build's settings, the enum members every module can use, and where the module's imports lead.
    sig: u64,
    /// The other modules whose text making the parts looked at (a call or a constant it imports is followed there), and how each was.
    deps: Vec<(crate::graph::ModuleId, u64)>,
    /// The properties of objects nothing writes that it reads as values, which any module of the program can change.
    frozen: Option<std::sync::Arc<crate::frozen::ModuleTable>>,
    tables: Tables,
}

/// A module as a later build can tell whether it is the same: which it is, and its file as it was read (its text when it has none).
fn identity(module: &crate::graph::Module) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (module.id.index(), std::mem::discriminant(&module.kind)).hash(&mut h);
    match module.stamp {
        Some(stamp) => stamp.hash(&mut h),
        None => module.source.hash(&mut h),
    }
    h.finish()
}

/// Which parts a module kept from the last build (their address, to tell them by), if everything they were made from is the same; else the signature to keep new ones under.
fn kept_parts(graph: &Graph, linked: &Linked, i: usize, settings: u64) -> Result<usize, u64> {
    use std::hash::{Hash, Hasher};
    let module = &graph.modules[i];
    let mut h = std::collections::hash_map::DefaultHasher::new();
    settings.hash(&mut h);
    linked.import_digest(module.id).hash(&mut h);
    let sig = h.finish();
    let frozen = linked.frozen(graph).of(module.id);
    let kept = module.memo.shaken.lock().unwrap();
    match kept.as_ref().filter(|k| k.sig == sig && k.frozen.as_ref() == frozen && k.deps.iter().all(|&(d, was)| identity(graph.module(d)) == was)) {
        Some(k) => {
            REUSED_PARTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(std::sync::Arc::as_ptr(&k.tables.0.parts) as usize)
        }
        None => Err(sig),
    }
}

/// Splits a module up and keeps the result with it, noting which other modules were looked at on the way.
fn keep_parts(graph: &Graph, linked: &Linked, i: usize, sig: u64, build: impl FnOnce() -> Tables) -> Tables {
    let module = &graph.modules[i];
    let (tables, read) = crate::purity::record_reads(build);
    let deps = read.into_iter().filter(|&d| d != module.id).map(|d| (d, identity(graph.module(d)))).collect();
    let frozen = linked.frozen(graph).of(module.id).cloned();
    *module.memo.shaken.lock().unwrap() = Some(Kept { sig, deps, frozen, tables: tables.clone() });
    tables
}

/// For each module-level symbol of a module, the parts that declare it.
type BySymbol = crate::fxhash::FastMap<SymbolId, Vec<usize>>;

/// A module's parts with the maps from a symbol to the parts that declare it (and to the conditional writes that need it).
type Tables = (ModuleShake, std::sync::Arc<BySymbol>, std::sync::Arc<BySymbol>);

fn parts_by_symbol(module: &ModuleShake) -> BySymbol {
    let mut map = BySymbol::default();
    for (index, part) in module.parts.iter().enumerate() {
        for &symbol in &part.declares {
            map.entry(symbol).or_default().push(index);
        }
        if let Some(on) = part.on {
            map.entry(on).or_default().push(index);
        }
    }
    map
}

/// For each module-level symbol of a module, the writes of properties inside functions that stay with it.
fn conditionals_by_symbol(module: &ModuleShake) -> BySymbol {
    let mut map = BySymbol::default();
    for (index, c) in module.conditionals.iter().enumerate() {
        if let Some(on) = c.on {
            map.entry(on).or_default().push(index);
        }
    }
    map
}

enum Work {
    /// The module is in the bundle; its effectful parts and side-effectful imports come with it.
    Module(ModuleId),
    /// Everything the module has: all parts and all exports (`import()`, `require()`).
    Full(ModuleId),
    Part(ModuleId, usize),
    Conditional(ModuleId, usize),
    Symbol(ModuleId, SymbolId),
    Binding(Binding),
    /// Every export of the module is needed (an entry, or a namespace used as a value).
    AllExports(ModuleId),
}

struct Shaker<'a> {
    graph: &'a Graph,
    linked: &'a Linked,
    modules: &'a mut Vec<ModuleShake>,
    by_symbol: Vec<std::sync::Arc<BySymbol>>,
    cond_by_symbol: Vec<std::sync::Arc<BySymbol>>,
    work: Vec<Work>,
    exports_done: Vec<bool>,
    full: Vec<bool>,
}

impl Shaker<'_> {
    fn run(&mut self) {
        while let Some(item) = self.work.pop() {
            match item {
                Work::Module(m) => self.include(m),
                Work::Full(m) => self.make_full(m),
                Work::Part(m, i) => self.make_live(m, i),
                Work::Conditional(m, i) => self.make_conditional_live(m, i),
                Work::Symbol(m, symbol) => self.use_symbol(m, symbol),
                Work::Binding(binding) => self.use_binding(binding),
                Work::AllExports(m) => self.all_exports(m),
            }
        }
    }

    fn include(&mut self, id: ModuleId) {
        if std::mem::replace(&mut self.modules[id.index()].included, true) {
            return;
        }
        let module = self.graph.module(id);
        if module.kind != ModuleKind::Esm {
            // CommonJS and JSON have no parts to choose from, and whatever they require is
            // needed whole because nothing says which of it they use.
            for edge in &module.edges {
                if let Edge::Module(target) = edge {
                    self.work.push(Work::Full(*target));
                }
            }
            return;
        }
        for index in 0..self.modules[id.index()].parts.len() {
            if self.modules[id.index()].parts[index].effects {
                self.work.push(Work::Part(id, index));
            }
            if self.graph.keeps_names {
                let declared = &self.modules[id.index()].parts[index].declares;
                self.work.extend(declared.iter().map(|&symbol| Work::Symbol(id, symbol)));
            }
        }
        // A direct `eval` can name any of the imports. And what a file compiled by itself declares may be for others.
        if self.graph.keeps_names || module.parsed.as_ref().is_some_and(|p| p.evals) {
            for entry in &module.record.imports {
                self.work.push(Work::Symbol(id, entry.local));
            }
        }
        // The classic JSX transform calls `React.createElement`, which the source never names.
        if let Some(tree) = module.parsed.as_ref() {
            let jsx = self.graph.jsx_of(module);
            if tree.uses_jsx && !jsx.automatic {
                let parsed: &crate::parser::Parsed = tree;
                for path in [&jsx.factory, &jsx.fragment] {
                    let root = path.split('.').next().unwrap_or("");
                    if let Some(atom) = parsed.ast.find_atom(root) {
                        if let Some(symbol) = parsed.semantic.lookup_local(parsed.semantic.root_scope(), atom) {
                            self.work.push(Work::Symbol(id, symbol));
                        }
                    }
                }
            }
        }
        // JSX turns into calls of the runtime's functions, which the source never names.
        if let Some(request) = module.record.jsx_runtime {
            if let Edge::Module(target) = module.edges[request] {
                for name in ["jsx", "jsxs", "jsxDEV", "Fragment"] {
                    if let Some(binding) = resolve_export(self.graph, target, name) {
                        self.work.push(Work::Binding(binding));
                    }
                }
            }
        }
        for (request, edge) in module.record.requests.iter().zip(&module.edges) {
            let Edge::Module(target) = edge else { continue };
            match request.kind {
                // Imported only for what it does: kept unless the package says it does nothing.
                RequestKind::Static => {
                    if self.graph.module(*target).side_effects {
                        self.work.push(Work::Module(*target));
                    }
                }
                RequestKind::Dynamic | RequestKind::Require => self.work.push(Work::Full(*target)),
                // Only a path was wanted, and resolved edges of this kind are never modules.
                RequestKind::Resolve => {}
                // A copied file: its module is kept so the file is written.
                RequestKind::AssetUrl | RequestKind::WorkerUrl => self.work.push(Work::Module(*target)),
            }
        }
    }

    fn make_full(&mut self, id: ModuleId) {
        if std::mem::replace(&mut self.full[id.index()], true) {
            return;
        }
        // As for an entry: what does something, and all it exports with what that uses.
        self.work.push(Work::Module(id));
        self.work.push(Work::AllExports(id));
    }

    fn make_live(&mut self, id: ModuleId, index: usize) {
        if std::mem::replace(&mut self.modules[id.index()].live[index], true) {
            return;
        }
        self.include(id);
        // The parts are shared with the module's kept copy: cloning the handle avoids holding a borrow of them while queueing work.
        let parts = self.modules[id.index()].parts.clone();
        self.queue_uses(id, &parts[index].uses);
        // The writes in it of what is read already (the others wait for that, see `use_symbol`).
        let module = &self.modules[id.index()];
        let first = module.conditionals.partition_point(|c| c.part < index);
        for (at, c) in module.conditionals.iter().enumerate().skip(first).take_while(|(_, c)| c.part == index) {
            if c.on.is_some_and(|on| module.demanded.contains(&on)) {
                self.work.push(Work::Conditional(id, at));
            }
        }
    }

    fn make_conditional_live(&mut self, id: ModuleId, index: usize) {
        if std::mem::replace(&mut self.modules[id.index()].conditional_live[index], true) {
            return;
        }
        self.include(id);
        let conditionals = self.modules[id.index()].conditionals.clone();
        self.queue_uses(id, &conditionals[index].uses);
        // What stays has the variable it writes.
        self.work.extend(conditionals[index].on.map(|on| Work::Symbol(id, on)));
    }

    fn queue_uses(&mut self, id: ModuleId, uses: &[Use]) {
        for used in uses {
            match used {
                Use::Symbol(symbol) => self.work.push(Work::Symbol(id, *symbol)),
                Use::Member(symbol, name) => match self.linked.binding(id, *symbol) {
                    Some(Binding::Namespace(target)) => {
                        self.work.push(Work::Module(*target));
                        if let Some(binding) = resolve_export(self.graph, *target, name) {
                            self.work.push(Work::Binding(binding));
                        }
                    }
                    _ => self.work.push(Work::Symbol(id, *symbol)),
                },
                Use::Has(symbol, name) => match self.linked.binding(id, *symbol) {
                    Some(Binding::Namespace(target)) if crate::link::has_export(self.graph, *target, name).is_some() => self.work.push(Work::Module(*target)),
                    _ => self.work.push(Work::Symbol(id, *symbol)),
                },
                Use::Path(symbol, names) => match self.linked.binding(id, *symbol) {
                    Some(Binding::Namespace(target)) => match follow_namespaces(self.graph, *target, names) {
                        Some((binding, _)) => self.work.push(Work::Binding(binding)),
                        None => self.work.push(Work::Module(*target)),
                    },
                    _ => self.work.push(Work::Symbol(id, *symbol)),
                },
            }
        }
    }

    fn use_symbol(&mut self, id: ModuleId, symbol: SymbolId) {
        self.include(id);
        self.modules[id.index()].demanded.insert(symbol);
        if let Some(binding) = self.linked.binding(id, symbol) {
            self.work.push(Work::Binding(binding.clone()));
            return;
        }
        if let Some(parts) = self.by_symbol[id.index()].get(&symbol) {
            for &index in parts {
                self.work.push(Work::Part(id, index));
            }
        }
        if let Some(conditionals) = self.cond_by_symbol[id.index()].get(&symbol) {
            let module = &self.modules[id.index()];
            for &index in conditionals.iter().filter(|&&index| module.live[module.conditionals[index].part]) {
                self.work.push(Work::Conditional(id, index));
            }
        }
    }

    fn use_binding(&mut self, binding: Binding) {
        match binding {
            Binding::Symbol { module, symbol } => self.work.push(Work::Symbol(module, symbol)),
            Binding::DefaultValue { module, node } => {
                self.include(module);
                if let Some(index) = self.modules[module.index()].parts.iter().position(|p| p.default_value == Some(node)) {
                    self.work.push(Work::Part(module, index));
                }
            }
            Binding::Namespace(module) => {
                self.work.push(Work::Module(module));
                self.work.push(Work::AllExports(module));
            }
            Binding::CommonJs { module, .. } => self.work.push(Work::Full(module)),
            Binding::External { .. } => {}
        }
    }

    fn all_exports(&mut self, id: ModuleId) {
        if std::mem::replace(&mut self.exports_done[id.index()], true) {
            return;
        }
        self.include(id);
        if self.graph.module(id).kind != ModuleKind::Esm {
            return;
        }
        self.work.extend(self.linked.exports(self.graph, id).iter().map(|(_, binding)| Work::Binding(binding.clone())));
        // (And all of the CommonJS modules it has an `export *` of.)
        self.work.extend(crate::link::open_stars(self.graph, id).into_iter().filter_map(|star| if let crate::link::OpenStar::CommonJs(m) = star { Some(Work::Full(m)) } else { None }));
    }
}

/// `"name" in a`: the identifier and the name.
pub(crate) fn name_in(ast: &crate::ast::Ast, semantic: &crate::semantic::Semantic, node: NodeId) -> Option<(SymbolId, String)> {
    use crate::ast::NodeKind;
    let NodeKind::Binary { op: crate::ast::BinOp::In, left, right } = ast[node].kind else { return None };
    let (NodeKind::Str(name), NodeKind::Ident(_)) = (ast[left].kind, ast[right].kind) else { return None };
    semantic.symbol_of(right).map(|symbol| (symbol, ast.atom(name).to_string()))
}

/// `a.b.c` with plain property names: the base identifier and the names, outermost last (at least two).
pub(crate) fn member_path(ast: &crate::ast::Ast, semantic: &crate::semantic::Semantic, node: NodeId) -> Option<(SymbolId, Vec<String>)> {
    use crate::ast::{NodeKind, flags};
    let mut names = Vec::new();
    let mut at = node;
    loop {
        let NodeKind::Member { object, prop } = ast[at].kind else { return None };
        if ast[at].has(flags::COMPUTED) || ast[at].has(flags::OPTIONAL) {
            return None;
        }
        let NodeKind::PropName(name) = ast[prop].kind else { return None };
        names.push(ast.atom(name).to_string());
        match ast[object].kind {
            NodeKind::Member { .. } => at = object,
            NodeKind::Ident(_) => {
                names.reverse();
                return semantic.symbol_of(object).map(|symbol| (symbol, names));
            }
            _ => return None,
        }
    }
}

/// Follows `names` through namespaces from `target`: the binding the first name that is not a namespace stands for (or the last
/// name), and how many names that took. `None` when a name is not exported.
pub(crate) fn follow_namespaces(graph: &Graph, target: ModuleId, names: &[String]) -> Option<(Binding, usize)> {
    let mut module = target;
    for (i, name) in names.iter().enumerate() {
        let binding = resolve_export(graph, module, name)?;
        match binding {
            Binding::Namespace(next) if i + 1 < names.len() => module = next,
            _ => return Some((binding, i + 1)),
        }
    }
    None
}

/// What `collect_uses` needs to tell writes of properties of fresh objects from other statements.
struct CondCtx<'a> {
    fresh: &'a Fresh,
    purity: &'a Purity<'a>,
    found: std::cell::RefCell<Vec<Conditional>>,
    /// The part that is looked at.
    part: std::cell::Cell<usize>,
    /// The branches that run when a global is a function (`if (typeof HTMLElement === "function") { .. }`), and which: a class may extend it there.
    checked: std::cell::RefCell<Vec<(NodeId, crate::ast::Atom)>>,
}

impl CondCtx<'_> {
    /// `X = class extends HTMLElement { .. };` directly in such a branch: `X` and the class.
    fn class_of_checked(&self, ast: &crate::ast::Ast, semantic: &crate::semantic::Semantic, root: crate::semantic::ScopeId, stmt: NodeId) -> Option<(SymbolId, NodeId)> {
        use crate::ast::NodeKind;
        let checked = self.checked.borrow();
        if checked.is_empty() {
            return None;
        }
        let &(_, global) = checked.iter().find(|(branch, _)| match ast[*branch].kind {
            NodeKind::Block(list) => ast.list(list).contains(&stmt),
            _ => *branch == stmt,
        })?;
        variable_write(ast, semantic, root, stmt).filter(|&(_, value)| self.purity.is_pure_class_of(value, global))
    }
}

/// The module-level names whose value is made here and held by nothing else: a function or class declaration, or a `var`/`let`/`const` that is
/// given an object, array, function or class and never assigned again. A write to a property of one can only be seen through its name.
/// A class with an accessor, a computed key or a decorator is left out (a write could run a setter), as is an object with an accessor or a
/// `__proto__` key, and a class whose superclass is not one of these classes.
#[derive(Default)]
struct Fresh {
    /// A write to `X.p` can be left out.
    values: crate::fxhash::FastSet<SymbolId>,
    /// A write to `X.prototype.p` can be left out too: `X` is a function or class whose prototype is the one it was made with.
    prototypes: crate::fxhash::FastSet<SymbolId>,
}

/// The names that `reshaped` code gives another prototype, or a property that a later write would run: `(for every write, for the prototype)`.
/// `X.prototype = ..`, `X.__proto__ = ..`, `Object.defineProperty(X.prototype, ..)`, `Object.setPrototypeOf(X, ..)` and their like.
fn reshaped(ast: &crate::ast::Ast, semantic: &crate::semantic::Semantic) -> (crate::fxhash::FastSet<SymbolId>, crate::fxhash::FastSet<SymbolId>) {
    use crate::ast::NodeKind;
    let name_of = |n: NodeId| matches!(ast[n].kind, NodeKind::Ident(_)).then(|| semantic.symbol_of(n)).flatten();
    let named = |n: NodeId| match ast[n].kind {
        NodeKind::PropName(a) | NodeKind::Str(a) => Some(ast.atom(a)),
        _ => None,
    };
    // Each name, and whether it is given another prototype only. It does not matter where the code is, so the nodes are taken as they lie in
    // memory, which is several times as fast as following the tree. (A node the parser made and dropped says one name too many at worst.)
    let look = |n: NodeId, found: &mut Vec<(SymbolId, bool)>| {
        match ast[n].kind {
            NodeKind::Assign { target, .. } => {
                let NodeKind::Member { object, prop } = ast[target].kind else { return };
                if matches!(named(prop), Some("prototype" | "__proto__")) {
                    found.extend(name_of(object).map(|s| (s, true)));
                    // `X.prototype.__proto__ = ..` gives the prototype a chain.
                    if let NodeKind::Member { object, .. } = ast[object].kind {
                        found.extend(name_of(object).map(|s| (s, true)));
                    }
                }
            }
            NodeKind::Call { callee, args } => {
                let NodeKind::Member { object, prop } = ast[callee].kind else { return };
                let NodeKind::Ident(global) = ast[object].kind else { return };
                if !matches!(ast.atom(global), "Object" | "Reflect") || semantic.symbol_of(object).is_some() || !matches!(named(prop), Some("defineProperty" | "defineProperties" | "setPrototypeOf" | "set")) {
                    return;
                }
                let Some(&first) = ast.list(args).first() else { return };
                match ast[first].kind {
                    NodeKind::Member { object, .. } => found.extend(name_of(object).map(|s| (s, true))),
                    _ => found.extend(name_of(first).map(|s| (s, false))),
                }
            }
            _ => {}
        }
    };
    let (mut all, mut prototype) = (crate::fxhash::FastSet::default(), crate::fxhash::FastSet::default());
    let found = crate::par::gather(ast.node_count(), 1 << 16, |range| {
        let mut found = Vec::new();
        crate::ast::Ast::numbered(range).for_each(|n| look(n, &mut found));
        found
    });
    for (symbol, only_prototype) in found {
        if only_prototype { prototype.insert(symbol) } else { all.insert(symbol) };
    }
    (all, prototype)
}

fn fresh_values(ast: &crate::ast::Ast, semantic: &crate::semantic::Semantic, body: crate::ast::List) -> Fresh {
    use crate::ast::{flags, MethodKind, NodeKind, PropKind};
    let (reshaped_all, reshaped_prototype) = reshaped(ast, semantic);
    // `prototypes`: the classes declared so far, which a plain class may extend.
    let plain_class = |class: NodeId, prototypes: &crate::fxhash::FastSet<SymbolId>| -> bool {
        let NodeKind::Class { superclass, members, .. } = ast[class].kind else { return false };
        superclass.is_none_or(|s| matches!(ast[s].kind, NodeKind::Ident(_)) && semantic.symbol_of(s).is_some_and(|s| prototypes.contains(&s)))
            && ast.decorators_of(class).is_empty()
            && ast.list(members).iter().all(|&m| match ast[m].kind {
                NodeKind::ClassMethod { kind: MethodKind::Method | MethodKind::Constructor, .. } => !ast[m].has(flags::COMPUTED) && ast.decorators_of(m).is_empty(),
                NodeKind::ClassField { .. } => !ast[m].has(flags::COMPUTED) && !ast[m].has(flags::ACCESSOR) && ast.decorators_of(m).is_empty(),
                _ => false,
            })
    };
    let plain_object = |object: NodeId| -> bool {
        let NodeKind::Object(list) = ast[object].kind else { return false };
        ast.list(list).iter().all(|&p| match ast[p].kind {
            NodeKind::Property { key, kind: PropKind::Init | PropKind::Method, .. } => !ast[p].has(flags::COMPUTED) && !matches!(ast[key].kind, NodeKind::PropName(a) | NodeKind::Str(a) if ast.atom(a) == "__proto__"),
            _ => false,
        })
    };
    let mut out = Fresh::default();
    for &stmt in ast.list(body) {
        let declaration = match ast[stmt].kind {
            NodeKind::ExportNamed(export) => ast.export(export).decl.unwrap_or(stmt),
            _ => stmt,
        };
        // The name, and whether it is something with a prototype of its own.
        let mut found: Vec<(SymbolId, bool)> = Vec::new();
        match ast[declaration].kind {
            NodeKind::Function { name: Some(n), .. } if ast[declaration].has(flags::DECL) => found.extend(semantic.symbol_of(n).map(|s| (s, !ast[declaration].has(flags::ASYNC)))),
            NodeKind::Class { name: Some(n), .. } if ast[declaration].has(flags::DECL) && plain_class(declaration, &out.prototypes) => found.extend(semantic.symbol_of(n).map(|s| (s, true))),
            NodeKind::VarDecl { decls, .. } => {
                for &d in ast.list(decls) {
                    let NodeKind::VarDeclarator { target, init: Some(init) } = ast[d].kind else { continue };
                    if !matches!(ast[target].kind, NodeKind::BindingIdent(_)) {
                        continue;
                    }
                    let (fresh, class) = match ast[init].kind {
                        NodeKind::Function { .. } | NodeKind::Array(_) => (true, false),
                        NodeKind::Object(_) => (plain_object(init), false),
                        NodeKind::Class { .. } => (plain_class(init, &out.prototypes), true),
                        _ => (false, false),
                    };
                    let Some(symbol) = semantic.symbol_of(target) else { continue };
                    let s = semantic.symbol(symbol);
                    if fresh && s.writes == 1 && s.flags & crate::semantic::symbol_flags::DYNAMIC == 0 {
                        found.push((symbol, class));
                    }
                }
            }
            _ => {}
        }
        for (symbol, prototype) in found {
            if reshaped_all.contains(&symbol) {
                continue;
            }
            out.values.insert(symbol);
            if prototype && !reshaped_prototype.contains(&symbol) {
                out.prototypes.insert(symbol);
            }
        }
    }
    out
}

/// `X.p = value;` or `X.prototype.p = value;` as a statement, where `X` is a fresh value of the module (`fresh_values`), the property is named plainly and the value has
/// no effect: `X` and the value. Or `X = value;` where `X` is a variable of the module: what is put into a variable that nothing reads is not needed.
fn conditional_write(ast: &crate::ast::Ast, semantic: &crate::semantic::Semantic, root: crate::semantic::ScopeId, fresh: &Fresh, purity: &Purity, stmt: NodeId) -> Option<(SymbolId, NodeId)> {
    use crate::ast::{flags, AssignOp, NodeKind};
    let NodeKind::ExprStmt(e) = ast[stmt].kind else { return None };
    if ast[stmt].has(flags::DIRECTIVE) {
        return None;
    }
    let NodeKind::Assign { op: AssignOp::Assign, target, value } = ast[e].kind else { return None };
    if matches!(ast[target].kind, NodeKind::Ident(_)) {
        return variable_write(ast, semantic, root, stmt).filter(|_| value_is_free(ast, semantic, fresh, purity, value));
    }
    let NodeKind::Member { object, prop } = ast[target].kind else { return None };
    let plain = match ast[prop].kind {
        NodeKind::PropName(_) => !ast[target].has(flags::COMPUTED),
        NodeKind::Str(_) => ast[target].has(flags::COMPUTED),
        _ => false,
    };
    if !plain || matches!(ast[prop].kind, NodeKind::PropName(a) | NodeKind::Str(a) if ast.atom(a) == "__proto__") {
        return None;
    }
    // `X.p`, or `X.prototype.p`.
    let (name, names) = match ast[object].kind {
        NodeKind::Member { object: name, prop } if !ast[object].has(flags::COMPUTED) && matches!(ast[prop].kind, NodeKind::PropName(a) if ast.atom(a) == "prototype") => (name, &fresh.prototypes),
        _ => (object, &fresh.values),
    };
    if !matches!(ast[name].kind, NodeKind::Ident(_)) {
        return None;
    }
    let symbol = semantic.symbol_of(name)?;
    (semantic.symbol(symbol).scope == root && names.contains(&symbol) && value_is_free(ast, semantic, fresh, purity, value)).then_some((symbol, value))
}

/// `X = value;` as a statement, where `X` is a variable of the module: `X` and the value, whatever effect that has.
fn variable_write(ast: &crate::ast::Ast, semantic: &crate::semantic::Semantic, root: crate::semantic::ScopeId, stmt: NodeId) -> Option<(SymbolId, NodeId)> {
    use crate::ast::{AssignOp, NodeKind};
    let NodeKind::ExprStmt(e) = ast[stmt].kind else { return None };
    let NodeKind::Assign { op: AssignOp::Assign, target, value } = ast[e].kind else { return None };
    if !matches!(ast[target].kind, NodeKind::Ident(_)) {
        return None;
    }
    let symbol = semantic.symbol_of(target)?;
    let found = semantic.symbol(symbol);
    // (Before its `let` an assignment throws.)
    let plain = match found.kind {
        SymbolKind::Var => true,
        SymbolKind::Let => found.decl.is_some_and(|d| ast[d].span.start < ast[stmt].span.start),
        _ => false,
    };
    (plain && found.scope == root && found.flags & crate::semantic::symbol_flags::DYNAMIC == 0).then_some((symbol, value))
}

/// Whether making the value of a conditional write has no effect: it is pure, or an array or object of such values and of properties read from
/// fresh values (`[X.prototype.get]`), which have no getter that could run.
fn value_is_free(ast: &crate::ast::Ast, semantic: &crate::semantic::Semantic, fresh: &Fresh, purity: &Purity, value: NodeId) -> bool {
    use crate::ast::{flags, NodeKind, PropKind};
    let free = |v: NodeId| value_is_free(ast, semantic, fresh, purity, v);
    if purity.expr_is_pure(value) {
        return true;
    }
    match ast[value].kind {
        NodeKind::Array(list) => ast.list(list).iter().all(|&v| free(v)),
        NodeKind::Object(list) => ast.list(list).iter().all(|&p| match ast[p].kind {
            NodeKind::Property { value, kind: PropKind::Init, .. } => !ast[p].has(flags::COMPUTED) && free(value),
            _ => false,
        }),
        NodeKind::Member { object, prop } => {
            if ast[value].has(flags::COMPUTED) || !matches!(ast[prop].kind, NodeKind::PropName(a) if ast.atom(a) != "__proto__") {
                return false;
            }
            let (name, names) = match ast[object].kind {
                NodeKind::Member { object: name, prop } if !ast[object].has(flags::COMPUTED) && matches!(ast[prop].kind, NodeKind::PropName(a) if ast.atom(a) == "prototype") => (name, &fresh.prototypes),
                _ => (object, &fresh.values),
            };
            matches!(ast[name].kind, NodeKind::Ident(_)) && semantic.symbol_of(name).is_some_and(|s| names.contains(&s))
        }
        _ => false,
    }
}

/// The bytes of the member or the path of `u`, with dots between its names.
fn name_bytes(u: &Use) -> impl Iterator<Item = u8> + '_ {
    let names: &[String] = match u {
        Use::Symbol(_) => &[],
        Use::Member(_, name) | Use::Has(_, name) => std::slice::from_ref(name),
        Use::Path(_, names) => names,
    };
    names.iter().enumerate().flat_map(|(i, name)| (i > 0).then_some(b'.').into_iter().chain(name.bytes()))
}

/// Every module-level name the subtree at `root_node` refers to, however deeply nested.
fn collect_uses(ast: &crate::ast::Ast, semantic: &crate::semantic::Semantic, root: crate::semantic::ScopeId, defines: Option<&crate::define::Defines>, enums: Option<(&EnumTable, &Linked)>, id: ModuleId, root_node: NodeId, stack: &mut Vec<NodeId>, cond: Option<&CondCtx>) -> Vec<Use> {
    use crate::ast::{BinOp, NodeKind};
    let mut uses = Vec::new();
    stack.push(root_node);
    let mut written = crate::fxhash::FastSet::default();
    while let Some(node) = stack.pop() {
        let kind = ast[node].kind;
        // (This runs for every node of a program. What only one kind of node needs is asked for that kind alone.)
        match kind {
            NodeKind::Assign { target, .. } => {
                written.insert(target);
            }
            NodeKind::Update { arg, .. } | NodeKind::Unary { op: crate::ast::UnaryOp::Delete, arg } => {
                written.insert(arg);
            }
            NodeKind::If { test, cons, .. } => {
                if let Some(c) = cond {
                    c.checked.borrow_mut().extend(c.purity.checked_function(test).map(|global| (cons, global)));
                }
            }
            _ => {}
        }
        // `X.p = value;` inside a function: used only when `X` is, so what it uses is a use of `X`'s and not of this statement's.
        if let (NodeKind::ExprStmt(e), Some(c), true) = (kind, cond, node != root_node) {
            if let Some((on, value)) = conditional_write(ast, semantic, root, c.fresh, c.purity, node).or_else(|| c.class_of_checked(ast, semantic, root, node)) {
                let mut inner = Vec::new();
                let uses = collect_uses(ast, semantic, root, defines, enums, id, value, &mut inner, cond);
                c.found.borrow_mut().push(Conditional { stmt: node, on: Some(on), part: c.part.get(), uses });
                continue;
            }
            // A call whose value nothing takes, of a function that only makes one: what its arguments use is not used by it.
            if matches!(ast[e].kind, NodeKind::Call { .. } | NodeKind::New { .. }) && c.purity.expr_is_pure(e) {
                c.found.borrow_mut().push(Conditional { stmt: node, on: None, part: c.part.get(), uses: Vec::new() });
                continue;
            }
        }
        // `config.debug` where nothing writes `config` is a value: the object is not used by it.
        if matches!(kind, NodeKind::Member { .. }) && !written.contains(&node) && defines.is_some_and(|d| d.frozen_value(ast, semantic, node).is_some()) {
            continue;
        }
        match kind {
            NodeKind::Ident(_) => {
                if let Some(symbol) = semantic.symbol_of(node) {
                    if semantic.symbol(symbol).scope == root {
                        uses.push(Use::Symbol(symbol));
                    }
                }
                continue;
            }
            NodeKind::Binary { op: crate::ast::BinOp::In, .. } => {
                if let Some((symbol, name)) = name_in(ast, semantic, node) {
                    if semantic.symbol(symbol).scope == root {
                        uses.push(Use::Has(symbol, name));
                        continue;
                    }
                }
            }
            NodeKind::Member { object: outer, .. } if matches!(ast[outer].kind, NodeKind::Member { .. }) && !written.contains(&node) => {
                if let Some((symbol, names)) = member_path(ast, semantic, node) {
                    if semantic.symbol(symbol).scope == root {
                        let first_is_enum = enums.is_some_and(|(table, linked)| table.member(linked, id, symbol, &names[0]).is_some());
                        if !first_is_enum {
                            uses.push(Use::Path(symbol, names));
                            continue;
                        }
                    }
                }
            }
            _ => {}
        }
        match ast[node].kind {
            NodeKind::Member { object, prop } => {
                let name = match ast[prop].kind {
                    NodeKind::PropName(name) if !ast[node].has(crate::ast::flags::COMPUTED) => Some(name),
                    NodeKind::Str(name) if ast[node].has(crate::ast::flags::COMPUTED) => Some(name),
                    _ => None,
                };
                if let (NodeKind::Ident(_), Some(name)) = (ast[object].kind, name) {
                    if let Some(symbol) = semantic.symbol_of(object) {
                        if semantic.symbol(symbol).scope == root {
                            if let Some((table, linked)) = enums {
                                if !written.contains(&node) && table.member(linked, id, symbol, ast.atom(name)).is_some() {
                                    continue;
                                }
                            }
                            if ast[node].has(crate::ast::flags::COMPUTED) {
                                uses.push(Use::Symbol(symbol));
                                continue;
                            }
                            uses.push(Use::Member(symbol, ast.atom(name).to_string()));
                            continue;
                        }
                    }
                }
            }
            _ => {}
        }
        // Names only a branch that never runs mentions are not used.
        match (kind, defines) {
            (NodeKind::If { .. } | NodeKind::Conditional { .. } | NodeKind::Binary { op: BinOp::LogAnd | BinOp::LogOr | BinOp::Nullish, .. }, Some(defines)) => {
                let dead = defines.dead_branch(ast, semantic, node).map(|d| d.node);
                ast.for_each_child(node, |child| {
                    if Some(child) != dead {
                        stack.push(child)
                    }
                });
            }
            (NodeKind::Block(_) | NodeKind::Case { .. }, Some(defines)) => {
                let rest = defines.dead_rest(ast, semantic, node).map_or(u32::MAX, |rest| ast[rest[0]].span.start);
                ast.for_each_child(node, |child| {
                    if ast[child].span.start < rest {
                        stack.push(child)
                    }
                });
            }
            _ => ast.for_each_child(node, |child| stack.push(child)),
        }
    }
    // By symbol, then by the name or the path as it is written.
    uses.sort_by(|a, b| {
        let symbol = |u: &Use| match u {
            Use::Symbol(s) | Use::Member(s, _) | Use::Path(s, _) | Use::Has(s, _) => s.index(),
        };
        symbol(a).cmp(&symbol(b)).then_with(|| name_bytes(a).cmp(name_bytes(b)))
    });
    uses.dedup();
    uses
}

/// The `const` declarations of an ES module's top level that name one plain name, by symbol: the initializer. Also a `let` or `var` that nothing
/// assigns after it (a library that was bundled already has only `var`).
fn top_level_consts(graph: &Graph, id: ModuleId) -> HashMap<SymbolId, NodeId> {
    let module = graph.module(id);
    let mut consts = HashMap::default();
    let (ModuleKind::Esm, Some(parsed)) = (module.kind, module.parsed.as_ref()) else { return consts };
    use crate::ast::NodeKind;
    let (ast, semantic) = (&parsed.ast, &parsed.semantic);
    let NodeKind::Program(body) = ast[ast.root].kind else { return consts };
    for &stmt in ast.list(body) {
        let declaration = match ast[stmt].kind {
            NodeKind::ExportNamed(export) => ast.export(export).decl.unwrap_or(stmt),
            _ => stmt,
        };
        if let NodeKind::VarDecl { kind, decls } = ast[declaration].kind {
            use crate::semantic::{scope_flags, symbol_flags};
            let stands = |sym: &SymbolId| {
                let symbol = semantic.symbol(*sym);
                kind == crate::ast::VarKind::Const || symbol.writes == 1 && symbol.flags & symbol_flags::DYNAMIC == 0 && semantic.scope(symbol.scope).flags & scope_flags::HAS_EVAL == 0
            };
            for &d in ast.list(decls) {
                if let NodeKind::VarDeclarator { target, init: Some(init) } = ast[d].kind {
                    if let Some(sym) = matches!(ast[target].kind, NodeKind::BindingIdent(_)).then(|| semantic.symbol_of(target)).flatten().filter(stands) {
                        consts.insert(sym, init);
                    }
                }
            }
        }
    }
    consts
}

/// Whether the module calls `eval` directly anywhere: the code it runs can read and assign every name of the module.
pub(crate) fn has_direct_eval(semantic: &crate::semantic::Semantic) -> bool {
    semantic.scope(semantic.root_scope()).flags & crate::semantic::scope_flags::HAS_EVAL != 0
}

/// The functions of an ES module's top level, by the symbol they declare: declarations, and `const name = () => ...`.
fn top_level_functions(graph: &Graph, id: ModuleId) -> HashMap<SymbolId, NodeId> {
    let module = graph.module(id);
    let mut functions = HashMap::default();
    let (ModuleKind::Esm, Some(parsed)) = (module.kind, module.parsed.as_ref()) else { return functions };
    use crate::ast::NodeKind;
    let (ast, semantic) = (&parsed.ast, &parsed.semantic);
    let NodeKind::Program(body) = ast[ast.root].kind else { return functions };
    for &stmt in ast.list(body) {
        let declaration = match ast[stmt].kind {
            NodeKind::ExportNamed(export) => ast.export(export).decl.unwrap_or(stmt),
            _ => stmt,
        };
        if let NodeKind::Function { name: Some(n), .. } = ast[declaration].kind {
            if ast[declaration].has(crate::ast::flags::DECL) {
                if let Some(sym) = semantic.symbol_of(n) {
                    functions.insert(sym, declaration);
                }
            }
        }
        if let NodeKind::VarDecl { kind: crate::ast::VarKind::Const, decls } = ast[declaration].kind {
            for &d in ast.list(decls) {
                let NodeKind::VarDeclarator { target, init: Some(init) } = ast[d].kind else { continue };
                if matches!((ast[target].kind, ast[init].kind), (NodeKind::BindingIdent(_), NodeKind::Function { .. })) {
                    functions.extend(semantic.symbol_of(target).map(|sym| (sym, init)));
                }
            }
        }
    }
    functions
}

/// The statements of a list in ranges of about `bytes` of source each, in order.
pub(crate) fn statement_ranges<'a>(ast: &crate::ast::Ast, statements: &'a [NodeId], bytes: u32) -> Vec<&'a [NodeId]> {
    let mut out = Vec::new();
    let (mut from, mut size) = (0, 0);
    for (i, &s) in statements.iter().enumerate() {
        size += ast[s].span.end - ast[s].span.start;
        if size >= bytes {
            out.push(&statements[from..=i]);
            (from, size) = (i + 1, 0);
        }
    }
    if from < statements.len() {
        out.push(&statements[from..]);
    }
    out
}

/// Splits an ES module's top level into parts. Other kinds of module have none.
fn build_parts(graph: &Graph, id: ModuleId, enums: Option<(&EnumTable, &Linked)>, world: Option<&crate::purity::World>) -> ModuleShake {
    build_parts_in(graph, id, enums, world, 32 << 10)
}

/// `build_parts`, with the statements shared out in ranges of `range` bytes.
fn build_parts_in(graph: &Graph, id: ModuleId, enums: Option<(&EnumTable, &Linked)>, world: Option<&crate::purity::World>, range: u32) -> ModuleShake {
    let module = graph.module(id);
    let (ModuleKind::Esm, Some(parsed)) = (module.kind, module.parsed.as_ref()) else { return ModuleShake::default() };
    use crate::ast::NodeKind;
    let (ast, semantic) = (&parsed.ast, &parsed.semantic);
    // Objects that nothing writes have the values of their properties here too: a branch they decide does not use what only it uses.
    let own_defines = enums.map(|(_, l)| l.frozen(graph)).and_then(|f| f.of(id)).map(|table| graph.defines.with_frozen(table));
    let defines = own_defines.as_ref().or(Some(&graph.defines)).filter(|d| !d.is_empty());
    let root = semantic.root_scope();
    let NodeKind::Program(body) = ast[ast.root].kind else { return ModuleShake::default() };
    let own_functions;
    let functions = match world {
        Some(w) => &w.declared[id.index()].functions,
        None => {
            own_functions = top_level_functions(graph, id);
            &own_functions
        }
    };
    let own_consts;
    let mut collected = HashMap::default();
    let consts = match world {
        Some(w) => &w.declared[id.index()].consts,
        None => {
            collected.extend(top_level_consts(graph, id));
            own_consts = collected;
            &own_consts
        }
    };
    let new_purity = || Purity { source: &module.source, ast, semantic, defines, pure_calls: &graph.pure_calls, functions: Some(functions), consts: Some(consts), world: world.map(|w| (w, id)), depth: std::cell::Cell::new(0), primitives: Vec::new() };
    let fresh = fresh_values(ast, semantic, body);
    // With a direct `eval` every statement stays, and so does every write inside a function.
    let eval = has_direct_eval(semantic);
    let split = |statements: &[NodeId]| -> (Vec<Part>, Vec<Conditional>) {
        let mut parts = Vec::new();
        let mut stack = Vec::new();
        let purity = new_purity();
        let cond = CondCtx { fresh: &fresh, purity: &purity, found: Default::default(), part: Default::default(), checked: Default::default() };
        for &stmt in statements {
            match ast[stmt].kind {
                NodeKind::Import(_) | NodeKind::ExportAll { .. } => continue,
                NodeKind::ExportNamed(export) if ast.export(export).decl.is_none() => continue,
                _ => {}
            }
            let mut declares = Vec::new();
            let mut default_value = None;
            let declaration = match ast[stmt].kind {
                NodeKind::ExportNamed(export) => ast.export(export).decl.unwrap_or(stmt),
                NodeKind::ExportDefault(value) => {
                    default_value = Some(value);
                    value
                }
                _ => stmt,
            };
            match ast[declaration].kind {
                NodeKind::Function { name: Some(n), .. } | NodeKind::Class { name: Some(n), .. } if ast[declaration].has(crate::ast::flags::DECL) => {
                    declares.extend(semantic.symbol_of(n));
                }
                NodeKind::TsEnum { name, .. } | NodeKind::TsNamespace { name, .. } => declares.extend(semantic.symbol_of(name)),
                NodeKind::VarDecl { decls, .. } => {
                    let mut idents = Vec::new();
                    for &d in ast.list(decls) {
                        if let NodeKind::VarDeclarator { target, .. } = ast[d].kind {
                            crate::semantic::binding_idents(ast, target, &mut idents);
                        }
                    }
                    declares.extend(idents.into_iter().filter_map(|i| semantic.symbol_of(i)));
                }
                _ => {}
            }
            let uses_of = |part: usize, root_node: NodeId, stack: &mut Vec<NodeId>| {
                cond.part.set(part);
                collect_uses(ast, semantic, root, defines, enums, id, root_node, stack, (!eval).then_some(&cond))
            };
            // A `var`/`let`/`const` of several declarators is one part for each, so that an unused one can go while the others stay.
            if let NodeKind::VarDecl { decls, .. } = ast[declaration].kind {
                let list = ast.list(decls);
                if list.len() > 1 {
                    for &d in list {
                        let NodeKind::VarDeclarator { target, init } = ast[d].kind else { continue };
                        let mut idents = Vec::new();
                        crate::semantic::binding_idents(ast, target, &mut idents);
                        let declares: Vec<SymbolId> = idents.into_iter().filter_map(|i| semantic.symbol_of(i)).collect();
                        // Destructuring reads properties and runs iterators, so only plain names are free of effects.
                        let effects = !(matches!(ast[target].kind, NodeKind::BindingIdent(_)) && init.is_none_or(|i| purity.expr_is_pure(i)));
                        let uses = uses_of(parts.len(), d, &mut stack);
                        parts.push(Part { stmt, declares, uses, effects, default_value: None, declarator: Some(d), on: None });
                    }
                    continue;
                }
            }
            // `X.p = value;` at the top: kept with `X` and not for its effect.
            if let Some((on, value)) = conditional_write(ast, semantic, root, &fresh, &purity, stmt) {
                let uses = uses_of(parts.len(), value, &mut stack);
                parts.push(Part { stmt, declares: Vec::new(), uses, effects: false, default_value: None, declarator: None, on: Some(on) });
                continue;
            }
            let uses = uses_of(parts.len(), stmt, &mut stack);
            parts.push(Part { stmt, declares, uses, effects: !purity.statement_is_pure(stmt), default_value, declarator: None, on: None });
        }
        (parts, cond.found.into_inner())
    };
    // The statements are looked at one by one, so those of a big module are shared out.
    let ranges = statement_ranges(ast, ast.list(body), range);
    let (mut parts, conditionals) = if ranges.len() < 4 || crate::par::workers() < 2 {
        split(ast.list(body))
    } else {
        let made = crate::par::map(ranges.len(), |i| crate::purity::record_reads(|| split(ranges[i])));
        let (mut parts, mut conditionals) = (Vec::new(), Vec::new());
        for ((more, found), read) in made {
            read.into_iter().for_each(crate::purity::note_read);
            let before: usize = parts.len();
            parts.extend(more);
            conditionals.extend(found.into_iter().map(|c| Conditional { part: c.part + before, ..c }));
        }
        (parts, conditionals)
    };
    if eval {
        parts.iter_mut().for_each(|p| p.effects = true);
    } else if graph.keeps_names {
        parts.iter_mut().filter(|p| !p.declares.is_empty() || p.default_value.is_some()).for_each(|p| p.effects = true);
    }
    let live = vec![false; parts.len()];
    let conditional_live = vec![false; conditionals.len()];
    ModuleShake { included: false, parts: parts.into(), live, demanded: Default::default(), demand_known: false, conditionals: conditionals.into(), conditional_live, removed: Default::default() }
}

#[cfg(test)]
mod tests;
