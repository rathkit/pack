//! Linking: connecting each import to the declaration it really refers to.
//!
//! `import { x } from "./a"` may name something `a` declares, something `a` re-exports from
//! `b` under another name, or something that arrives through `export *`. [`link`] follows
//! those chains (the specification's `ResolveExport`) and records, for every import binding
//! of every module, the [`Binding`] it ends up at. Everything later (tree-shaking, renaming,
//! chunking) works from that table, not from the import syntax.
//!
//! A name found through several `export *` that do not agree is ambiguous and an error when
//! imported. A name that is nowhere is an error too. Names that come from CommonJS, JSON or
//! external modules cannot be checked ahead of time; they link to a property lookup at run
//! time instead.

use crate::fxhash::FastMap as HashMap;

use crate::ast::NodeId;
use crate::graph::{Diagnostic, Edge, Graph, ModuleId, ModuleKind, Severity};
use crate::module::{ExportSource, ImportName};
use crate::semantic::SymbolId;

/// What an imported name ends up referring to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Binding {
    /// A declaration in an ES module.
    Symbol { module: ModuleId, symbol: SymbolId },
    /// The value of `export default <expression>`, which has no declaration of its own.
    DefaultValue { module: ModuleId, node: NodeId },
    /// `import * as ns` or `export * as ns`: the module's whole export object.
    Namespace(ModuleId),
    /// A name taken from a CommonJS or JSON module's exports. Whether it exists is only known
    /// when the code runs.
    CommonJs { module: ModuleId, name: ImportName },
    /// A name from a module left outside the bundle.
    External { specifier: String, name: ImportName },
}

impl Binding {
    /// Bindings the linker cannot check, as opposed to ones backed by a declaration.
    fn is_weak(&self) -> bool {
        matches!(self, Binding::CommonJs { .. } | Binding::External { .. })
    }
}

/// Where the imports of every module lead. The graph keeps it for the next build, which takes it when no file that changed imports or
/// exports anything else (see `graph::patch`).
#[derive(Debug, Default)]
pub struct Links {
    /// Indexed by module: each import binding's symbol and where it leads.
    pub imports: Vec<HashMap<SymbolId, Binding>>,
    /// Indexed by module: see `Linked::import_digest`.
    digests: std::sync::OnceLock<Vec<u64>>,
}

/// How many builds took the links of the last one; for tests.
pub static REUSED_LINKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The result of linking a graph.
#[derive(Debug, Default)]
pub struct Linked {
    pub links: std::sync::Arc<Links>,
    pub diagnostics: Vec<Diagnostic>,
    /// The objects nothing writes (`frozen`), worked out the first time something asks.
    frozen: std::sync::OnceLock<crate::frozen::Frozen>,
    /// What it is after each round of tree shaking that showed more to be constant; the last that is there counts.
    settled: [std::sync::OnceLock<crate::frozen::Frozen>; crate::shake::ROUNDS],
    /// By module, what `exports` found.
    exports: std::sync::OnceLock<Vec<std::sync::OnceLock<Vec<(String, Binding)>>>>,
}

impl Linked {
    /// The objects of the bundle that nothing writes, with the values of their properties that are known.
    pub fn frozen(&self, graph: &Graph) -> &crate::frozen::Frozen {
        self.settled.iter().rev().find_map(|round| round.get()).unwrap_or_else(|| self.first_frozen(graph))
    }

    /// `frozen` as it was before the program was shaken.
    pub(crate) fn first_frozen(&self, graph: &Graph) -> &crate::frozen::Frozen {
        self.frozen.get_or_init(|| crate::frozen::analyze(graph, self))
    }

    /// Another `frozen` from here on. False when there have been as many as there can be.
    pub(crate) fn settle(&self, frozen: crate::frozen::Frozen) -> bool {
        match self.settled.iter().find(|round| round.get().is_none()) {
            Some(round) => round.set(frozen).is_ok(),
            None => false,
        }
    }

    /// The names `import * as ns` would expose from `module`, sorted, and what each refers to. Following the names of a module that is made of
    /// `export *` is a search through every file it names, and several steps of a build ask, so it is done once.
    pub fn exports(&self, graph: &Graph, module: ModuleId) -> &[(String, Binding)] {
        let all = self.exports.get_or_init(|| graph.modules.iter().map(|_| Default::default()).collect());
        all[module.index()].get_or_init(|| exports_of(graph, module))
    }

    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(|d| d.severity == Severity::Error)
    }

    /// A number for where every import of `module` leads (whatever the order they are listed in).
    pub fn import_digest(&self, module: ModuleId) -> u64 {
        use std::hash::{Hash, Hasher};
        let of_module = |imports: &HashMap<SymbolId, Binding>| {
            imports
                .iter()
                .map(|entry| {
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    entry.hash(&mut h);
                    h.finish()
                })
                .fold(0u64, u64::wrapping_add)
        };
        self.links.digests.get_or_init(|| self.links.imports.iter().map(of_module).collect())[module.index()]
    }

    /// Where the import binding `symbol` of `module` leads. `None` for symbols that are not
    /// imports, and for imports that failed to link.
    pub fn binding(&self, module: ModuleId, symbol: SymbolId) -> Option<&Binding> {
        self.links.imports[module.index()].get(&symbol)
    }
}

enum Lookup {
    Found(Binding),
    NotFound,
    /// It leads to a module that was not read, since nothing asks for the name.
    Unasked,
    /// It leads to a file that was not found or has an error, which is reported: what it exports is not known, so nothing more is said.
    Gone,
    Ambiguous,
}

/// Resolves every import and re-export in the graph.
pub fn link(graph: &Graph) -> Linked {
    if let Some(links) = graph.kept_links.lock().unwrap().as_ref() {
        REUSED_LINKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Linked { links: links.clone(), ..Linked::default() };
    }
    let linker = Linker { graph };
    let mut linked = Linked::default();
    let mut imports = Vec::with_capacity(graph.modules.len());
    for module in &graph.modules {
        let mut bindings = HashMap::default();
        let record = &module.record;
        for entry in &record.imports {
            let origin = ImportSite { module: module.id, request: entry.request, name: &entry.name };
            let mut set = Vec::new();
            match linker.follow(&origin, &mut set) {
                Lookup::Found(binding) => {
                    bindings.insert(entry.local, binding);
                }
                Lookup::NotFound | Lookup::Unasked => linked.diagnostics.push(linker.missing(module.id, entry.request, &entry.name, graph.module(module.id).ast_pos(entry.node))),
                Lookup::Gone => {}
                Lookup::Ambiguous => linked.diagnostics.push(linker.ambiguous(module.id, entry.request, &entry.name, graph.module(module.id).ast_pos(entry.node))),
            }
        }
        // A re-export must name something that exists, though it binds nothing here.
        for export in &record.exports {
            let ExportSource::Indirect { request, name } = &export.source else { continue };
            let origin = ImportSite { module: module.id, request: *request, name };
            let mut set = Vec::new();
            match linker.follow(&origin, &mut set) {
                Lookup::Found(_) | Lookup::Unasked | Lookup::Gone => {}
                // In a TypeScript file `export { Draft } from './x'` may name a type, which is gone from the output (as `tsc` and esbuild treat it).
                Lookup::NotFound if module.parsed.as_ref().is_some_and(|p| p.is_ts) => {}
                Lookup::NotFound => linked.diagnostics.push(linker.missing(module.id, *request, name, graph.module(module.id).ast_pos(export.node))),
                Lookup::Ambiguous => linked.diagnostics.push(linker.ambiguous(module.id, *request, name, graph.module(module.id).ast_pos(export.node))),
            }
        }
        imports.push(bindings);
    }
    linked.links = std::sync::Arc::new(Links { imports, digests: Default::default() });
    if graph.keeps_modules && linked.diagnostics.is_empty() {
        *graph.kept_links.lock().unwrap() = Some(linked.links.clone());
    }
    linked.diagnostics.sort_by(|a, b| (&a.file, a.pos, &a.message).cmp(&(&b.file, b.pos, &b.message)));
    linked
}

/// What `name` means as an export of `module`, or `None` if it has none (or is ambiguous).
pub fn resolve_export(graph: &Graph, module: ModuleId, name: &str) -> Option<Binding> {
    match (Linker { graph }).resolve_export(module, name, &mut Vec::new()) {
        Lookup::Found(binding) => Some(binding),
        Lookup::NotFound | Lookup::Unasked | Lookup::Gone | Lookup::Ambiguous => None,
    }
}

/// Where an `export *` of a module leads when its names are known only to the running program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenStar {
    CommonJs(ModuleId),
    External(String),
}

/// What `module` has an `export *` of, itself or through the ES modules it has an `export *` of, whose names are not known: CommonJS modules and
/// those outside the bundle. In the order of the source, each once.
pub fn open_stars(graph: &Graph, module: ModuleId) -> Vec<OpenStar> {
    let (mut found, mut seen, mut stack) = (Vec::new(), Vec::new(), vec![Edge::Module(module)]);
    while let Some(edge) = stack.pop() {
        let star = match edge {
            Edge::Module(id) if graph.module(id).kind == ModuleKind::Esm => {
                if !seen.contains(&id) {
                    seen.push(id);
                    let module = graph.module(id);
                    stack.extend(module.record.star_exports.iter().rev().map(|&request| module.edges[request].clone()));
                }
                continue;
            }
            Edge::Module(id) if graph.module(id).kind == ModuleKind::CommonJs => OpenStar::CommonJs(id),
            Edge::External(spec) => OpenStar::External(spec),
            _ => continue,
        };
        if !found.contains(&star) {
            found.push(star);
        }
    }
    found
}

/// Whether `import * as ns` of `module` has `name` (`"name" in ns`), or `None` where only the running program knows: the name may come from
/// a CommonJS module or one outside the bundle, or the module that would have it was not read.
pub fn has_export(graph: &Graph, module: ModuleId, name: &str) -> Option<bool> {
    match (Linker { graph }).resolve_export(module, name, &mut Vec::new()) {
        Lookup::Found(binding) => (!binding.is_weak()).then_some(true),
        Lookup::NotFound | Lookup::Gone | Lookup::Ambiguous => Some(false),
        Lookup::Unasked => None,
    }
}

/// The names `import * as ns` would expose from `module`, sorted. Ambiguous `export *`
/// names are left out, as the specification does, and `default` is never inherited.
pub fn export_names(graph: &Graph, module: ModuleId) -> Vec<String> {
    exports_of(graph, module).into_iter().map(|(name, _)| name).collect()
}

/// How many exports of one module are looked up on several threads: each can be a search through all that the module has an `export *` of.
const MANY_EXPORTS: usize = 128;

fn exports_of(graph: &Graph, module: ModuleId) -> Vec<(String, Binding)> {
    let names: Vec<&str> = Linker { graph }.names_of(module).into_iter().collect();
    crate::par::gather(names.len(), MANY_EXPORTS, |some| names[some].iter().filter_map(|n| resolve_export(graph, module, n).map(|binding| (n.to_string(), binding))).collect())
}

/// What the exports of `module` whose name `wanted` accepts refer to: `export_names` and `resolve_export` of each, without resolving the
/// names nobody asks about.
pub fn exported_bindings(graph: &Graph, module: ModuleId, wanted: impl Fn(&str) -> bool) -> Vec<Binding> {
    Linker { graph }.names_of(module).into_iter().filter(|n| wanted(n)).filter_map(|n| resolve_export(graph, module, n)).collect()
}

struct Linker<'a> {
    graph: &'a Graph,
}

/// One import or re-export being followed: `name` from the module that `request` leads to.
struct ImportSite<'a> {
    module: ModuleId,
    request: usize,
    name: &'a ImportName,
}

impl<'a> Linker<'a> {
    /// What an import is that leads to no module. (Without an error that says why, its names are what is missing.)
    fn nowhere(&self) -> Lookup {
        if self.graph.diagnostics.iter().any(|d| d.severity == Severity::Error) { Lookup::Gone } else { Lookup::NotFound }
    }

    /// Finds what `site` refers to.
    fn follow(&self, site: &ImportSite<'a>, set: &mut Vec<(ModuleId, &'a str)>) -> Lookup {
        let module = self.graph.module(site.module);
        match &module.edges[site.request] {
            Edge::Unresolved => self.nowhere(),
            Edge::Unasked => Lookup::Unasked,
            Edge::External(specifier) => Lookup::Found(Binding::External { specifier: specifier.clone(), name: site.name.clone() }),
            Edge::Module(target) => match site.name {
                ImportName::Namespace => Lookup::Found(Binding::Namespace(*target)),
                ImportName::Default => self.resolve_export(*target, "default", set),
                ImportName::Named(name) => self.resolve_export(*target, name, set),
            },
        }
    }

    /// The specification's `ResolveExport`: what `name` means as an export of `module`.
    fn resolve_export(&self, module_id: ModuleId, name: &'a str, set: &mut Vec<(ModuleId, &'a str)>) -> Lookup {
        let module = self.graph.module(module_id);
        if module.kind != ModuleKind::Esm {
            let name = if name == "default" { ImportName::Default } else { ImportName::Named(name.to_string()) };
            return Lookup::Found(Binding::CommonJs { module: module_id, name });
        }
        // An `export *` looks for a name in one module after the other: most of them do not have it and lead nowhere.
        if module.record.star_exports.is_empty() && module.record.export(name).is_none() {
            return Lookup::NotFound;
        }
        // Coming back to a name already being resolved is a cycle with no answer.
        if set.iter().any(|(m, n)| *m == module_id && *n == name) {
            return Lookup::NotFound;
        }
        set.push((module_id, name));
        let result = self.resolve_in(module_id, name, set);
        set.pop();
        result
    }

    fn resolve_in(&self, module_id: ModuleId, name: &'a str, set: &mut Vec<(ModuleId, &'a str)>) -> Lookup {
        let module = self.graph.module(module_id);
        if let Some(entry) = module.record.export(name) {
            return match &entry.source {
                ExportSource::DefaultValue(node) => Lookup::Found(Binding::DefaultValue { module: module_id, node: *node }),
                ExportSource::Indirect { request, name } => self.follow(&ImportSite { module: module_id, request: *request, name }, set),
                ExportSource::Local(symbol) => {
                    // `import { x } from "m"; export { x }` re-exports `m`'s `x`.
                    match module.record.imports.iter().find(|i| i.local == *symbol) {
                        Some(import) => self.follow(&ImportSite { module: module_id, request: import.request, name: &import.name }, set),
                        None => Lookup::Found(Binding::Symbol { module: module_id, symbol: *symbol }),
                    }
                }
            };
        }
        // `export *` never passes on a default export.
        if name == "default" {
            return Lookup::NotFound;
        }
        let mut strong: Vec<Binding> = Vec::new();
        let mut weak: Option<Binding> = None;
        let (mut unasked, mut gone) = (false, false);
        for &request in &module.record.star_exports {
            let found = match &module.edges[request] {
                Edge::Unresolved => self.nowhere(),
                Edge::Unasked => Lookup::Unasked,
                Edge::External(specifier) => Lookup::Found(Binding::External { specifier: specifier.clone(), name: ImportName::Named(name.to_string()) }),
                Edge::Module(target) => self.resolve_export(*target, name, set),
            };
            match found {
                Lookup::Found(binding) if binding.is_weak() => {
                    weak.get_or_insert(binding);
                }
                Lookup::Found(binding) => {
                    if !strong.contains(&binding) {
                        strong.push(binding);
                    }
                }
                Lookup::Ambiguous => return Lookup::Ambiguous,
                Lookup::NotFound => {}
                Lookup::Unasked => unasked = true,
                Lookup::Gone => gone = true,
            }
        }
        match (strong.len(), weak) {
            (1, _) => Lookup::Found(strong.pop().unwrap()),
            (0, Some(weak)) => Lookup::Found(weak),
            (0, None) if unasked => Lookup::Unasked,
            (0, None) if gone => Lookup::Gone,
            (0, None) => Lookup::NotFound,
            _ => Lookup::Ambiguous,
        }
    }

    /// The names `module` exports, sorted: those of `export *` too, whether or not they mean one thing.
    fn names_of(&self, module: ModuleId) -> Vec<&'a str> {
        let mut names = Vec::new();
        self.collect_names(module, &mut names, &mut Vec::new(), true);
        names.sort_unstable();
        names.dedup();
        names
    }

    fn collect_names(&self, module_id: ModuleId, names: &mut Vec<&'a str>, seen: &mut Vec<ModuleId>, top: bool) {
        if seen.contains(&module_id) {
            return;
        }
        seen.push(module_id);
        let module = self.graph.module(module_id);
        if module.kind != ModuleKind::Esm {
            return;
        }
        for export in &module.record.exports {
            if top || export.exported != "default" {
                names.push(&export.exported);
            }
        }
        for &request in &module.record.star_exports {
            if let Edge::Module(target) = module.edges[request] {
                self.collect_names(target, names, seen, false);
            }
        }
    }

    fn describe(&self, module: ModuleId, request: usize, name: &ImportName) -> (String, String) {
        let from = &self.graph.module(module).record.requests[request].specifier;
        let name = match name {
            ImportName::Default => "default".to_string(),
            ImportName::Named(n) => n.clone(),
            ImportName::Namespace => "*".to_string(),
        };
        (from.clone(), name)
    }

    fn missing(&self, module: ModuleId, request: usize, name: &ImportName, pos: u32) -> Diagnostic {
        let (from, name) = self.describe(module, request, name);
        self.diagnostic(module, pos, format!("No matching export in '{from}' for import '{name}'"))
    }

    fn ambiguous(&self, module: ModuleId, request: usize, name: &ImportName, pos: u32) -> Diagnostic {
        let (from, name) = self.describe(module, request, name);
        self.diagnostic(module, pos, format!("Import '{name}' from '{from}' is ambiguous: several `export *` provide different bindings for it"))
    }

    fn diagnostic(&self, module: ModuleId, pos: u32, message: String) -> Diagnostic {
        Diagnostic { severity: Severity::Error, message, file: Some(self.graph.module(module).path.clone()), pos: Some(pos) }
    }
}

#[cfg(test)]
mod tests;
