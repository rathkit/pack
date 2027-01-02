//! The module graph: every file reachable from the entry points, parsed and linked to the
//! files it imports.
//!
//! Discovery runs on a pool of threads, each taking a file from a shared queue, reading and
//! parsing it, resolving what it imports, and queueing the files it has not seen. Threads
//! finish in an unpredictable order, so once discovery is done the modules are renumbered by
//! a depth-first walk from the entries: the same project always produces the same graph.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use crate::fxhash::HashedPath;
use crate::json::Json;
use crate::loader::{Asset, Language, Loader};
use crate::module::{ExportSource, ImportName, JsxOptions, ModuleRecord, Request, RequestKind};
use crate::parser::{ParseError, ParseOptions, Parsed, parse};
use crate::resolve::{FileSystem, Package, RealFs, ResolveKind, ResolveOptions, Resolver, normalize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModuleId(u32);

impl ModuleId {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// How a file's code is organized, which decides how the linker treats it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModuleKind {
    /// Uses `import`/`export`.
    Esm,
    /// A script that may use `require` and `module.exports`.
    CommonJs,
    /// A `.json` file: one value, exported as default.
    Json,
}

/// Where a request leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edge {
    Module(ModuleId),
    /// Left for the runtime to load: a Node built-in or a configured external.
    External(String),
    /// Could not be resolved; a diagnostic says why.
    Unresolved,
    /// Only passed on (`export { a } from "x"`), and nothing asks for the names: the module was not read (see `GraphOptions::skip_unasked`).
    Unasked,
}

pub struct Module {
    pub id: ModuleId,
    pub path: PathBuf,
    pub source: Arc<String>,
    /// The text of the file, when `source` is without what the build drops (see `dropped`).
    pub shown: Option<Arc<String>>,
    /// How many bytes were cut off the end of `source` once nothing read them any more (see `bundle::bundle_once`).
    pub cut_off: usize,
    pub kind: ModuleKind,
    /// `None` for JSON.
    pub parsed: Option<Tree>,
    /// Where the legal comments are, once `parsed` is gone (see `bundle::bundle_once`).
    pub legal: Vec<(u32, u32)>,
    pub record: ModuleRecord,
    /// One per entry of `record.requests`.
    pub edges: Vec<Edge>,
    /// The requests that are only followed when a name of theirs is asked for (see `Context::unasked`).
    pub passes: Vec<usize>,
    pub package: Option<Arc<Package>>,
    /// Whether the file may have effects when imported but unused (`sideEffects` in its
    /// `package.json`).
    pub side_effects: bool,
    /// A file copied to the output (the `file` loader).
    pub asset: Option<Asset>,
    /// A style sheet, whose text goes to a `.css` file; the module's own source is its JavaScript side.
    pub css: Option<CssSheet>,
    /// Modification time and size of the file when it was read, for builds that reuse modules (watching).
    pub stamp: Option<Stamp>,
    /// In a build with plugins, where the text of a module is theirs to say: how the text was read, if a module with the same text may stand in for it.
    read_as: Option<ReadAs>,
    /// The number the plugin host gave the text, when the text of the module is what the host sent and nothing else was done to it.
    loaded: Option<u64>,
    /// Where each request of the module was found, for builds that reuse modules and the places they found (watching with file events).
    pub targets: Option<Vec<Target>>,
    /// What the bundler works out from this module alone and keeps for the next build while the module itself is kept.
    pub memo: Memo,
}

/// The syntax tree of a module. Between the builds of a watching run that of a big program is let go (`release`), and the text is parsed again
/// should something ask for it, which a build after a change in another module seldom does.
pub struct Tree {
    held: std::sync::OnceLock<Box<Parsed>>,
    /// A direct `eval` at the top level or anywhere below, which may name anything.
    pub evals: bool,
    pub uses_jsx: bool,
    pub is_ts: bool,
    /// See `Parsed::waits`.
    pub waits: bool,
    again: Option<(Arc<String>, crate::parser::ParseOptions)>,
    /// How often each imported name is read, once the tree is let go.
    import_reads: HashMap<crate::semantic::SymbolId, u32>,
    /// What the names of the top level are, once the tree is let go.
    names: HashMap<crate::semantic::SymbolId, Box<str>>,
}

impl From<Parsed> for Tree {
    fn from(parsed: Parsed) -> Tree {
        let (evals, uses_jsx, is_ts, waits) = (crate::shake::has_direct_eval(&parsed.semantic), parsed.ast.uses_jsx, parsed.is_ts, parsed.waits);
        Tree { held: std::sync::OnceLock::from(Box::new(parsed)), evals, uses_jsx, is_ts, waits, again: None, import_reads: HashMap::default(), names: HashMap::default() }
    }
}

impl std::ops::Deref for Tree {
    type Target = Parsed;
    fn deref(&self) -> &Parsed {
        self.held.get_or_init(|| {
            let (source, options) = self.again.as_ref().expect("a tree that was let go can be made again");
            if std::env::var_os("RATHKIT_TIMING").is_some() {
                eprintln!("  a tree that was let go is made again ({} KB)", source.len() / 1024);
            }
            Box::new(parse(source, *options).expect("it was parsed before"))
        })
    }
}

impl Tree {
    /// Lets the tree go; what it was is handed back, to be dropped where that costs least.
    pub fn release(&mut self, source: &Arc<String>, record: &ModuleRecord) -> Option<Box<Parsed>> {
        let held = self.held.take()?;
        self.import_reads = record.imports.iter().map(|i| (i.local, held.semantic.symbol(i.local).reads)).collect();
        self.names = held.semantic.scope(held.semantic.root_scope()).symbols().iter().map(|&s| (s, held.ast.atom(held.semantic.symbol(s).name).into())).collect();
        self.again = Some((source.clone(), held.options));
        Some(held)
    }

    /// The tree, if it is not let go.
    pub fn held(&self) -> Option<&Parsed> {
        self.held.get().map(|p| &**p)
    }

    /// What the name of a symbol is.
    pub fn name_of(&self, symbol: crate::semantic::SymbolId) -> &str {
        match (self.held.get(), self.names.get(&symbol)) {
            (None, Some(name)) => name,
            _ => self.ast.atom(self.semantic.symbol(symbol).name),
        }
    }

    /// How often an imported name is read in the module.
    pub fn reads_of_import(&self, symbol: crate::semantic::SymbolId) -> u32 {
        match (self.held.get(), self.import_reads.get(&symbol)) {
            (None, Some(&reads)) => reads,
            _ => self.semantic.symbol(symbol).reads,
        }
    }

    pub fn into_parsed(self) -> Option<Box<Parsed>> {
        self.held.into_inner()
    }
}

/// What the bundler keeps with a module (see `bundle.rs`). It goes when the module does: a module that is read again starts empty.
#[derive(Default)]
pub struct Memo {
    /// The scan of the module: its edits and what registering them did; opaque here.
    pub scan: Mutex<Option<Box<dyn std::any::Any + Send>>>,
    /// The names the module uses, which the bundler avoids when it names what it moves to the top level.
    pub names: std::sync::OnceLock<Arc<ModuleNames>>,
    /// The parts tree shaking cuts the module into when nothing from outside it is known (`shake::keep_everything`), with the
    /// definitions of the build they were made under.
    pub parts: std::sync::OnceLock<(String, crate::shake::ModuleShake)>,
    /// The parts tree shaking cut a large module into, with what was known of the modules it reaches (see `shake::shake_entries`).
    pub shaken: Mutex<Option<crate::shake::Kept>>,
    /// The module's top-level `const` and function declarations, which tree shaking follows imported names to.
    pub declared: std::sync::OnceLock<crate::purity::Declared>,
    /// The enums the module declares (see `enums`).
    pub enums: std::sync::OnceLock<std::sync::Arc<crate::enums::Found>>,
    /// What the constant-parameter analysis found in the module (see `paramconst`).
    pub param_facts: Mutex<crate::paramconst::ModuleFacts>,
    /// What a CommonJS module does with its exports, and what the module reads of others (see `cjs_exports`).
    pub exports: crate::cjs_exports::Kept,
    /// The objects of the module nothing may write, and which of those it reads it does more with (see `frozen`).
    pub frozen: crate::frozen::Kept,
    /// The constants of the module, with a digest of what they were worked out from (see `topconst`).
    pub constants: Mutex<Option<(u64, Arc<Vec<crate::topconst::Candidate>>)>>,
    /// What is known of the names that have a second one, and of the default exports that are values (see `topconst`).
    pub named: Mutex<crate::fxhash::FastMap<crate::semantic::SymbolId, crate::topconst::Named>>,
    pub default_values: std::sync::OnceLock<Vec<crate::topconst::DefaultValue>>,
    /// The functions of a big CommonJS module that are used once (see `bundle`).
    pub used_once: std::sync::OnceLock<Arc<Vec<crate::bundle::UsedOnce>>>,
    /// Where the module is cut for the minifier, with the edits it was worked out for (see `bundle`).
    pub nest: Mutex<Option<(Vec<(u32, u32)>, Option<Arc<crate::bundle::Nest>>)>>,
    /// A number for what other modules can read of the module (see `Graph::reach_hashes`).
    pub interface: std::sync::OnceLock<u64>,
}

pub struct ModuleNames {
    /// The names of the module's free references (globals).
    pub unresolved: Vec<String>,
    /// The names an inner scope of the module declares (all of its names, for a module that is wrapped).
    pub nested: crate::fxhash::FastSet<String>,
}

/// A file's modification time and size.
pub type Stamp = (std::time::SystemTime, u64);

pub fn file_stamp(path: &Path) -> Option<Stamp> {
    std::fs::metadata(path).ok().filter(|m| m.is_file()).map(|m| (m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len()))
}

/// The stamp to keep with a module that is read now: `found` is what its file has, looked up after the files' clock said `clock`. A file that was written
/// in this very tick may be written again and have the same time and size. It gets a stamp that no file has and no other module, so that the next build
/// reads it again and takes nothing from this one that was made of its text.
fn stamp_to_keep(found: Stamp, clock: std::time::SystemTime) -> Stamp {
    static DOUBTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // (A file from the future, by a clock that was wrong, is not from this tick.)
    if found.0.duration_since(clock).is_ok_and(|ahead| ahead < std::time::Duration::from_secs(1)) {
        (found.0, u64::MAX - DOUBTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    } else {
        found
    }
}

/// What the text of a module is read as: by which rules, and in which language if that is not told by its name.
type ReadAs = (Mode, Option<&'static str>);

/// Modules from the last build, kept for the next: one whose file has not changed is not read, parsed or
/// scanned again; only its imports are resolved again.
#[derive(Default)]
pub struct ModuleCache {
    modules: Mutex<HashMap<PathBuf, Module>>,
    /// The graph of the last build, as it was: patched in place by a build for changes that leave every import where it was (see `patch_kept`).
    /// Its modules move to `modules` when a build has to walk the graph again.
    kept: Mutex<Option<Graph>>,
    /// What resolvers have learned about the file system, for as long as `reuse_resolutions` holds.
    resolver_memo: Mutex<Arc<crate::resolve::ResolverMemo>>,
    /// The files that changed since the last build, when the watcher hears of every change: any other module is as it was, without a look
    /// at its file.
    changed: Mutex<Option<std::collections::HashSet<PathBuf>>>,
    /// Whether a module that has not changed also keeps where its imports were found. That holds while every change to the
    /// folders involved (a file made, removed or renamed; a `package.json`) is heard of, and `forget_resolutions` is called for it.
    reuse_resolutions: std::sync::atomic::AtomicBool,
}

impl ModuleCache {
    fn take(&self, path: &Path, stamp: Stamp) -> Option<Module> {
        let mut modules = self.modules.lock().unwrap();
        match modules.get(path) {
            Some(m) if m.stamp == Some(stamp) => modules.remove(path),
            _ => None,
        }
    }

    /// The module kept under this name, if its text is this one and was read in the same way.
    /// The text of a module as the plugin host sent it, with the number the host gave it.
    fn loaded_text(&self, name: &Path) -> Option<(u64, Arc<String>)> {
        let modules = self.modules.lock().unwrap();
        let module = modules.get(name).filter(|m| m.cut_off == 0)?;
        Some((module.loaded?, module.source.clone()))
    }

    fn take_text(&self, name: &Path, text: &str, read_as: ReadAs) -> Option<Module> {
        let mut modules = self.modules.lock().unwrap();
        match modules.get(name) {
            Some(m) if m.read_as == Some(read_as) && m.cut_off == 0 && *m.source == text => modules.remove(name),
            _ => None,
        }
    }

    /// The memo for the resolver of a build: the last one's while resolutions are reused, else a new one.
    fn memo_for_build(&self) -> Arc<crate::resolve::ResolverMemo> {
        let mut memo = self.resolver_memo.lock().unwrap();
        if !self.reuse_resolutions.load(std::sync::atomic::Ordering::Relaxed) {
            *memo = Arc::default();
        }
        memo.clone()
    }

    /// The next build is for these changes, all of which the watcher heard of: a module whose file is not among them is not looked at.
    /// Asked for again before every build.
    pub fn changes_are_known(&self, changed: Option<std::collections::HashSet<PathBuf>>) {
        *self.changed.lock().unwrap() = changed;
    }

    /// The stamp a kept module has, when its file is known not to have changed.
    fn trusted_stamp(&self, path: &Path) -> Option<Stamp> {
        let changed = self.changed.lock().unwrap();
        if changed.as_ref()?.contains(path) {
            return None;
        }
        self.modules.lock().unwrap().get(path)?.stamp
    }

    /// Keeps the modules of a finished build.
    pub fn store(&self, graph: Graph) {
        self.modules.lock().unwrap().clear();
        *self.kept.lock().unwrap() = Some(graph);
    }

    /// The modules of the kept graph become the ones a walk takes from.
    fn spill(&self) {
        let Some(mut graph) = self.kept.lock().unwrap().take() else { return };
        crate::json_names::undo(&mut graph);
        let mut modules = self.modules.lock().unwrap();
        modules.clear();
        for module in graph.modules {
            if module.stamp.is_some() || module.read_as.is_some() {
                modules.insert(module.path.clone(), module);
            }
        }
    }

    /// Keep where imports were found, for modules that have not changed. Only for watchers that hear of every change in the folders.
    pub fn reuse_resolutions(&self, on: bool) {
        self.reuse_resolutions.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// Something was made, removed or renamed: imports are looked up again.
    pub fn forget_resolutions(&self) {
        self.spill();
        *self.resolver_memo.lock().unwrap() = Arc::default();
        for module in self.modules.lock().unwrap().values_mut() {
            module.targets = None;
        }
    }

    pub fn clear(&self) {
        *self.resolver_memo.lock().unwrap() = Arc::default();
        self.modules.lock().unwrap().clear();
        *self.kept.lock().unwrap() = None;
    }
}

/// The style sheet side of a module.
pub struct CssSheet {
    pub text: String,
    pub parsed: crate::css::Parsed,
    /// Class names are local to the sheet.
    pub local: bool,
    /// Mixed into local names so sheets with the same class name do not collide.
    pub seed: String,
}

impl Module {
    /// Where a syntax node of this module starts, as a byte offset into `source`.
    pub fn ast_pos(&self, node: crate::ast::NodeId) -> u32 {
        self.parsed.as_ref().map_or(0, |p| p.ast[node].span.start)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    /// Does not stop the build: an unresolvable `require` inside a `try` is a common
    /// optional-dependency pattern.
    Warning,
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub severity: Severity,
    pub message: String,
    pub file: Option<PathBuf>,
    /// Byte offset in `file`.
    pub pos: Option<u32>,
}

/// The files that the loader `copy` is for, and what their copies are called.
#[derive(Clone, Debug, Default)]
pub struct Copies {
    pub extensions: Vec<String>,
    pub names: String,
    pub public_path: String,
}

impl Copies {
    fn of(options: &GraphOptions) -> Copies {
        let extensions: Vec<String> = options.loaders.iter().filter(|(_, loader)| *loader == Loader::Copy).map(|(ext, _)| ext.clone()).collect();
        if extensions.is_empty() { Copies::default() } else { Copies { extensions, names: options.asset_names.clone(), public_path: options.public_path.clone() } }
    }

    pub fn has(&self, path: &str) -> bool {
        !self.extensions.is_empty() && Path::new(path).is_absolute() && self.extensions.iter().any(|ext| path.to_ascii_lowercase().ends_with(ext.as_str()))
    }
}

/// `--external ./lib/big.js`: files of the project that stay outside, and are imported from where they are. An edge to one is an outside module named by its
/// whole path, as one to a copy is (`Copies`).
#[derive(Clone, Debug, Default)]
pub struct OutsideFiles {
    /// Whole paths with `/`; one `*` stands for any text.
    pub patterns: Vec<String>,
    /// The folder the output is for.
    pub out_dir: PathBuf,
}

impl OutsideFiles {
    pub fn of(external: &[String], cwd: &Path, out_dir: PathBuf) -> OutsideFiles {
        let patterns = external.iter().filter(|name| name.starts_with("./") || name.starts_with("../") || Path::new(name.as_str()).is_absolute());
        OutsideFiles { patterns: patterns.map(|name| slashes(&crate::resolve::normalize(&cwd.join(name)))).collect(), out_dir }
    }

    pub fn has(&self, path: &Path) -> bool {
        !self.patterns.is_empty() && path.is_absolute() && {
            let path = slashes(path);
            self.patterns.iter().any(|pattern| external_matches(pattern, &path))
        }
    }

    /// The file from the folder of the output, with `/`.
    pub fn from_output(&self, path: &Path) -> String {
        let (from, to) = (slashes(&self.out_dir), slashes(path));
        let (from, to): (Vec<&str>, Vec<&str>) = (from.split('/').filter(|part| !part.is_empty()).collect(), to.split('/').filter(|part| !part.is_empty()).collect());
        let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
        format!("{}{}", "../".repeat(from.len() - common), to[common..].join("/"))
    }
}

fn slashes(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) { text.replace('\\', "/") } else { text.into_owned() }
}

pub struct Graph {
    pub jsx: JsxOptions,
    pub decorator_metadata: bool,
    /// Decorators are TypeScript's legacy kind (`experimentalDecorators`), not TC39's.
    pub experimental_decorators: bool,
    /// Fields of the classes in TypeScript files are assigned in the constructor (`useDefineForClassFields: false`).
    pub assign_fields: bool,
    /// Expressions replaced by constants, and the branches that follow from them.
    pub defines: crate::define::Defines,
    /// Indexed by `ModuleId`. In depth-first order from the entries.
    pub modules: Vec<Module>,
    pub entries: Vec<ModuleId>,
    pub diagnostics: Vec<Diagnostic>,
    /// `--pure`: names whose calls are free of effects.
    /// See `GraphOptions::keeps_names`.
    pub keeps_names: bool,
    pub pure_calls: Vec<String>,
    /// Files that are copied, and imported from where the copy is (`--loader:.node=copy`). An edge to one is an outside module named by its whole path.
    pub copies: Copies,
    pub outside_files: OutsideFiles,
    /// Directories read for `import.meta.glob`: a file added to one changes the build.
    pub watch_dirs: Vec<PathBuf>,
    /// The graph was built with a cache: its modules may be kept for another build, with what is worked out about them.
    pub keeps_modules: bool,
    /// The final names of the last build of this graph, with all they were made from; opaque here (see `Bundler::allocate_names`). A graph that is
    /// patched keeps them, with its module ids; one that is walked again starts without.
    pub kept_names: Mutex<Option<Box<dyn std::any::Any + Send>>>,
    /// Where the imports of the modules lead, when the graph has been linked without an error and nothing that decides it has changed since.
    pub kept_links: Mutex<Option<Arc<crate::link::Links>>>,
    /// What tree shaking came to in the last build of this graph.
    pub kept_shake: Mutex<Option<crate::shake::Answer>>,
    /// The variables that build took to be constant (see `frozen`).
    pub kept_settled: Mutex<crate::frozen::Settled>,
    /// The working folder and entry points the graph was built for (when built with a cache), so a later build for the same ones may patch it.
    pub built_for: Option<(PathBuf, Vec<String>)>,
    /// The JSON files that are modules of the values the program asks for (see `json_names`).
    pub json_names: crate::json_names::Changed,
}

impl Module {
    /// See `Graph::plain_entries`.
    fn is_plain(&self) -> bool {
        use crate::ast::NodeKind;
        let Some(parsed) = self.parsed.as_ref().filter(|tree| self.kind == ModuleKind::CommonJs && !tree.evals && !self.record.uses_commonjs_globals && !self.record.is_esm && self.css.is_none() && self.asset.is_none()) else { return false };
        // (A plugin makes its own of declarations, which are nothing by themselves.)
        if self.path.to_str().is_some_and(|path| path.ends_with(".d.ts")) {
            return false;
        }
        // (A function in a block is known around it in a script. In a bundle that is strict code it is written out for that, as in CommonJS: `hoist_block_functions`.)
        if parsed.semantic.scope(parsed.semantic.root_scope()).flags & crate::semantic::scope_flags::BLOCK_FUNCTIONS != 0 {
            return false;
        }
        let ast = &parsed.ast;
        if ast.ts_commonjs || parsed.semantic.unresolved().iter().any(|&id| matches!(ast[id].kind, NodeKind::Ident(name) if ast.atom(name) == "arguments")) {
            return false;
        }
        let mut open = vec![(ast.root, false)];
        while let Some((node, in_arrow)) = open.pop() {
            match ast[node].kind {
                NodeKind::This | NodeKind::With { .. } => return false,
                NodeKind::Return(_) if !in_arrow => return false,
                NodeKind::Function { .. } if !ast[node].has(crate::ast::flags::ARROW) => {}
                NodeKind::Function { .. } => ast.for_each_child(node, |child| open.push((child, true))),
                _ => ast.for_each_child(node, |child| open.push((child, in_arrow))),
            }
        }
        true
    }

    /// The text of the file as a source map shows it.
    pub fn text(&self) -> &str {
        self.shown.as_ref().unwrap_or(&self.source)
    }
}

impl Graph {
    /// An entry that is a plain script, with nothing of CommonJS in it, is code like that of an ES module: it needs no function around it, and what it
    /// does not use is left out. (`this` at the top is `{}` in CommonJS, `arguments` is there, and a `return` ends it: a file with one of them stays one.)
    pub fn plain_entries(&mut self) {
        let mut plain: Vec<ModuleId> = self.entries.iter().copied().filter(|&id| self.module(id).record.plain || self.module(id).is_plain()).collect();
        if !plain.is_empty() {
            for module in &self.modules {
                plain.retain(|id| !module.edges.iter().any(|edge| matches!(edge, Edge::Module(to) if to == id)));
            }
        }
        // (A module of the last build may have been one and be none now: something imports it. What was worked out from it as it was is of no use then.)
        for module in &mut self.modules {
            let is = plain.contains(&module.id);
            if module.record.plain != is {
                module.kind = if is { ModuleKind::Esm } else { ModuleKind::CommonJs };
                module.record.plain = is;
                module.memo = Memo::default();
                *self.kept_links.get_mut().unwrap() = None;
                *self.kept_shake.get_mut().unwrap() = None;
            }
        }
    }

    /// How the JSX of a module is compiled: as the project says, or the file itself.
    pub fn jsx_of<'a>(&'a self, module: &'a Module) -> &'a JsxOptions {
        module.record.jsx.as_deref().unwrap_or(&self.jsx)
    }

    /// Hashes, for every module at once, everything it can reach through its imports: which each is, its file as it was read (for an ES module,
    /// what other modules can read of it: its imports and exports), and where its own imports go; `also` adds what the caller knows of each. Modules that import each other are one unit, so this takes as long as the
    /// graph is large, where a walk from each module takes as long as the square of it.
    pub(crate) fn reach_hashes(&self, mut also: impl FnMut(ModuleId, &mut std::collections::hash_map::DefaultHasher)) -> Vec<u64> {
        use std::hash::{Hash, Hasher};
        let n = self.modules.len();
        let interface = |module: &Module| {
            *module.memo.interface.get_or_init(|| {
                let mut r = std::collections::hash_map::DefaultHasher::new();
                (format!("{:?}", module.record), module.side_effects).hash(&mut r);
                r.finish()
            })
        };
        // They are kept with the modules: the first build makes all of them, on all cores if they are many, and a later one the few that are new.
        let new: Vec<&Module> = self.modules.iter().filter(|m| m.kind == ModuleKind::Esm && m.parsed.is_some() && m.memo.interface.get().is_none()).collect();
        if crate::par::worth_it(new.len(), new.iter().map(|m| m.source.len()).sum()) {
            crate::par::map(new.len(), |i| interface(new[i]));
        }
        let own: Vec<u64> = (0..n)
            .map(|i| {
                let id = ModuleId(i as u32);
                let module = self.module(id);
                let mut h = std::collections::hash_map::DefaultHasher::new();
                (i, &module.path, format!("{:?}", module.kind)).hash(&mut h);
                // What another module can read of an ES module is its imports and exports (and the numbers `also` adds); the text of its
                // body does not reach them. The text of anything else (CommonJS, JSON, an asset, a style sheet) is read in more ways.
                if module.kind == ModuleKind::Esm && module.parsed.is_some() && module.asset.is_none() && module.css.is_none() {
                    interface(module).hash(&mut h);
                } else {
                    match module.stamp {
                        Some(stamp) => stamp.hash(&mut h),
                        None => (&module.source, &module.shown).hash(&mut h),
                    }
                }
                also(id, &mut h);
                for edge in &module.edges {
                    match edge {
                        Edge::Module(to) => (0u8, to.index()).hash(&mut h),
                        Edge::External(spec) => (1u8, spec).hash(&mut h),
                        Edge::Unresolved => 2u8.hash(&mut h),
                        Edge::Unasked => 3u8.hash(&mut h),
                    }
                }
                h.finish()
            })
            .collect();
        // Tarjan's components, iteratively; a component is complete after every component it imports.
        const NONE: u32 = u32::MAX;
        let mut index = vec![NONE; n];
        let mut low = vec![0u32; n];
        let mut on_stack = vec![false; n];
        let mut component = vec![NONE; n];
        let mut stack: Vec<usize> = Vec::new();
        let mut counter = 0u32;
        let mut sums: Vec<u64> = Vec::new();
        let targets = |i: usize| self.modules[i].edges.iter().filter_map(|e| if let Edge::Module(t) = e { Some(t.index()) } else { None });
        for root in 0..n {
            if index[root] != NONE {
                continue;
            }
            let mut work: Vec<(usize, Vec<usize>, usize)> = vec![(root, targets(root).collect(), 0)];
            index[root] = counter;
            low[root] = counter;
            counter += 1;
            stack.push(root);
            on_stack[root] = true;
            while let Some((v, next, at)) = work.last_mut() {
                let v = *v;
                if *at < next.len() {
                    let w = next[*at];
                    *at += 1;
                    if index[w] == NONE {
                        index[w] = counter;
                        low[w] = counter;
                        counter += 1;
                        stack.push(w);
                        on_stack[w] = true;
                        work.push((w, targets(w).collect(), 0));
                    } else if on_stack[w] {
                        low[v] = low[v].min(index[w]);
                    }
                    continue;
                }
                work.pop();
                if let Some((parent, _, _)) = work.last() {
                    low[*parent] = low[*parent].min(low[v]);
                }
                if low[v] == index[v] {
                    let id = sums.len() as u32;
                    let mut members = Vec::new();
                    while let Some(w) = stack.pop() {
                        on_stack[w] = false;
                        component[w] = id;
                        members.push(w);
                        if w == v {
                            break;
                        }
                    }
                    members.sort_unstable();
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    let mut below: Vec<u32> = Vec::new();
                    for &m in &members {
                        own[m].hash(&mut h);
                        below.extend(targets(m).map(|t| component[t]).filter(|&c| c != id));
                    }
                    below.sort_unstable();
                    below.dedup();
                    for c in below {
                        sums[c as usize].hash(&mut h);
                    }
                    sums.push(h.finish());
                }
            }
        }
        (0..n).map(|i| sums[component[i] as usize]).collect()
    }

    pub fn module(&self, id: ModuleId) -> &Module {
        &self.modules[id.index()]
    }

    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(|d| d.severity == Severity::Error)
    }
}

#[derive(Clone)]
pub struct GraphOptions {
    /// Plugins (Rollup, Vite, esbuild, webpack loaders) run by a Node process.
    pub plugins: Option<Arc<crate::plugins::PluginHost>>,
    pub resolve: ResolveOptions,
    pub jsx: JsxOptions,
    /// Emit the `design:*` metadata that dependency injection frameworks read.
    pub decorator_metadata: bool,
    /// Note which comments the output can leave out (set when it is not minified, which takes them out itself).
    pub drop_comments: bool,
    /// What the program is not to do in this build: see `dropped`.
    pub dropped: crate::dropped::Dropped,
    /// Use TypeScript's legacy decorators instead of the standard ones.
    pub experimental_decorators: bool,
    /// Fields of the classes in TypeScript files are assigned in the constructor (`useDefineForClassFields: false`).
    pub assign_fields: bool,
    pub strict_null_checks: bool,
    /// Loaders chosen by extension (with the dot, lowercase) before the defaults.
    pub loaders: Vec<(String, Loader)>,
    /// Extensions whose files are read as another language than their name says. An extension is in one of the two lists.
    pub languages: Vec<(String, Language)>,
    /// Names of copied files: `[name]`, `[hash]` and `[ext]` are filled in.
    pub asset_names: String,
    /// The names of worker scripts, when those are not the names of copied files.
    pub worker_names: Option<String>,
    /// Whether the text of a style sheet that a script imports (`./a.css?inline`) is minified.
    pub minify_inline_css: bool,
    /// What classes of CSS modules are called: a pattern with `[local]`, `[name]` and `[hash]`.
    pub css_module_names: Option<String>,
    /// `url()` stays as it is written, and no file is looked for.
    pub keep_css_urls: bool,
    /// The browsers that the style sheets in scripts are written for.
    pub css_target: Option<crate::target::Target>,
    /// What copied files' addresses start with.
    pub public_path: String,
    /// The command line gave it.
    pub public_path_given: bool,
    /// `--define`: expressions replaced by constants.
    pub defines: crate::define::Defines,
    /// `--pure`: names whose calls are free of effects (`styled.div`), as if each carried `/* @__PURE__ */`.
    pub pure_calls: Vec<String>,
    /// `--inject`: files whose exports stand in for the globals of the same names, in every module that uses one.
    pub inject: Vec<Inject>,
    /// Specifiers left out of the bundle: exact names, or a prefix ending in `/*`.
    pub external: Vec<String>,
    /// Those of them that are files.
    pub outside_files: OutsideFiles,
    /// Treat Node's built-in modules (`fs`, `node:path`, ...) as external.
    pub node_builtins: bool,
    /// A program for a browser: a Node built-in (`crypto`, `fs`) that no plugin supplies is an empty module, as in Vite, not an import the page cannot load.
    pub empty_builtins: bool,
    /// Leave every package import (a name that is not a path, nor made into one by an alias) out of the bundle.
    pub packages_external: bool,
    /// A program for a server (`--ssr`): an installed package that Node can load itself is left out of the bundle, as Vite does it.
    pub server: bool,
    /// Worker threads; 0 means one per core.
    pub threads: usize,
    /// Modules of the previous build to reuse when their files have not changed.
    pub cache: Option<Arc<ModuleCache>>,
    /// Module federation: remotes and shared packages are not bundled in the usual way.
    pub federation: Option<Arc<crate::federation::Federation>>,
    /// For a page in development: modules that a file without side effects only passes on are read when a name of theirs is asked for. What the
    /// entries export is asked for by no one, and `import { a } from "icons"` does not read a thousand icons. Not with plugins, which are told
    /// of every module.
    pub skip_unasked: bool,
    /// A JSON file that is only imported becomes a module of the values asked for (see `json_names`). Not where each module is a function of its own.
    pub json_names: bool,
    /// `--no-bundle`: each entry is compiled by itself. What it imports is left as written and not looked for, and a file that is not an ES module
    /// stays the script it is.
    pub alone: bool,
    /// With `alone`: what a file declares at its top stays, used or not.
    pub keeps_names: bool,
    /// `--stdin FILE`: the text of a file that need not exist.
    pub typed: Option<Arc<(PathBuf, String)>>,
    /// Builds a script on its own as an ES module (for `new Worker(new URL(...))` and `?worker`).
    pub worker_builder: Option<Arc<WorkerBuilder>>,
}

/// A script built alone: its output, or what went wrong.
pub type WorkerBuilder = dyn Fn(&Path, bool) -> Result<Vec<u8>, String> + Send + Sync;

impl Default for GraphOptions {
    fn default() -> Self {
        GraphOptions { languages: Vec::new(), alone: false, keeps_names: false, typed: None, minify_inline_css: false, css_target: None, css_module_names: None, keep_css_urls: false, worker_names: None, plugins: None, resolve: ResolveOptions::default(), jsx: JsxOptions::default(), decorator_metadata: false, drop_comments: false, dropped: Default::default(), experimental_decorators: false, assign_fields: false, strict_null_checks: false, loaders: Vec::new(), asset_names: "[name]-[hash]".to_string(), public_path: "./".to_string(), public_path_given: false, defines: Default::default(), pure_calls: Vec::new(), inject: Vec::new(), external: Vec::new(), outside_files: OutsideFiles::default(), node_builtins: true, empty_builtins: false, packages_external: false, server: false, threads: 0, cache: None, federation: None, skip_unasked: false, json_names: false, worker_builder: None }
    }
}

/// The files of the disk, and one that was given as text.
struct WithTyped {
    typed: Arc<(PathBuf, String)>,
    inner: RealFs,
}

impl FileSystem for WithTyped {
    fn is_file(&self, path: &Path) -> bool {
        path == self.typed.0 || self.inner.is_file(path)
    }

    fn is_dir(&self, path: &Path) -> bool {
        self.inner.is_dir(path)
    }

    fn read_to_string(&self, path: &Path) -> std::io::Result<String> {
        if path == self.typed.0 { Ok(self.typed.1.clone()) } else { self.inner.read_to_string(path) }
    }

    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        if path == self.typed.0 { Ok(self.typed.1.clone().into_bytes()) } else { self.inner.read(path) }
    }

    fn canonicalize(&self, path: &Path) -> std::io::Result<PathBuf> {
        if path == self.typed.0 { Ok(path.to_path_buf()) } else { self.inner.canonicalize(path) }
    }

    fn may_be_link(&self, path: &Path) -> bool {
        path != self.typed.0 && self.inner.may_be_link(path)
    }

    fn read_dir(&self, path: &Path) -> std::io::Result<Vec<(String, bool)>> {
        self.inner.read_dir(path)
    }
}

/// Builds the graph for `entries`, each a path relative to `cwd` or absolute.
pub fn build(cwd: &Path, entries: &[String], options: &GraphOptions) -> Graph {
    if let Some(typed) = &options.typed {
        return build_with_fs(Box::new(WithTyped { typed: typed.clone(), inner: RealFs::new() }), cwd, entries, options);
    }
    match &options.federation {
        // The modules the runtime needs exist only in memory, on top of the real files.
        Some(federation) => build_with_fs(Box::new(crate::federation::Overlay { federation: federation.clone(), inner: Box::new(RealFs::new()) }), cwd, entries, options),
        None => build_with_fs(Box::new(RealFs::new()), cwd, entries, options),
    }
}

/// The graph of one file of an ES module, with a stand-in for each module it imports, for a hot update that does not wait for
/// the whole build. `is_esm` answers for the modules of the last build. `None` when the file alone does not tell: plugins or
/// federation, a file that does not read or parse cleanly, anything but an ES module, or an import of what was not a module.
pub fn build_one(cwd: &Path, path: &Path, options: &GraphOptions, is_esm: &dyn Fn(&Path) -> Option<bool>) -> Option<Graph> {
    if options.plugins.is_some() || options.federation.is_some() {
        return None;
    }
    // What the last build learned about the file system, while that is trusted: an entry with hundreds of imports is not looked up again.
    let resolver = match &options.cache {
        Some(cache) => Resolver::with_memo(Box::new(RealFs::new()), options.resolve.clone(), cache.memo_for_build()),
        None => Resolver::with_fs(Box::new(RealFs::new()), options.resolve.clone()),
    };
    let state = (Mutex::new(Shared::default()), Condvar::new());
    let context = Context { cwd, resolver: &resolver, options, state: &state, ready: Default::default(), any_assets: Default::default(), with_effects: Default::default(), limit: 1 };
    let Processed { mut module, targets, diagnostics } = context.process(0, path, None).ok()?;
    if !diagnostics.is_empty() || module.kind != ModuleKind::Esm || module.css.is_some() || module.asset.is_some() {
        return None;
    }
    let mut stubs: Vec<Module> = Vec::new();
    module.id = ModuleId(0);
    module.edges = Vec::with_capacity(targets.len());
    for target in targets {
        let Target::Path(found) = target else { return None };
        let esm = is_esm(&found)?;
        let known = stubs.iter().position(|m| m.path == found);
        let index = known.unwrap_or_else(|| {
            let id = ModuleId(stubs.len() as u32 + 1);
            let kind = if esm { ModuleKind::Esm } else { ModuleKind::CommonJs };
            stubs.push(Module { id, path: found, source: Default::default(), shown: None, kind, parsed: None, legal: Vec::new(), cut_off: 0, record: Default::default(), edges: Vec::new(), passes: Vec::new(), package: None, side_effects: true, asset: None, css: None, stamp: None, read_as: None, loaded: None, targets: None, memo: Default::default() });
            stubs.len() - 1
        });
        module.edges.push(Edge::Module(ModuleId(index as u32 + 1)));
    }
    let mut modules = vec![module];
    modules.append(&mut stubs);
    Some(Graph { copies: Copies::default(), outside_files: OutsideFiles::default(), keeps_names: options.keeps_names, jsx: options.jsx.clone(), decorator_metadata: options.decorator_metadata, experimental_decorators: options.experimental_decorators, assign_fields: options.assign_fields, defines: options.defines.clone(), modules, entries: vec![ModuleId(0)], diagnostics: Vec::new(), pure_calls: options.pure_calls.clone(), watch_dirs: Vec::new(), keeps_modules: false, kept_names: Mutex::new(None), kept_links: Mutex::new(None), kept_shake: Mutex::new(None), kept_settled: Default::default(), built_for: None, json_names: Default::default() })
}

pub fn build_with_fs(fs: Box<dyn FileSystem>, cwd: &Path, entries: &[String], options: &GraphOptions) -> Graph {
    let resolver = Arc::new(match &options.cache {
        Some(cache) => Resolver::with_memo(fs, options.resolve.clone(), cache.memo_for_build()),
        None => Resolver::with_fs(fs, options.resolve.clone()),
    });
    // The plugin host asks for the bundler's own resolution (`this.resolve`, and when no plugin claims a request).
    if let Some(host) = &options.plugins {
        let shared_resolver = resolver.clone();
        let (jsx, assign_fields) = (options.jsx.clone(), options.assign_fields);
        host.set_compiler(Some(Arc::new(move |code: &str, id: &str| crate::transpile::for_plugins(code, id, &jsx, assign_fields))));
        let (external, builtins) = (options.external.clone(), options.node_builtins);
        let (server, alias) = (options.server, options.resolve.alias.clone());
        let root = cwd.to_path_buf();
        let has_effects = |found: &crate::resolve::Resolved| found.package.as_ref().is_none_or(|p| p.file_has_side_effects(&found.path));
        host.set_resolver(Some(Arc::new(move |source: &str, importer: Option<&str>, kind: &str| {
            if (builtins && is_node_builtin(source)) || external.iter().any(|e| external_matches(e, source)) {
                return Some(crate::plugins::Found { id: source.to_string(), external: true, side_effects: true, package: None });
            }
            let dir = importer.map(Path::new).and_then(|p| p.parent()).map(Path::to_path_buf).unwrap_or_else(|| root.clone());
            let kind = if matches!(kind, "require-call" | "require-resolve") { ResolveKind::Require } else { ResolveKind::Import };
            let found = match shared_resolver.resolve(&dir, source, kind) {
                Ok(found) => found,
                Err(_) => {
                    // As for an import: the file is looked for without the query, which stays on the module's name.
                    let (bare, query) = source.split_once('?').filter(|(bare, query)| !bare.is_empty() && !query.contains(['/', '\\']))?;
                    let found = shared_resolver.resolve(&dir, bare, kind).ok()?;
                    return Some(crate::plugins::Found { id: format!("{}?{query}", found.path.to_string_lossy()), external: false, side_effects: has_effects(&found), package: None });
                }
            };
            // (Whether the config leaves the package out is for the host to say, which has the config.)
            let package = (server && is_package_name(source) && !alias.iter().any(|a| a.matches(source))).then(|| loadable(&shared_resolver, &root, source, &found.path, kind));
            let package = package.map(|loads| (loads, shared_resolver.name_for_server(source, &found.path)));
            Some(crate::plugins::Found { id: found.path.to_string_lossy().into_owned(), external: false, side_effects: has_effects(&found), package })
        })));
    }
    if let Some(graph) = patch_kept(&resolver, cwd, entries, options) {
        return graph;
    }
    if let Some(cache) = &options.cache {
        cache.spill();
    }
    let mut diagnostics = Vec::new();
    let mut shared = Shared::default();
    let mut entry_slots = Vec::new();
    for entry in entries {
        // Plugins first: an entry may be a virtual module.
        if let Some(host) = &options.plugins {
            match host.resolve_id(entry, None, true, "import-statement") {
                Ok(Some(found)) if !found.external => {
                    entry_slots.push(shared.register(HashedPath::new(PathBuf::from(found.id))));
                    continue;
                }
                Ok(_) => {}
                Err(message) => {
                    diagnostics.push(Diagnostic { severity: Severity::Error, message: format!("Entry point: {message}"), file: None, pos: None });
                    continue;
                }
            }
        }
        // `.hidden/x.js` is a path, not a relative specifier: only `./` and `../` are.
        let specifier = entry_specifier(entry);
        // `app/root.tsx?client`: as for an import, the file is looked for without the query, which stays on the module's name.
        let with_query = || {
            let (bare, query) = specifier.rsplit_once('?').filter(|(bare, query)| !bare.is_empty() && !query.contains(['/', '\\']))?;
            let found = resolver.resolve(cwd, bare, ResolveKind::Import).ok()?;
            Some(PathBuf::from(format!("{}?{query}", found.path.to_string_lossy())))
        };
        // `astro/entrypoints/prerender`: no file of the project, but one of a package, as an import would find it.
        let of_package = || resolver.resolve(cwd, entry, ResolveKind::Import).ok().map(|found| found.path).filter(|_| is_package_name(entry));
        match resolver.resolve(cwd, &specifier, ResolveKind::Import).map(|found| found.path).or_else(|e| with_query().or_else(of_package).ok_or(e)) {
            Ok(path) => entry_slots.push(shared.register(HashedPath::new(path))),
            Err(e) => diagnostics.push(Diagnostic { severity: Severity::Error, message: format!("Entry point: {e}"), file: None, pos: None }),
        }
    }
    shared.diagnostics = diagnostics;
    for &slot in &entry_slots {
        let path = shared.paths[slot].clone();
        shared.entry_paths.insert(path);
    }
    if let Some(host) = &options.plugins {
        host.forget_ahead();
    }
    let threads = if options.threads == 0 { crate::par::workers() } else { options.threads };
    let state = (Mutex::new(shared), Condvar::new());
    let context = Context { cwd, resolver: &resolver, options, state: &state, ready: Default::default(), any_assets: Default::default(), with_effects: Default::default(), limit: threads.max(1) };
    // One worker to begin with: the others are started as files queue up that no one is waiting for. A small project is done before
    // sixteen threads have been started, and a chain of imports never has work for more than a few.
    state.0.lock().unwrap().spawned = 1;
    let caller = std::thread::current().id();
    crate::par::help(0, &|team| context.work(team, std::thread::current().id() == caller));
    // What was held back and is asked for after all is read, which may ask for more.
    loop {
        {
            let mut shared = state.0.lock().unwrap();
            if shared.held.is_empty() || !ask_held(&mut shared) {
                break;
            }
            (shared.spawned, shared.sleeping) = (1, 0);
        }
        crate::par::help(0, &|team| context.work(team, std::thread::current().id() == caller));
    }
    let shared = state.0.into_inner().unwrap();
    let mut graph = finish(shared, &entry_slots);
    graph.jsx = options.jsx.clone();
    graph.decorator_metadata = options.decorator_metadata;
    graph.experimental_decorators = options.experimental_decorators;
    graph.assign_fields = options.assign_fields;
    graph.defines = options.defines.clone();
    graph.pure_calls = options.pure_calls.clone();
    graph.copies = Copies::of(options);
    graph.outside_files = options.outside_files.clone();
    graph.keeps_names = options.keeps_names;
    graph.keeps_modules = options.cache.is_some();
    if options.cache.is_some() {
        graph.built_for = Some((cwd.to_path_buf(), entries.to_vec()));
    }
    if options.json_names && !graph.has_errors() {
        crate::json_names::apply(&mut graph);
    }
    graph
}

/// How many builds were a patch of the last graph (see `patch_kept`); for tests.
pub static PATCHED_BUILDS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The graph of the last build with the modules of the files that changed read again, when that cannot change which modules there
/// are or how they import each other: every changed file is a module of the graph, still reads and parses, and finds every one of its
/// imports where it was. Anything else (a file made or removed, a `package.json`, a new import) is for the walk.
fn patch_kept(resolver: &Resolver, cwd: &Path, entries: &[String], options: &GraphOptions) -> Option<Graph> {
    let cache = options.cache.as_ref()?;
    if options.plugins.is_some() || options.federation.is_some() || !cache.reuse_resolutions.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    let changed = cache.changed.lock().unwrap().clone()?;
    let mut graph = cache.kept.lock().unwrap().take()?;
    match patch(&mut graph, resolver, cwd, entries, options, &changed) {
        Some(()) => {
            graph.jsx = options.jsx.clone();
            graph.decorator_metadata = options.decorator_metadata;
            graph.experimental_decorators = options.experimental_decorators;
    graph.assign_fields = options.assign_fields;
            graph.defines = options.defines.clone();
            graph.pure_calls = options.pure_calls.clone();
    graph.copies = Copies::of(options);
    graph.outside_files = options.outside_files.clone();
    graph.keeps_names = options.keeps_names;
            PATCHED_BUILDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Some(graph)
        }
        None => {
            // Put back for the walk to take its modules from.
            *cache.kept.lock().unwrap() = Some(graph);
            None
        }
    }
}

fn patch(graph: &mut Graph, resolver: &Resolver, cwd: &Path, entries: &[String], options: &GraphOptions, changed: &std::collections::HashSet<PathBuf>) -> Option<()> {
    if graph.built_for.as_ref().is_none_or(|(c, e)| c != cwd || e != entries) || !graph.diagnostics.is_empty() || changed.is_empty() {
        return None;
    }
    let index: HashMap<&Path, usize> = graph.modules.iter().enumerate().map(|(i, m)| (m.path.as_path(), i)).collect();
    let mut slots = Vec::with_capacity(changed.len());
    for path in changed {
        let at = *index.get(path.as_path())?;
        // Files that are copied or whose use is not told by the file itself.
        if graph.modules[at].asset.is_some() || graph.modules[at].css.is_some() {
            return None;
        }
        // What a program asks of a JSON file may be more or less now.
        let of_json = |edge: &Edge| matches!(edge, Edge::Module(to) if crate::json_names::is_json(graph, *to));
        if options.json_names && (crate::json_names::is_json(graph, ModuleId(at as u32)) || graph.modules[at].edges.iter().any(of_json)) {
            return None;
        }
        slots.push(at);
    }
    let state = (Mutex::new(Shared::default()), Condvar::new());
    let context = Context { cwd, resolver, options, state: &state, ready: Default::default(), any_assets: Default::default(), with_effects: Default::default(), limit: 1 };
    let mut fresh = Vec::with_capacity(slots.len());
    for &at in &slots {
        let old = &graph.modules[at];
        let Ok(Processed { mut module, targets, diagnostics }) = context.process(at, &old.path, None) else { return None };
        if !diagnostics.is_empty() || module.stamp.is_none() || module.asset.is_some() || module.css.is_some() || targets.len() != old.edges.len() || module.record.requests.len() != targets.len() {
            return None;
        }
        for (target, edge) in targets.iter().zip(&old.edges) {
            let same = match (target, edge) {
                (Target::Path(p), Edge::Module(id)) => graph.modules[id.index()].path == *p,
                (Target::External(a), Edge::External(b)) => a == b,
                (Target::Unresolved, Edge::Unresolved) => true,
                (Target::Path(_), Edge::Unasked) => true,
                _ => false,
            };
            if !same {
                return None;
            }
        }
        module.id = old.id;
        module.edges = old.edges.clone();
        module.targets = Some(targets);
        fresh.push(module);
    }
    // Reading a module may have found folders to watch (`import.meta.glob`): that is for the walk, which collects them.
    if !state.0.lock().unwrap().watch_dirs.is_empty() {
        return None;
    }
    // Other names asked for may be of modules that were not read.
    if options.skip_unasked && slots.iter().zip(&fresh).any(|(&at, module)| !links_alike(&graph.modules[at], module)) {
        return None;
    }
    for (at, module) in slots.into_iter().zip(fresh) {
        if !links_alike(&graph.modules[at], &module) {
            *graph.kept_links.lock().unwrap() = None;
        }
        if !needs_alike(&graph.modules[at], &module, module.record.jsx.as_deref().unwrap_or(&options.jsx).automatic) {
            *graph.kept_shake.lock().unwrap() = None;
        }
        graph.modules[at] = module;
    }
    Some(())
}

/// Whether two readings of a module bring the same into the bundle besides what their statements use: the modules they ask for and how, a
/// direct `eval` (which may name any import), and what JSX calls.
fn needs_alike(a: &Module, b: &Module, automatic: bool) -> bool {
    let facts = |m: &Module| m.parsed.as_ref().map(|p| (p.evals, p.uses_jsx));
    a.side_effects == b.side_effects
        && a.record.jsx_runtime == b.record.jsx_runtime
        && a.record.jsx == b.record.jsx
        && a.record.requests.iter().map(|r| r.kind).eq(b.record.requests.iter().map(|r| r.kind))
        && facts(a) == facts(b)
        // The classic transform's factory is looked up in the module's own names.
        && (automatic || facts(b).is_none_or(|(_, jsx)| !jsx))
}

/// Whether linking finds the same in two readings of a module whose requests lead to the same places: it looks at the kind of the module
/// and at what it imports and exports, symbols and nodes by number.
fn links_alike(a: &Module, b: &Module) -> bool {
    let (x, y) = (&a.record, &b.record);
    a.kind == b.kind
        && x.star_exports == y.star_exports
        && x.imports.len() == y.imports.len()
        && x.imports.iter().zip(&y.imports).all(|(p, q)| (p.request, p.local, &p.name) == (q.request, q.local, &q.name))
        && x.exports.len() == y.exports.len()
        && x.exports.iter().zip(&y.exports).all(|(p, q)| p.exported == q.exported && p.source == q.source)
}

/// See `Shared::next_file`.
const LONG_QUEUE: usize = 32;

/// How many imports of a file are handed to the other workers at a time.
const AHEAD: usize = 4;

/// How many are handed out first. The next one looked up in the same directory has the whole of it listed, which takes long in a big one.
const FIRST_AHEAD: usize = 2;

/// The most imports looked for at the top of a file before it is parsed: enough for the other workers until then. Each is looked up again after.
const LEADING: usize = 32;

/// The size in bytes from which the imports at the top of a file are handed out before it is parsed, which takes a quarter of a millisecond.
const LONG_FILE: usize = 16 << 10;

#[derive(Default)]
struct Shared {
    /// Slots in discovery order; a slot is filled once its file is processed.
    /// (Boxed, so that a longer list does not move the modules while the others wait for the lock.)
    modules: Vec<Option<Box<Module>>>,
    paths: Vec<PathBuf>,
    by_path: crate::fxhash::FastMap<HashedPath, usize>,
    queue: std::collections::VecDeque<usize>,
    /// Files queued or being processed. Discovery is done when this reaches zero.
    pending: usize,
    /// 1 while the thread that asked for the graph waits for something to be queued. The other workers go when they find nothing.
    sleeping: usize,
    /// The workers there are, and those that were asked for.
    spawned: usize,
    /// Files met as `new URL("./x", import.meta.url)`: copied files whatever their extension.
    as_assets: std::collections::HashSet<PathBuf>,
    /// The entry points, for plugins that are told of a module as it is read.
    entry_paths: std::collections::HashSet<PathBuf>,
    diagnostics: Vec<Diagnostic>,
    watch_dirs: Vec<PathBuf>,
    /// By the slot of a module: its requests that were not followed, and where they lead (see `unasked`).
    held: crate::fxhash::FastMap<usize, Vec<(usize, HashedPath)>>,
}

impl Shared {
    /// The file to read next: the one that was found first, or it could be a big one that is begun when all the others are done. Of a long queue
    /// the one found last, whose folder and package were just looked at.
    fn next_file(&mut self) -> Option<usize> {
        if self.queue.len() > LONG_QUEUE { self.queue.pop_back() } else { self.queue.pop_front() }
    }

    /// Returns the slot for `path`, queueing the file the first time it is seen.
    fn register(&mut self, path: HashedPath) -> usize {
        if let Some(&slot) = self.by_path.get(&path) {
            return slot;
        }
        let slot = self.modules.len();
        self.modules.push(None);
        self.paths.push(path.path.clone());
        self.by_path.insert(path, slot);
        self.queue.push_back(slot);
        self.pending += 1;
        slot
    }
}

struct Context<'a> {
    cwd: &'a Path,
    resolver: &'a Resolver,
    options: &'a GraphOptions,
    state: &'a (Mutex<Shared>, Condvar),
    /// How many files are queued, and one more when discovery is done, for those who look at it without the lock.
    ready: std::sync::atomic::AtomicUsize,
    /// Whether `as_assets` has anything. It is set with the lock held, before the file is queued, so who takes that file from the queue sees it.
    any_assets: std::sync::atomic::AtomicBool,
    /// Files whose plugin said, when it resolved them, whether they do something when they are only loaded (`moduleSideEffects`).
    with_effects: std::sync::Mutex<std::collections::HashMap<PathBuf, bool>>,
    /// The most workers there are.
    limit: usize,
}

/// A processed file whose edges still name paths rather than slots.
struct Processed {
    module: Module,
    targets: Vec<Target>,
    diagnostics: Vec<Diagnostic>,
}

#[derive(Clone)]
pub enum Target {
    Path(PathBuf),
    /// A file to copy, found by `new URL(...)`.
    Asset(PathBuf),
    External(String),
    Unresolved,
}

/// A plugin's answer to `resolveId`, if one of them had any.
type Told = Result<Option<crate::plugins::Resolved>, String>;

/// What a request is for the plugins (the kinds of esbuild).
fn plugin_kind(kind: RequestKind) -> &'static str {
    match kind {
        RequestKind::Static | RequestKind::AssetUrl | RequestKind::WorkerUrl => "import-statement",
        RequestKind::Dynamic => "dynamic-import",
        RequestKind::Require => "require-call",
        RequestKind::Resolve => "require-resolve",
    }
}

impl<'a> Context<'a> {
    /// Reads files for as long as there are any. The one that asked for the graph (`stays`) waits for the last; another goes back to the threads that
    /// wait for any work, or it could not be called to a part of a big file (see `parser::ahead`), and is asked for again when there are more files.
    fn work(&self, team: &crate::par::Team, stays: bool) {
        let (lock, wake) = self.state;
        loop {
            let (slot, path) = {
                let mut shared = crate::par::lock(lock);
                let mut looked = false;
                loop {
                    if let Some(slot) = shared.next_file() {
                        self.ready.store(shared.queue.len(), std::sync::atomic::Ordering::Relaxed);
                        break (slot, shared.paths[slot].clone());
                    }
                    if shared.pending == 0 {
                        return;
                    }
                    if !stays {
                        shared.spawned -= 1;
                        return;
                    }
                    // It counts as busy meanwhile: a file that is queued is left to it (see `hand_out`).
                    if !looked {
                        looked = true;
                        drop(shared);
                        crate::par::soon(|| self.ready.load(std::sync::atomic::Ordering::Relaxed) > 0 || crate::par::called_from_inside());
                        crate::par::between();
                        shared = crate::par::lock(lock);
                        continue;
                    }
                    looked = false;
                    shared.sleeping += 1;
                    shared = wake.wait(shared).unwrap();
                    shared.sleeping -= 1;
                }
            };
            // A file with many imports (the index of a package) hands them out as it finds them: the others would have nothing to do until it had
            // looked up the last. The files found keep their order whatever is read first (see `finish`). Plugins are told of a module first.
            let ahead = |targets: &[Target]| {
                let found: Vec<HashedPath> = targets.iter().filter_map(|t| if let Target::Path(p) = t { Some(HashedPath::new(p.clone())) } else { None }).collect();
                let mut shared = crate::par::lock(lock);
                for path in found {
                    shared.register(path);
                }
                // This worker takes none of them for a while.
                self.hand_out(shared, team, 1);
            };
            let ahead: Option<&dyn Fn(&[Target])> = if self.limit > 1 && self.options.plugins.is_none() { Some(&ahead) } else { None };
            let processed = self.process(slot, &path, ahead);
            // Plugins hear of a module as soon as it is read, with what it imports.
            if let (Ok(done), Some(host)) = (&processed, &self.options.plugins) {
                if host.has("moduleParsed") {
                    let name = |t: &Target| match t {
                        Target::Path(p) | Target::Asset(p) => Some(p.to_string_lossy().into_owned()),
                        Target::External(spec) => Some(spec.clone()),
                        Target::Unresolved => None,
                    };
                    let (mut imported, mut dynamic) = (Vec::new(), Vec::new());
                    for (request, target) in done.module.record.requests.iter().zip(&done.targets) {
                        if let Some(id) = name(target) {
                            let list = if request.kind == RequestKind::Dynamic { &mut dynamic } else { &mut imported };
                            if !list.contains(&id) {
                                list.push(id);
                            }
                        }
                    }
                    let exports: Vec<String> = done.module.record.exports.iter().map(|e| e.exported.clone()).collect();
                    let entry = self.state.0.lock().unwrap().entry_paths.contains(&done.module.path);
                    host.module_parsed(&done.module.path.to_string_lossy(), &imported, &dynamic, done.module.kind == ModuleKind::Esm, done.module.side_effects, &exports, entry);
                }
            }
            // Everything that can be is done before the lock is taken: with hundreds of small files the threads wait for it more than they read.
            let processed = processed.map(|p| {
                let (mut module, targets) = (Box::new(p.module), p.targets);
                // A module the next build may take from the cache keeps where its imports went, unless looking them up said something.
                module.targets = (self.options.cache.is_some() && module.stamp.is_some() && p.diagnostics.is_empty()).then(|| targets.clone());
                let mut held = Vec::new();
                // An edge to a module is put right below, when the module has its number.
                let mut found = Vec::with_capacity(targets.len());
                module.edges = targets
                    .into_iter()
                    .enumerate()
                    .map(|(at, t)| match t {
                        Target::Path(p) if module.passes.contains(&at) => {
                            held.push((at, HashedPath::new(p)));
                            Edge::Unasked
                        }
                        Target::Path(p) => {
                            found.push((at, HashedPath::new(p), false));
                            Edge::Unresolved
                        }
                        Target::Asset(p) => {
                            found.push((at, HashedPath::new(p), true));
                            Edge::Unresolved
                        }
                        Target::External(name) => Edge::External(name),
                        Target::Unresolved => Edge::Unresolved,
                    })
                    .collect();
                (module, found, held, p.diagnostics)
            });
            let mut shared = crate::par::lock(lock);
            match processed {
                Ok((mut module, found, held, diagnostics)) => {
                    if !held.is_empty() {
                        shared.held.insert(slot, held);
                    }
                    let before = shared.paths.len();
                    for (at, path, asset) in found {
                        if asset {
                            shared.as_assets.insert(path.path.clone());
                            self.any_assets.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        module.edges[at] = Edge::Module(ModuleId(shared.register(path) as u32));
                    }
                    // (With the lock held: a worker that takes one of them finds that it was asked for.)
                    if let Some(host) = self.options.plugins.as_ref().filter(|_| shared.paths.len() > before + 1) {
                        self.load_ahead(host, &shared.paths[before..]);
                    }
                    shared.diagnostics.extend(diagnostics);
                    shared.modules[slot] = Some(module);
                }
                Err(diagnostic) => shared.diagnostics.push(diagnostic),
            }
            shared.pending -= 1;
            self.hand_out(shared, team, 0);
        }
    }

    /// Asks the plugins for files that were just found, in one message: one by one each would take a message and wait for its answer.
    fn load_ahead(&self, host: &crate::plugins::PluginHost, paths: &[PathBuf]) {
        let cache = self.options.cache.as_ref();
        // Only names `process` is sure to ask for: a query can be one that this program answers itself.
        let asked = paths.iter().map(|path| (path.to_string_lossy().into_owned(), path)).filter(|(id, _)| !id.contains('?') && !id.starts_with("\0browser-external:"));
        host.load_ahead(asked.map(|(id, path)| (id, cache.and_then(|cache| cache.loaded_text(path)))).collect(), cache.is_some());
    }

    /// The requests of a module that are not followed until a name of theirs is asked for: those that it only passes on, when neither it nor
    /// the file they lead to does anything by being there.
    fn unasked(&self, module: &Module, targets: &[Target]) -> Vec<usize> {
        let record = &module.record;
        if !self.options.skip_unasked || self.options.plugins.is_some() || self.options.federation.is_some() || module.side_effects || module.kind != ModuleKind::Esm || module.asset.is_some() || module.css.is_some() {
            return Vec::new();
        }
        let Some(parsed) = &module.parsed else { return Vec::new() };
        let mut passed_on = vec![false; targets.len()];
        for export in &record.exports {
            if let ExportSource::Indirect { request, .. } = export.source {
                passed_on[request] = true;
            }
        }
        for &request in &record.star_exports {
            passed_on[request] = true;
        }
        if !passed_on.contains(&true) {
            return Vec::new();
        }
        for import in &record.imports {
            passed_on[import.request] = false;
        }
        if let Some(request) = record.jsx_runtime {
            passed_on[request] = false;
        }
        let crate::ast::NodeKind::Program(body) = parsed.ast[parsed.ast.root].kind else { return Vec::new() };
        // `import "x"` and `import {} from "x"` leave nothing in `imports`.
        let bare: Vec<&str> = parsed
            .ast
            .list(body)
            .iter()
            .filter_map(|&stmt| match parsed.ast[stmt].kind {
                crate::ast::NodeKind::Import(import) if parsed.ast.list(parsed.ast.import(import).specifiers).is_empty() => Some(parsed.ast.atom(parsed.ast.import(import).source)),
                _ => None,
            })
            .collect();
        let harmless = |path: &Path| {
            let script = path.extension().is_some_and(|e| ["js", "mjs", "jsx", "ts", "mts", "tsx"].iter().any(|s| e == *s));
            script && self.loader_for(path).is_none() && self.resolver.package_for_file(path).ok().flatten().is_some_and(|p| !p.file_has_side_effects(path))
        };
        (0..targets.len())
            .filter(|&i| passed_on[i] && record.requests[i].kind == RequestKind::Static && !bare.contains(&record.requests[i].specifier.as_str()))
            .filter(|&i| matches!(&targets[i], Target::Path(path) if harmless(path)))
            .collect()
    }

    /// Wakes or starts workers for the files that no one is about to take. `away`: how many of the busy workers will not be back soon.
    fn hand_out(&self, mut shared: std::sync::MutexGuard<'_, Shared>, team: &crate::par::Team, away: usize) {
        // Files that wait for a helper: those beyond one for each worker that is busy (this one among them), because each of
        // those takes a file from the queue when it is done, which is soon. (Waking a sleeper costs the waker a system call
        // and the sleeper takes the lock for nothing when the file is gone by then: on a chain of imports, where only
        // three files are ever in flight, that made every thread past the third a loss.)
        let busy = shared.spawned - shared.sleeping - away;
        let spare = shared.queue.len().saturating_sub(busy);
        // A sleeper for each of them; everyone when the last job is done.
        let added = spare.min(shared.sleeping);
        let done = shared.pending == 0;
        self.ready.store(shared.queue.len() + usize::from(done), std::sync::atomic::Ordering::Relaxed);
        // The files that no sleeper will take get workers of their own, up to the limit.
        let backlog = spare.saturating_sub(shared.sleeping);
        let more = if done { 0 } else { backlog.min(self.limit - shared.spawned) };
        shared.spawned += more;
        drop(shared);
        let wake = &self.state.1;
        if done {
            wake.notify_all();
        } else {
            for _ in 0..added {
                wake.notify_one();
            }
        }
        team.ask(more);
    }

    /// `ahead` is given the targets of a file with many imports in groups, as they are found.
    fn process(&self, slot: usize, module_path: &Path, ahead: Option<&dyn Fn(&[Target])>) -> Result<Processed, Diagnostic> {
        // `./logo.svg?raw`: the file is the part before the `?`; the whole name is what plugins and the output know the module by.
        let (file_path, query) = split_query(module_path);
        let path: &Path = &file_path;
        let error = |message: String, pos: Option<u32>| Diagnostic { severity: Severity::Error, message, file: Some(module_path.to_path_buf()), pos };
        let mut diagnostics = Vec::new();
        let package = self.resolver.package_for_file(path).unwrap_or_else(|e| {
            // The same broken file is met once per module under it; the sort in `finish`
            // puts the repeats side by side so they can be dropped.
            diagnostics.push(Diagnostic { severity: Severity::Warning, message: format!("{e}"), file: None, pos: None });
            None
        });
        // What a file without side effects asks for may not be read at all (see `unasked`).
        let ahead = ahead.filter(|_| !self.options.skip_unasked || package.as_ref().is_none_or(|p| p.file_has_side_effects(path)));
        // Without plugins a module is a function of its file: one that has not changed is taken from the last build.
        let clock = self.options.cache.as_ref().map(|_| crate::watch::file_clock());
        let stamp = if self.options.plugins.is_none() && self.options.cache.is_some() && query.is_empty() { self.options.cache.as_ref().and_then(|c| c.trusted_stamp(path)).or_else(|| file_stamp(path)) } else { None };
        if let (Some(cache), Some(stamp)) = (&self.options.cache, stamp) {
            if let Some(mut module) = cache.take(path, stamp) {
                let dir = path.parent().unwrap_or(Path::new("/"));
                let kept = module.targets.take().filter(|t| t.len() == module.record.requests.len() && cache.reuse_resolutions.load(std::sync::atomic::Ordering::Relaxed));
                let targets = match kept {
                    Some(targets) => targets,
                    None => {
                        let mut targets = Vec::with_capacity(module.record.requests.len());
                        for request in &module.record.requests {
                            targets.push(self.resolve_request(dir, path, request, module.css.is_some(), &mut diagnostics));
                        }
                        targets
                    }
                };
                module.id = ModuleId(slot as u32);
                module.edges = Vec::new();
                module.package = package;
                return Ok(Processed { module, targets, diagnostics });
            }
        }
        let stamp = stamp.zip(clock).map(|(found, clock)| stamp_to_keep(found, clock));
        let id = module_path.to_string_lossy().into_owned();
        let plugin_error = |message: String| error(message, None);
        // What plugins make of the module: `load` replaces reading the file, `transform` changes the text.
        let mut plugin_text: Option<String> = None;
        let mut plugin_bytes: Option<Vec<u8>> = None;
        let mut module_type: Option<String> = None;
        let mut map: Option<String> = None;
        let mut resolve_dir: Option<PathBuf> = None;
        let mut plugin_side_effects: Option<bool> = None;
        let mut js_face: Option<String> = None;
        // `./w.js?worker` is a constructor for a worker; the script itself is built on its own and copied like an asset.
        let worker = worker_query(&query);
        let file_name_override = matches!(worker, Some(WorkerQuery::Bundled)).then(|| format!("{}.js", path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
        if let Some(kind) = &worker {
            // (`alone`: the script is text in another file, so no file can be beside it.)
            let build = |what: &str, alone: bool| -> Result<Vec<u8>, Diagnostic> {
                let builder = self.options.worker_builder.as_ref().ok_or_else(|| error(format!("{what}: workers cannot be built here"), None))?;
                builder(path, alone).map_err(|m| error(m, None))
            };
            match kind {
                WorkerQuery::Bundled => plugin_bytes = Some(build("worker", false)?),
                WorkerQuery::Wrapper { shared, inline, url } => {
                    let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let code = if *url {
                        format!("export default new URL({}, import.meta.url).href;\n", quote(&format!("./{file}?rk-worker")))
                    } else {
                        let class = if *shared { "SharedWorker" } else { "Worker" };
                        if *inline {
                            let script = String::from_utf8_lossy(&build("worker", true)?).into_owned();
                            format!("var code = {};\nexport default function WorkerWrapper(options) {{\n  var url = URL.createObjectURL(new Blob([code], {{ type: \"text/javascript\" }}));\n  try {{ return new {class}(url, {{ type: \"module\", name: options && options.name }}); }} finally {{ URL.revokeObjectURL(url); }}\n}}\n", quote(&script))
                        } else {
                            format!("export default function WorkerWrapper(options) {{\n  return new {class}(new URL({}, import.meta.url), {{ type: \"module\", name: options && options.name }});\n}}\n", quote(&format!("./{file}")))
                        }
                    };
                    plugin_text = Some(code);
                    module_type = Some("js".to_string());
                }
            }
        }
        // `./a.wasm?init` (Vite's): a function that instantiates the module. The file is copied like any `new URL("./a.wasm", import.meta.url)`.
        let wasm_init = worker.is_none() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("wasm")) && query.split('&').any(|q| q == "init");
        if wasm_init {
            let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            plugin_text = Some(wasm_init_module(&quote(&format!("./{file}"))));
            module_type = Some("js".to_string());
        }
        if id.starts_with("\0browser-external:") {
            // CommonJS, so that `import { resolve } from "path"` (axios) is a property that is not there, not a link error.
            plugin_text = Some("module.exports = {};\n".to_string());
            module_type = Some("js".to_string());
        }
        // The number of the text the host sent, for as long as it is that text.
        let mut verbatim = None;
        let mut shown = None;
        let host = self.options.plugins.as_ref().filter(|_| worker.is_none());
        if let Some(host) = host.filter(|_| plugin_text.is_none()) {
            let known = self.options.cache.as_ref().and_then(|cache| cache.loaded_text(module_path));
            if let Some(loaded) = host.load(&id, self.options.cache.is_some(), known).map_err(plugin_error)? {
                verbatim = loaded.number.filter(|_| loaded.map.is_none());
                plugin_text = loaded.code;
                plugin_bytes = loaded.bytes;
                module_type = loaded.module_type;
                map = loaded.map;
                resolve_dir = loaded.resolve_dir.map(PathBuf::from);
                plugin_side_effects = loaded.side_effects;
                js_face = loaded.js_face;
            }
        }
        if plugin_side_effects.is_none() && host.is_some() {
            plugin_side_effects = self.with_effects.lock().unwrap().get(module_path).copied();
        }
        // `Page.vue?vue&type=script&lang.ts` is TypeScript: the language named in the query wins over the file's own extension (as in Vite).
        let extension = lang_extension(&query).map(str::to_ascii_lowercase).or_else(|| path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase));
        let forced_asset = self.any_assets.load(std::sync::atomic::Ordering::Relaxed) && self.state.0.lock().unwrap().as_assets.contains(path);
        let ext_loader = match &worker {
            Some(WorkerQuery::Bundled) => Some(Loader::File),
            Some(WorkerQuery::Wrapper { .. }) => None,
            None if wasm_init => None,
            // `?vue&type=style&lang.css`: the language of a part of a file is in the query, as Vite reads it.
            None => query_loader(&query).or_else(|| lang_extension(&query).and_then(|ext| self.loader_for(Path::new(&format!("part.{ext}"))))).or_else(|| self.loader_for(path)).or(forced_asset.then_some(Loader::File)),
        };
        let mut by_plugin = plugin_text.is_some() || plugin_bytes.is_some();
        if let Some(host) = host.filter(|h| h.has("transform")) {
            // Plugins see text: the file's, unless a loader reads it as bytes.
            let base = match (&plugin_text, &plugin_bytes) {
                (Some(text), _) => Some(text.clone()),
                (None, Some(_)) => None,
                // A file read as bytes (an image, an SVG) is shown to plugins when it is text, as Rollup does.
                (None, None) if ext_loader.is_some_and(|l| l.needs_bytes()) => self.resolver.read(path).ok().and_then(|bytes| String::from_utf8(bytes).ok()),
                (None, None) => Some(self.resolver.read_to_string(path).map_err(|e| error(format!("Cannot read file: {e}"), None))?),
            };
            if let Some(base) = base {
                if let Some(done) = host.transform(&base, &id, module_type.as_deref()).map_err(plugin_error)? {
                    plugin_text = Some(done.code);
                    verbatim = None;
                    plugin_bytes = None;
                    // (It goes back through the map of the text that was loaded.)
                    map = done.map;
                    if done.module_type.is_some() {
                        module_type = done.module_type;
                    }
                    by_plugin = true;
                } else if plugin_text.is_none() {
                    plugin_text = Some(base);
                }
            }
        }
        // What kind of module the text is: a plugin's word first, then the extension. A file a plugin
        // rewrote may no longer be what its extension says (`.json` made into JavaScript).
        #[derive(Clone, Copy)]
        enum Kind {
            Js(Option<&'static str>),
            Json,
            Loader(Loader),
        }
        let from_type = module_type.as_deref().and_then(|t| match t {
            "js" | "mjs" | "cjs" => Some(Kind::Js(None)),
            "jsx" => Some(Kind::Js(Some("jsx"))),
            "ts" => Some(Kind::Js(Some("ts"))),
            "tsx" => Some(Kind::Js(Some("tsx"))),
            "json" => Some(Kind::Json),
            "copy" => Some(Kind::Loader(Loader::File)),
            other => Loader::parse(other).map(Kind::Loader),
        });
        let looks_like_script = |t: &str| {
            let head = t.trim_start();
            (["import ", "import{", "export ", "export{", "var ", "const ", "let ", "function", "/*#__PURE__*/", "\"use ", "'use ", "(function", "module.exports"].iter().any(|k| head.starts_with(k))
                // (a plugin's code may open with an assignment and still be a module: vite-plugin-wasm's starts `URL = globalThis.URL`)
                || t.lines().any(|line| line.starts_with("import ") || line.starts_with("export "))) && crate::parser::parse(t, ParseOptions::new(true)).is_ok()
        };
        let looks_like_json = |text: &str| Json::parse(text).is_ok() && text.trim_start().starts_with(['{', '[', '"']);
        let kind_of = |text: Option<&str>| -> Kind {
            if let Some(kind) = from_type {
                return kind;
            }
            match (ext_loader, extension.as_deref()) {
                (Some(_), _) if by_plugin && text.is_some_and(looks_like_script) => Kind::Js(None),
                (Some(l), _) => Kind::Loader(l),
                (None, Some("json")) if by_plugin && text.is_some_and(|t| !looks_like_json(t)) => Kind::Js(None),
                _ if !by_plugin && self.language_of(path) == Some(Language::Json) => Kind::Json,
                _ if !by_plugin && self.language_of(path).is_some() => Kind::Js(None),
                (None, Some("json")) => Kind::Json,
                (None, Some("js" | "jsx" | "ts" | "tsx" | "mjs" | "mts" | "cjs" | "cts")) => Kind::Js(None),
                // A plugin made JavaScript of a file type the bundler does not know (.vue, .svelte).
                (None, _) if by_plugin => Kind::Js(None),
                (None, _) => Kind::Js(None),
            }
        };
        let kind_now = kind_of(plugin_text.as_deref());
        if from_type.is_none() && ext_loader.is_none() && !by_plugin && self.language_of(path).is_none() && !matches!(extension.as_deref(), Some("json" | "js" | "jsx" | "ts" | "tsx" | "mjs" | "mts" | "cjs" | "cts")) {
            let ext = extension.as_deref().map_or(String::new(), |e| format!(".{e}"));
            let hint = match extension.as_deref() {
                Some("scss" | "sass") => ": install the package sass (or sass-embedded) in the project to compile it",
                Some("less") => ": install the package less in the project to compile it",
                Some("styl" | "stylus") => ": install the package stylus in the project to compile it",
                _ => "",
            };
            return Err(error(format!("No loader for '{ext}' files{hint}"), None));
        }
        let (loader, force_js, syntax_hint, as_json) = match kind_now {
            Kind::Loader(l) => (Some(l), false, None, false),
            Kind::Json => (None, false, None, true),
            Kind::Js(hint) => (None, true, hint, false),
        };
        // `./a.css?inline` is the text of the finished sheet, not a data URL of the file.
        let is_sheet = |loader: Loader| loader.is_css() || loader == Loader::DataUrl && matches!(extension.as_deref(), Some("css" | "pcss" | "postcss" | "scss" | "sass" | "less" | "styl" | "stylus"));
        let inline_sheet = loader.filter(|l| is_sheet(*l)).is_some() && worker.is_none() && query.split('&').any(|q| q == "inline" || q == "inline=");
        let mut asset = None;
        // A module that lists files is not kept between builds: a file added later changes it.
        let mut used_glob = false;
        let mut css = None;
        let mut css_requests: Vec<Request> = Vec::new();
        let mut source = match loader {
            Some(loader) => {
                let bytes = match (plugin_bytes.take(), plugin_text.take()) {
                    (Some(bytes), _) => bytes,
                    (None, Some(text)) => text.into_bytes(),
                    (None, None) => self.resolver.read(path).map_err(|e| error(format!("Cannot read file: {e}"), None))?,
                };
                let file_name = file_name_override.clone().unwrap_or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                if inline_sheet {
                    let mut read = Vec::new();
                    let local = loader == Loader::LocalCss || path.file_stem().is_some_and(|stem| stem.to_string_lossy().ends_with(".module"));
                    let css = self.inline_sheet(path, &String::from_utf8_lossy(&bytes), local, &mut read, &mut vec![path.to_path_buf()], &mut diagnostics).map_err(|m| error(m, None))?;
                    // (Its text is made of other files too, and of how the build minifies.)
                    self.state.0.lock().unwrap().watch_dirs.extend(read);
                    used_glob = true;
                    crate::loader::synthesize(Loader::Text, css.as_bytes(), &file_name, None)
                } else if loader.is_css() {
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    let local = loader == Loader::LocalCss;
                    let parsed = crate::css::parse(&text, local).map_err(|e| error(format!("{e}"), None))?;
                    let (seed, exported) = if local { self.css_names(path, &text, &parsed).map_err(|m| error(m, None))? } else { (self.css_seed(path), None) };
                    let js = if let Some(face) = js_face.take() {
                        face
                    } else if local {
                        // Class names composed from another sheet carry that sheet's seed.
                        let mut replacements = vec![crate::css::Replacement::Leave; parsed.refs.len()];
                        for (r, slot) in parsed.refs.iter().zip(replacements.iter_mut()) {
                            if r.kind != crate::css::RefKind::Compose {
                                continue;
                            }
                            let request = Request { specifier: r.specifier.clone(), kind: RequestKind::Static, attrs: Vec::new(), span: crate::ast::Span { start: 0, end: 0 } };
                            if let Target::Path(other) = self.resolve_request(path.parent().unwrap_or(Path::new("/")), path, &request, true, &mut diagnostics) {
                                *slot = self.other_sheet(&other).map_err(|m| error(m, None))?;
                            }
                        }
                        let mut exports = crate::css::render(&text, &parsed, &replacements, Some(&seed), false).exports;
                        if let Some(exported) = exported {
                            let mut list: Vec<(String, String)> = Vec::new();
                            for (raw, value) in exports {
                                for name in exported.get(&raw).unwrap_or(&vec![raw]) {
                                    match list.iter_mut().find(|(n, _)| n == name) {
                                        Some(slot) => slot.1.clone_from(&value),
                                        None => list.push((name.clone(), value.clone())),
                                    }
                                }
                            }
                            exports = list;
                        }
                        crate::loader::local_names_module(&exports, self.options.plugins.as_ref().is_some_and(|host| host.info.exports_every_name))
                    } else {
                        crate::loader::synthesize(loader, &[], &file_name, None)
                    };
                    for r in &parsed.refs {
                        if r.kind == crate::css::RefKind::Url && self.options.keep_css_urls {
                            continue;
                        }
                        if !css_requests.iter().any(|q| q.specifier == r.specifier) {
                            css_requests.push(Request { specifier: r.specifier.clone(), kind: RequestKind::Static, attrs: Vec::new(), span: crate::ast::Span { start: 0, end: 0 } });
                        }
                    }
                    css = Some(CssSheet { text, parsed, local, seed });
                    js
                } else if let (loader, inlined @ Some(_)) | (loader @ Loader::File, inlined) = (loader, self.data_url(path, &query, &file_name, &bytes, loader, worker.is_some()).map_err(|m| error(m, None))?) {
                    let worker_names = self.options.worker_names.as_ref().filter(|_| matches!(worker, Some(WorkerQuery::Bundled)));
                    let asked = match self.options.plugins.as_ref().filter(|host| host.info.asks_names && worker_names.is_none()) {
                        Some(host) => host.asset_file_name(&file_name, Some(&path.to_string_lossy())).map_err(|m| error(m, None))?,
                        None => None,
                    };
                    let name = crate::loader::asset_name(asked.as_deref().unwrap_or(worker_names.unwrap_or(&self.options.asset_names)), &file_name, &bytes);
                    let url = format!("{}{}", self.options.public_path, name);
                    let mut js = crate::loader::synthesize(loader, &bytes, &file_name, Some(&url));
                    let (mut url, mut sheet_url) = (url, None);
                    if let Some(host) = self.options.plugins.as_ref().filter(|host| host.info.builds_urls && !self.options.public_path_given) {
                        use crate::plugins::AssetUrl;
                        let relative = format!("./{name}");
                        let [script, sheet] = host.asset_url(&name).map_err(|m| error(m, None))?;
                        match script {
                            AssetUrl::Text(text) => js = crate::loader::synthesize(loader, &bytes, &file_name, Some(&text)),
                            AssetUrl::Code(code) => js = format!("export default {code};\n"),
                            // The file refers to itself: `new URL` of a copied file is written with its place from the chunk.
                            AssetUrl::Relative => js = format!("export default /* @__PURE__ */ new URL({}, import.meta.url).href;\n", quote(&format!("./{file_name}"))),
                        }
                        sheet_url = Some(match sheet {
                            AssetUrl::Text(text) => text,
                            _ => relative.clone(),
                        });
                        url = relative;
                    }
                    if let Some(data) = &inlined {
                        js = crate::loader::synthesize(Loader::File, &[], &file_name, Some(data));
                    }
                    asset = Some(Asset { name, url, sheet_url, data: Arc::new(bytes), original: path.to_string_lossy().into_owned(), inlined });
                    js
                } else {
                    crate::loader::synthesize(loader, &bytes, &file_name, None)
                }
            }
            None => {
                let mut text = match (plugin_text.take(), plugin_bytes.take()) {
                    (Some(text), _) => text,
                    (None, Some(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
                    (None, None) => self.resolver.read_to_string(path).map_err(|e| error(format!("Cannot read file: {e}"), None))?,
                };
                crate::watch::big_file(text.len());
                // `new URL(`./img/${name}.png`, import.meta.url)` is one of the files it can name.
                if !self.options.alone && !self.options.server && text.contains("import.meta.url") {
                    let mut dirs = Vec::new();
                    if let Some(rewritten) = crate::glob::url_templates(&text, path, self.cwd, self.resolver.file_system(), &mut dirs) {
                        self.state.0.lock().unwrap().watch_dirs.extend(dirs);
                        text = rewritten;
                        verbatim = None;
                    }
                }
                // `import.meta.glob(...)` becomes the imports of the files it names.
                if !self.options.alone && text.contains("import.meta.glob") {
                    let mut dirs = Vec::new();
                    let rewritten = crate::glob::rewrite(&text, path, self.cwd, self.resolver.file_system(), &self.options.resolve.alias, &mut dirs).map_err(|m| error(m, None))?;
                    self.state.0.lock().unwrap().watch_dirs.extend(dirs);
                    if let Some(rewritten) = rewritten {
                        text = rewritten;
                        used_glob = true;
                        verbatim = None;
                    }
                }
                // A map a plugin made points back to what it read; the maps this bundler builds
                // follow it when it sits at the end of the text, as a file's own would.
                if let Some(map) = map.take().filter(|_| !as_json) {
                    text.push_str("\n//# sourceMappingURL=data:application/json;base64,");
                    text.push_str(&crate::loader::base64(map.as_bytes()));
                    text.push('\n');
                }
                text
            }
        };
        let mode = if loader.is_some() {
            Some(Mode::Module)
        } else if as_json {
            Json::parse(&source).map_err(|e| error(format!("Invalid JSON: {e}"), Some(e.pos as u32)))?;
            None
        } else if force_js && by_plugin {
            // The text came from a plugin: module syntax unless the extension says it is a script.
            match extension.as_deref() {
                Some("mjs" | "mts") => Some(Mode::Module),
                // A plugin may have turned a CommonJS file into an ES module (or the other way), so the text decides.
                _ => Some(Mode::Auto),
            }
        } else {
            match extension.as_deref() {
                Some("mjs" | "mts") => Some(Mode::Module),
                Some("cjs" | "cts") => Some(Mode::Script),
                _ => Some(match package.as_deref().and_then(|p| p.field("type")).and_then(Json::as_str) {
                    Some("module") => Mode::Module,
                    // `"type": "commonjs"` is what `npm init` writes; the code may still use `import`, as bundlers allow.
                    Some("commonjs") => Mode::Auto,
                    _ => Mode::Auto,
                }),
            }
        };
        // With plugins the text is asked for again each time. Reading it is not, when it is the text of the last build. (What `--inject` adds to it depends on what is in it.)
        let read_as = mode.filter(|_| self.options.plugins.is_some() && self.options.cache.is_some() && loader.is_none() && !used_glob && self.options.inject.is_empty() && diagnostics.is_empty()).map(|mode| (mode, syntax_hint));
        // Imports in a module a plugin made up are relative to where the plugin says, else to the project.
        let virtual_dir = if resolve_dir.is_none() && (path.is_absolute() || path.has_root()) && !id.starts_with('\0') { None } else { Some(resolve_dir.clone().unwrap_or_else(|| self.cwd.to_path_buf())) };
        let dir = virtual_dir.as_deref().unwrap_or_else(|| path.parent().unwrap_or(Path::new("/")));
        if let Some(mut module) = read_as.and_then(|read_as| self.options.cache.as_ref()?.take_text(module_path, &source, read_as)) {
            let mut told = self.ask_together(path, &module.record.requests).into_iter();
            let targets: Vec<Target> = module
                .record
                .requests
                .iter()
                .map(|request| {
                    let told = told.next().flatten();
                    if self.options.server && worker.is_none() && request.kind == RequestKind::WorkerUrl { Target::Unresolved } else { self.resolve_told(dir, path, request, false, told, &mut diagnostics) }
                })
                .collect();
            module.id = ModuleId(slot as u32);
            module.loaded = verbatim;
            module.edges = Vec::new();
            module.side_effects = plugin_side_effects.unwrap_or_else(|| package.as_ref().is_none_or(|p| p.file_has_side_effects(path)));
            module.package = package;
            module.passes = self.unasked(&module, &targets);
            return Ok(Processed { module, targets, diagnostics });
        }
        let (kind, parsed, record) = match mode {
            None => (ModuleKind::Json, None, ModuleRecord::default()),
            Some(mode) => {
                // `Page.vue?vue&type=script&lang.ts`: the language in the query is read like a file extension.
                let mut options = match lang_extension(&query) {
                    Some(ext) => syntax_for(Path::new(&format!("part.{}", ext.to_ascii_lowercase()))),
                    // (`types.d.ts?url` is a module that exports an address, whatever the file is.)
                    None if loader.is_some() => ParseOptions::new(true),
                    None => match self.language_of(path) {
                        Some(Language::Jsx) => ParseOptions::new(true).with_jsx(),
                        Some(Language::Ts) => ParseOptions::new(true).typescript(),
                        Some(Language::Tsx) => ParseOptions::new(true).typescript().with_jsx(),
                        Some(Language::Js | Language::Json) => ParseOptions::new(true),
                        None => syntax_for(path),
                    },
                };
                match syntax_hint {
                    Some("ts") => options = options.typescript(),
                    Some("jsx") => options = options.with_jsx(),
                    Some("tsx") => options = options.typescript().with_jsx(),
                    _ => {}
                }
                options.decorator_metadata = self.options.decorator_metadata;
                options.comments = self.options.drop_comments;
                options.strict_null_checks = self.options.strict_null_checks;
                // What a big file imports at its top is read beside it, not after it: the two halves of three.js took twice as long one after the
                // other. TypeScript is left alone, where an import that is only of types is no import.
                if let Some(ahead) = ahead.filter(|_| source.len() >= LONG_FILE && !options.ts) {
                    let mut targets = Vec::new();
                    let mut given = 0;
                    for (specifier, kind) in leading_imports(&source) {
                        let request = Request { specifier: specifier.to_string(), kind, attrs: Vec::new(), span: Default::default() };
                        // What there is to say about it is said when the file has been read.
                        targets.push(self.resolve_request(path.parent().unwrap_or(Path::new("/")), path, &request, css.is_some(), &mut Vec::new()));
                        if targets.len() == FIRST_AHEAD || targets.len() % AHEAD == 0 {
                            ahead(&targets[given..]);
                            given = targets.len();
                        }
                    }
                    ahead(&targets[given..]);
                }
                let (mut parsed, mut as_module) = parse_file(&source, mode, options).map_err(|e| error(e.message.clone(), Some(e.pos)))?;
                if let Some(rest) = self.options.dropped.from(&source, &parsed) {
                    shown = Some(Arc::new(std::mem::replace(&mut source, rest)));
                    verbatim = None;
                    (parsed, as_module) = parse_file(&source, mode, options).map_err(|e| error(e.message.clone(), Some(e.pos)))?;
                }
                // `import(\`./dir/${name}.js\`)` becomes a choice among imports of the files that fit (the parser noted there is one).
                if !self.options.alone && parsed.ast.variable_import {
                    let mut dirs = Vec::new();
                    let mut warnings = Vec::new();
                    let rewritten = crate::glob::rewrite_dynamic_imports(&source, path, self.cwd, &self.options.resolve.alias, self.resolver.file_system(), &mut dirs, &mut warnings);
                    self.state.0.lock().unwrap().watch_dirs.extend(dirs);
                    diagnostics.extend(warnings.into_iter().map(|message| Diagnostic { severity: Severity::Warning, message, file: Some(path.to_path_buf()), pos: None }));
                    if let Some(rewritten) = rewritten {
                        source = rewritten;
                        verbatim = None;
                        used_glob = true;
                        (parsed, as_module) = parse_file(&source, mode, options).map_err(|e| error(e.message.clone(), Some(e.pos)))?;
                    }
                }
                // `--inject`: a global the module uses that a file exports is imported from it, written on the module's first line so no line moves.
                if !self.options.inject.is_empty() {
                    let mut wanted: Vec<(&Path, Vec<&str>)> = Vec::new();
                    for inject in &self.options.inject {
                        if inject.path == path {
                            continue;
                        }
                        let used: Vec<&str> = inject.names.iter().map(String::as_str).filter(|n| parsed.semantic.unresolved().iter().any(|&id| matches!(parsed.ast.node(id).kind, crate::ast::NodeKind::Ident(a) if parsed.ast.atom(a) == *n))).collect();
                        if !used.is_empty() {
                            wanted.push((&inject.path, used));
                        }
                    }
                    if !wanted.is_empty() {
                        let lines: Vec<String> = wanted
                            .iter()
                            .map(|(file, names)| {
                                let spec = Json::String(file.to_string_lossy().replace('\\', "/")).to_string();
                                if as_module { format!("import {{ {} }} from {spec};", names.join(", ")) } else { format!("var {{ {} }} = require({spec});", names.join(", ")) }
                            })
                            .collect();
                        let prefix = lines.join(" ");
                        // A `#!` line stays the first line.
                        let at = if source.starts_with("#!") { source.find('\n').map_or(source.len(), |n| n + 1) } else { 0 };
                        source.insert_str(at, &format!("{prefix} "));
                        verbatim = None;
                        (parsed, as_module) = parse_file(&source, mode, options).map_err(|e| error(e.message.clone(), Some(e.pos)))?;
                    }
                }
                let own_jsx = if parsed.ast.uses_jsx { self.options.jsx.of_file(&source).map(Box::new) } else { None };
                let mut record = ModuleRecord::build_with(&parsed, own_jsx.as_deref().unwrap_or(&self.options.jsx), &self.options.defines);
                record.jsx = own_jsx;
                record.requests.extend(css_requests);
                // Whatever needed module rules to parse is an ES module, import or export or not.
                // `export =` and `import x = require()` are CommonJS written with TypeScript syntax.
                let as_module = as_module && !parsed.ast.ts_commonjs;
                record.script = self.options.alone && !as_module;
                let kind = if as_module || record.script { ModuleKind::Esm } else { ModuleKind::CommonJs };
                (kind, Some(Tree::from(parsed)), record)
            }
        };
        let mut targets = Vec::with_capacity(record.requests.len());
        let mut given = 0;
        let mut told = self.ask_together(path, &record.requests).into_iter();
        for request in &record.requests {
            let told = told.next().flatten();
            // A server starts no `Worker`: the build for the browser has the script (as in Vite). `./w.js?worker` is asked for by name, and is there.
            if self.options.server && worker.is_none() && request.kind == RequestKind::WorkerUrl {
                targets.push(Target::Unresolved);
                continue;
            }
            targets.push(self.resolve_told(dir, path, request, css.is_some(), told, &mut diagnostics));
            if targets.len() == FIRST_AHEAD || targets.len() % AHEAD == 0 {
                if let Some(ahead) = ahead.filter(|_| record.requests.len() >= 2 * AHEAD) {
                    ahead(&targets[given..]);
                    given = targets.len();
                }
            }
        }
        let side_effects = plugin_side_effects.unwrap_or_else(|| match loader {
            // A value file has no effect of its own: it goes when nothing imports its value. Style sheets always apply.
            Some(l) => l.is_css(),
            None => package.as_ref().is_none_or(|p| p.file_has_side_effects(path)),
        });
        let stamp = if used_glob { None } else { stamp };
        // (An import of names that are not told is the files that fit, which may be others next time.)
        let read_as = read_as.filter(|_| !used_glob && diagnostics.is_empty() && !parsed.as_ref().is_some_and(|p| p.ast.variable_import));
        let mut module = Module { id: ModuleId(slot as u32), path: module_path.to_path_buf(), source: Arc::new(source), shown, kind, parsed, legal: Vec::new(), cut_off: 0, record, edges: Vec::new(), passes: Vec::new(), package, side_effects, asset, css, stamp, read_as, loaded: verbatim.filter(|_| read_as.is_some()), targets: None, memo: Memo::default() };
        module.passes = self.unasked(&module, &targets);
        Ok(Processed { module, targets, diagnostics })
    }

    /// The language an option gives to files with this one's extension.
    fn language_of(&self, path: &Path) -> Option<Language> {
        if self.options.languages.is_empty() {
            return None;
        }
        let ext = format!(".{}", path.extension()?.to_string_lossy().to_ascii_lowercase());
        self.options.languages.iter().rev().find(|(e, _)| *e == ext).map(|(_, language)| *language)
    }

    /// The loader for a file that is not JavaScript or JSON: an option for its extension, else the default.
    fn loader_for(&self, path: &Path) -> Option<Loader> {
        if self.language_of(path).is_some() {
            return None;
        }
        let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
        let ext = name.rsplit_once('.').map(|(_, e)| format!(".{e}"));
        if let Some(ext) = ext {
            if let Some((_, loader)) = self.options.loaders.iter().rev().find(|(e, _)| *e == ext) {
                // (As an entry or in `new URL(…)` it is copied in the same way, and there is no import to keep.)
                return Some(if *loader == Loader::Copy { Loader::File } else { *loader });
            }
        }
        Loader::by_default(&name)
    }

    /// `relative_first`: a bare name in a style sheet is a path next to it before it is a package.
    /// The text of a style sheet with everything in it: the sheets it imports stand where the `@import` was, and the files it points to are data
    /// URLs. `read` gets those files; `within` holds the sheets this one is part of.
    fn inline_sheet(&self, path: &Path, text: &str, local: bool, read: &mut Vec<PathBuf>, within: &mut Vec<PathBuf>, diagnostics: &mut Vec<Diagnostic>) -> Result<String, String> {
        use crate::css::{RefKind, Replacement};
        let mut parsed = crate::css::parse(text, local).map_err(|e| e.to_string())?;
        // (A data URL takes a `#fragment`, but `?#iefix` would be part of the data.)
        for r in parsed.refs.iter_mut().filter(|r| r.kind == RefKind::Url) {
            r.suffix = r.suffix.find('#').map_or(String::new(), |at| r.suffix[at..].to_string());
        }
        let mut before = String::new();
        let mut replacements = Vec::with_capacity(parsed.refs.len());
        for r in &parsed.refs {
            let request = Request { specifier: r.specifier.clone(), kind: RequestKind::Static, attrs: Vec::new(), span: crate::ast::Span { start: 0, end: 0 } };
            let target = self.resolve_request(path.parent().unwrap_or(Path::new("/")), path, &request, true, diagnostics);
            replacements.push(match (&r.kind, target) {
                (RefKind::Import, Target::Path(file)) => {
                    if !within.contains(&file) {
                        let sheet = self.resolver.read_to_string(&file).map_err(|e| format!("Cannot read {}: {e}", file.display()))?;
                        read.push(file.clone());
                        within.push(file.clone());
                        let mut inner = self.inline_sheet(&file, &sheet, local, read, within, diagnostics)?;
                        within.pop();
                        for wrapper in crate::css::import_wrappers(&r.conditions).iter().rev() {
                            inner = format!("{wrapper} {{\n{inner}\n}}");
                        }
                        before.push_str(&inner);
                        before.push('\n');
                    }
                    Replacement::Leave
                }
                (RefKind::Import, Target::External(_)) => Replacement::Keep,
                (RefKind::Compose, Target::Path(file)) => {
                    self.other_sheet(&file)?
                }
                (RefKind::Url, Target::Path(file) | Target::Asset(file)) => {
                    let shown = file.to_string_lossy().into_owned();
                    let plain = PathBuf::from(shown.split('?').next().unwrap_or(&shown));
                    let bytes = self.resolver.read(&plain).map_err(|e| format!("Cannot read {}: {e}", plain.display()))?;
                    read.push(plain.clone());
                    Replacement::Text(format!("data:{};base64,{}", crate::loader::mime(&plain.to_string_lossy()), crate::loader::base64(&bytes)))
                }
                _ => Replacement::Leave,
            });
        }
        let seed = if local { Some(self.css_names(path, text, &parsed)?.0) } else { None };
        let rendered = crate::css::render(text, &parsed, &replacements, seed.as_deref(), false);
        let css = format!("{}{before}{}", rendered.hoisted.iter().map(|rule| format!("{rule}\n")).collect::<String>(), rendered.css);
        // (Once, for all of it.)
        if within.len() > 1 {
            return Ok(css);
        }
        let target = self.options.css_target;
        let css = target.and_then(crate::css_lower::Engines::of).and_then(|engines| crate::css_lower::lower(&css, &[], &engines)).map_or(css, |l| l.0);
        Ok(if self.options.minify_inline_css { crate::css::minify_text_for(&css, target.map_or_else(Default::default, crate::css_fold::Support::of)) } else { css })
    }

    /// `new URL("x.wasm", import.meta.url)`: a plugin says what the name is, or it is a file beside the module. Anything else stays as written.
    fn resolve_beside(&self, dir: &Path, file: &Path, request: &Request) -> Target {
        if let Some(host) = &self.options.plugins {
            if let Ok(Some(found)) = host.resolve_id(&request.specifier, Some(&file.to_string_lossy()), false, "import-statement") {
                return if found.external { Target::Unresolved } else { Target::Path(PathBuf::from(found.id)) };
            }
        }
        let mut beside = request.clone();
        beside.specifier = format!("./{}", request.specifier).into();
        match self.resolve_request_inner(dir, file, &beside, false, None, &mut Vec::new()) {
            Target::Path(p) if self.resolver.file_system().is_file(&split_query(&p).0) => Target::Path(p),
            _ => Target::Unresolved,
        }
    }

    /// What the plugins say to the imports of a module, by their place in `requests`, when they are asked for all of them at once: one after another
    /// each would wait for the answer to the one before. Nothing where a request is not theirs, or is one with rules of its own.
    fn ask_together(&self, file: &Path, requests: &[Request]) -> Vec<Option<Told>> {
        let Some(host) = self.options.plugins.as_ref().filter(|_| requests.len() > 1) else { return Vec::new() };
        let theirs = |request: &Request| {
            !matches!(request.kind, RequestKind::AssetUrl | RequestKind::WorkerUrl)
                && self.options.federation.as_ref().is_none_or(|f| f.intercept(&request.specifier, request.kind).is_none())
                && !self.is_external(&request.specifier)
        };
        let asked: Vec<usize> = (0..requests.len()).filter(|&at| theirs(&requests[at])).collect();
        let sources: Vec<_> = asked.iter().map(|&at| (requests[at].specifier.as_str(), plugin_kind(requests[at].kind), requests[at].attrs.as_slice())).collect();
        let mut told: Vec<Option<Told>> = requests.iter().map(|_| None).collect();
        for (at, answer) in asked.into_iter().zip(host.resolve_ids(&sources, Some(&file.to_string_lossy()), false)) {
            told[at] = Some(answer);
        }
        told
    }

    fn resolve_request(&self, dir: &Path, file: &Path, request: &Request, relative_first: bool, diagnostics: &mut Vec<Diagnostic>) -> Target {
        self.resolve_told(dir, file, request, relative_first, None, diagnostics)
    }

    /// `told`: what the plugins said already (see `ask_together`).
    fn resolve_told(&self, dir: &Path, file: &Path, request: &Request, relative_first: bool, told: Option<Told>, diagnostics: &mut Vec<Diagnostic>) -> Target {
        if self.options.alone {
            let code = matches!(request.kind, RequestKind::WorkerUrl | RequestKind::AssetUrl | RequestKind::Resolve);
            return if code { Target::Unresolved } else { Target::External(request.specifier.clone()) };
        }
        if request.kind == RequestKind::WorkerUrl {
            // The script is built on its own: the module is the file with a mark that says so.
            let mut plain = request.clone();
            plain.specifier = request.specifier.trim_end_matches("?rk-worker").to_string();
            let found = if plain.specifier.starts_with(['.', '/']) { self.resolve_request_inner(dir, file, &plain, relative_first, None, diagnostics) } else { self.resolve_beside(dir, file, &plain) };
            return match found {
                Target::Path(p) => Target::Asset(PathBuf::from(format!("{}?rk-worker", p.display()))),
                Target::External(_) => Target::Unresolved,
                other => other,
            };
        }
        // (What a style sheet names has its own rules.)
        let beside = request.kind == RequestKind::AssetUrl && !relative_first && !request.specifier.starts_with(['.', '/']);
        let target = if beside { self.resolve_beside(dir, file, request) } else { self.resolve_request_inner(dir, file, request, relative_first, told, diagnostics) };
        if request.kind != RequestKind::AssetUrl {
            return match target {
                Target::Path(p) if self.options.outside_files.has(&p) => Target::External(p.to_string_lossy().into_owned()),
                Target::Path(p) if !relative_first && self.options.loaders.iter().any(|(_, loader)| *loader == Loader::Copy) && Copies::of(self.options).has(&p.to_string_lossy()) => Target::External(p.to_string_lossy().into_owned()),
                other => other,
            };
        }
        // A script is not a copied file; `new URL("./worker.js", import.meta.url)` stays as written.
        match target {
            Target::Path(p) if p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "mts" | "cts")) => Target::Unresolved,
            // A text, a sheet or JSON is something else when it is imported, so its address is a module of its own.
            Target::Path(p) if !relative_first && !p.to_string_lossy().contains('?') && (p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")) || self.language_of(&p).is_some() || self.loader_for(&p).is_some_and(|l| l.is_css() || matches!(l, Loader::Text))) => Target::Asset(PathBuf::from(format!("{}?url", p.display()))),
            Target::Path(p) => Target::Asset(p),
            Target::External(_) => Target::Unresolved,
            other => other,
        }
    }

    fn resolve_request_inner(&self, dir: &Path, file: &Path, request: &Request, relative_first: bool, told: Option<Told>, diagnostics: &mut Vec<Diagnostic>) -> Target {
        let specifier = request.specifier.as_str();
        if let Some(federation) = &self.options.federation {
            match federation.intercept(specifier, request.kind) {
                Some(crate::federation::Intercept::Module(path)) => return Target::Path(path),
                Some(crate::federation::Intercept::Dynamic) => return Target::External(specifier.to_string()),
                None => {}
            }
        }
        if self.is_external(specifier) {
            return Target::External(specifier.to_string());
        }
        // (As it is written, before it is looked for: the file need not be there yet.)
        if !self.options.outside_files.patterns.is_empty() && specifier.starts_with(['.', '/']) {
            let named = crate::resolve::normalize(&dir.join(specifier));
            if self.options.outside_files.has(&named) {
                return Target::External(named.to_string_lossy().into_owned());
            }
        }
        let kind = if matches!(request.kind, RequestKind::Require | RequestKind::Resolve) { ResolveKind::Require } else { ResolveKind::Import };
        if let Some(host) = &self.options.plugins {
            match told.unwrap_or_else(|| host.resolve_ids(&[(specifier, plugin_kind(request.kind), &request.attrs)], Some(&file.to_string_lossy()), false).pop().expect("an answer")) {
                Ok(Some(found)) if found.external => return Target::External(found.id),
                Ok(Some(found)) => {
                    let path = PathBuf::from(found.id);
                    if let Some(has) = found.side_effects {
                        self.with_effects.lock().unwrap().insert(path.clone(), has);
                    }
                    return Target::Path(path);
                }
                Ok(None) => {}
                Err(message) => {
                    diagnostics.push(Diagnostic { severity: Severity::Error, message, file: Some(file.to_path_buf()), pos: Some(request.span.start) });
                    return Target::Unresolved;
                }
            }
            if self.is_package_outside(specifier) {
                return Target::External(specifier.to_string());
            }
        }
        if self.options.empty_builtins && is_node_builtin(specifier) {
            return Target::Path(PathBuf::from(format!("\0browser-external:{}", specifier.trim_start_matches("node:"))));
        }
        // In a style sheet `/fonts/a.woff2` is a file of the project (its root, then `public/`) before it is a place on the disk;
        // one that is nowhere stays as written, to be found when the page loads.
        // The same for an import in a script (`import icons from '/icons.svg'`, which a Vue template becomes) when no such file is on the disk.
        let on_disk = specifier.starts_with('/') && self.resolver.file_system().is_file(Path::new(specifier.split(['?', '#']).next().unwrap_or(specifier)));
        if specifier.starts_with('/') && !specifier.starts_with("//") && (relative_first || !on_disk) {
            let inside = specifier.trim_start_matches('/');
            let (inside, query) = match inside.split_once('?') {
                Some((bare, query)) => (bare, Some(query)),
                None => (inside, None),
            };
            for base in [self.cwd.to_path_buf(), self.cwd.join("public")] {
                let candidate = base.join(inside);
                if self.resolver.file_system().is_file(&candidate) {
                    return Target::Path(match query {
                        Some(query) => PathBuf::from(format!("{}?{query}", candidate.to_string_lossy())),
                        None => candidate,
                    });
                }
            }
            if relative_first && !on_disk {
                return Target::Unresolved;
            }
        }
        if relative_first && !specifier.starts_with('.') && !specifier.starts_with('/') {
            if let Ok(found) = self.resolver.resolve(dir, &format!("./{specifier}"), kind) {
                return Target::Path(found.path);
            }
        }
        // `./logo.svg?raw` and `./icon.svg?react`: the file is looked for without the query, which stays on the module's name.
        if let Some((bare, query)) = specifier.split_once('?') {
            if !bare.is_empty() && !query.contains(['/', '\\']) && request.kind != RequestKind::Resolve {
                if let Ok(found) = self.resolver.resolve(dir, bare, kind) {
                    return Target::Path(PathBuf::from(format!("{}?{query}", found.path.to_string_lossy())));
                }
            }
        }
        match self.resolver.resolve(dir, specifier, kind) {
            // `require.resolve` only wants the path; the file is not part of the bundle.
            Ok(found) if request.kind == RequestKind::Resolve => Target::External(found.path.to_string_lossy().into_owned()),
            // A native addon cannot be bundled; it stays where it is and is loaded from there.
            Ok(found) if found.path.extension().is_some_and(|e| e == "node") => Target::External(found.path.to_string_lossy().into_owned()),
            Ok(found) if self.options.server && self.left_to_the_server(specifier, &found.path, kind) => Target::External(self.resolver.name_for_server(specifier, &found.path)),
            Ok(found) => Target::Path(found.path),
            Err(e) => {
                let severity = if request.kind == RequestKind::Static { Severity::Error } else { Severity::Warning };
                diagnostics.push(Diagnostic { severity, message: e.to_string(), file: Some(file.to_path_buf()), pos: Some(request.span.start) });
                Target::Unresolved
            }
        }
    }

    /// The data URL a copied file is written as when the config of an application wants small files in what refers to them (as Vite does).
    fn data_url(&self, path: &Path, query: &str, file_name: &str, bytes: &[u8], loader: Loader, is_worker: bool) -> Result<Option<String>, String> {
        let Some(host) = self.options.plugins.as_ref().filter(|host| host.info.inline_limit > 0 || host.info.asks_inline) else { return Ok(None) };
        let has = |name: &str| query.split('&').any(|part| part.split_once('=').map_or(part, |(key, _)| key) == name);
        if is_worker || !(loader == Loader::File || loader == Loader::DataUrl) || has("no-inline") {
            return Ok(None);
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
        if !has("inline") {
            // (A page, a script or a sheet is asked for by its address.)
            if matches!(ext.as_str(), "html" | "js" | "mjs" | "cjs" | "ts" | "css" | "scss" | "sass" | "less" | "styl" | "stylus" | "pcss" | "postcss") {
                return Ok(None);
            }
            let asked = if host.info.asks_inline { host.inline_asset(&path.to_string_lossy())? } else { None };
            if !asked.unwrap_or(bytes.len() < host.info.inline_limit && !crate::loader::is_lfs_note(bytes)) {
                return Ok(None);
            }
        }
        Ok(Some(crate::loader::inline_url(file_name, bytes)))
    }

    /// What the names of a CSS module are in the page (a seed for `css::render`), and the names that scripts find each by when the config says it.
    fn css_names(&self, path: &Path, text: &str, parsed: &crate::css::Parsed) -> Result<(String, Option<HashMap<String, Vec<String>>>), String> {
        let Some(host) = self.options.plugins.as_ref().filter(|host| host.info.names_classes) else { return Ok((self.css_seed(path), None)) };
        let names = host.class_names(&path.to_string_lossy(), text, &parsed.own_names(text), &parsed.values)?;
        let seed = crate::css::table_seed(names.iter().map(|(raw, name, _)| (raw.as_str(), name.as_str())));
        Ok((seed, Some(names.into_iter().map(|(raw, _, exported)| (raw, exported)).collect())))
    }

    /// What a `composes: … from` of another sheet needs of it: its names and its `@value`s.
    fn other_sheet(&self, file: &Path) -> Result<crate::css::Replacement, String> {
        let text = self.resolver.read_to_string(file).unwrap_or_default();
        Ok(match crate::css::parse(&text, true) {
            Ok(parsed) => crate::css::Replacement::Sheet(self.css_names(file, &text, &parsed)?.0, parsed.values),
            Err(_) => crate::css::Replacement::Sheet(self.css_seed(file), Vec::new()),
        })
    }

    /// What goes in front of a style sheet's local class names so two sheets never share one:
    /// a hash of the file's place in the project.
    fn css_seed(&self, path: &Path) -> String {
        let relative = path.strip_prefix(self.cwd).unwrap_or(path);
        let mut seed = crate::loader::hash(relative.to_string_lossy().as_bytes(), 5);
        // The name is a CSS identifier (`.2hnx2_card` is not one), so it starts with a letter.
        if let Some(first) = seed.chars().next().filter(char::is_ascii_digit) {
            seed.replace_range(0..1, &char::from(b'u' + (first as u8 - b'2') % 6).to_string());
        }
        if let Some(pattern) = &self.options.css_module_names {
            let file = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let file = file.strip_suffix(".module").unwrap_or(&file);
            let word = |text: &str| text.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' }).collect::<String>();
            return pattern.replace("[name]", &word(file)).replace("[hash]", &seed).replace("[local]", "\0");
        }
        seed
    }

    /// Whether a server loads the package `specifier` itself: it is installed (a linked package of the same repository is not), a file Node
    /// reads, and what the project's own folder finds under that name too. A package that only another package can see is bundled, since
    /// the output is not next to it. `ssr.noExternal` and `ssr.external` of a Vite config have the first word.
    fn left_to_the_server(&self, specifier: &str, found: &Path, kind: ResolveKind) -> bool {
        if !is_package_name(specifier) || self.options.resolve.alias.iter().any(|a| a.matches(specifier)) {
            return false;
        }
        let rule = self.options.plugins.as_ref().map_or(crate::plugins::ServerPackage::Default, |host| host.server_package(specifier));
        let linked_too = match rule {
            crate::plugins::ServerPackage::External => return true,
            crate::plugins::ServerPackage::Bundle => return false,
            crate::plugins::ServerPackage::Linked => true,
            crate::plugins::ServerPackage::Default => false,
        };
        match loadable(&self.resolver, self.cwd, specifier, found, kind) {
            crate::plugins::Loadable::Installed => true,
            crate::plugins::Loadable::Linked => linked_too,
            crate::plugins::Loadable::No => false,
        }
    }

    /// A package with `--packages=external`. Plugins have the first word: `virtual:a` and `@/a` look like packages and may be theirs.
    fn is_package_outside(&self, specifier: &str) -> bool {
        self.options.packages_external && is_package_name(specifier) && !self.options.resolve.alias.iter().any(|a| a.matches(specifier))
    }

    fn is_external(&self, specifier: &str) -> bool {
        if self.options.node_builtins && !self.options.empty_builtins && is_node_builtin(specifier) {
            return true;
        }
        if self.options.plugins.is_none() && self.is_package_outside(specifier) {
            return true;
        }
        self.options.external.iter().any(|e| external_matches(e, specifier))
    }
}

/// Whether a server that runs in `root` finds the file `found` under the name of its package, and can read it.
fn loadable(resolver: &Resolver, root: &Path, specifier: &str, found: &Path, kind: ResolveKind) -> crate::plugins::Loadable {
    use crate::plugins::Loadable;
    let runs = found.extension().is_none_or(|e| e == "js" || e == "mjs" || e == "cjs");
    if !runs || !resolver.resolve(root, specifier, kind).is_ok_and(|own| own.path == found) {
        Loadable::No
    } else if found.components().any(|c| c.as_os_str() == "node_modules") {
        Loadable::Installed
    } else {
        Loadable::Linked
    }
}

/// Whether the external `pattern` (`--external:NAME`) names `specifier`: the same text; a `*` stands for any text (`@scope/*`,
/// `*.png`, `lib-*-core`; one `*`, as in esbuild); and a package name also names what is inside the package (`react` and `react/jsx-runtime`).
pub fn external_matches(pattern: &str, specifier: &str) -> bool {
    if let Some((head, tail)) = pattern.split_once('*') {
        return specifier.len() >= head.len() + tail.len() && specifier.starts_with(head) && specifier.ends_with(tail);
    }
    let package_like = !pattern.starts_with(['.', '/']) && !pattern.ends_with('/');
    pattern == specifier || (package_like && specifier.strip_prefix(pattern).is_some_and(|rest| rest.starts_with('/')))
}

#[cfg(test)]
mod external_tests {
    use super::external_matches;

    #[test]
    fn external_patterns() {
        assert!(external_matches("react", "react"));
        assert!(external_matches("react", "react/jsx-runtime"));
        assert!(!external_matches("react", "react-dom"));
        assert!(external_matches("@scope/*", "@scope/pkg/deep"));
        assert!(external_matches("de*", "dep"));
        assert!(external_matches("*.png", "a/b.png"));
        assert!(external_matches("lib-*-core", "lib-x-core"));
        assert!(!external_matches("lib-*-core", "lib-core"));
        assert!(!external_matches("./a", "./a/b"));
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Module,
    Script,
    /// A `.js` file nobody has labeled: a script unless it turns out to use module syntax.
    Auto,
}

/// The language a file is written in, from its name.
fn syntax_for(path: &Path) -> ParseOptions {
    let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if name.ends_with(".d.ts") || name.ends_with(".d.mts") || name.ends_with(".d.cts") {
        return ParseOptions::new(true).declaration_file();
    }
    let mut options = ParseOptions::new(true);
    if name.ends_with(".ts") || name.ends_with(".mts") || name.ends_with(".cts") || name.ends_with(".tsx") {
        options = options.typescript();
    }
    if name.ends_with(".tsx") || name.ends_with(".jsx") {
        options = options.with_jsx();
    }
    options
}

/// Parses a file, returning the tree and whether it was read as an ES module.
/// The files named by the imports a text begins with (`export ... from` is one), up to the first that is anything but plain, and no more than
/// `LEADING`. Only a hint of what the parser finds: an import left out here is found there.
fn leading_imports(source: &str) -> Vec<(&str, RequestKind)> {
    use crate::lexer::{Kind, Kw, Lexer, Punct};
    let mut out = Vec::new();
    let Ok(mut lexer) = Lexer::new(source) else { return out };
    let mut next = || lexer.next_token().ok().filter(|t| t.kind != Kind::Eof);
    let mut token = next();
    // `"use strict";`
    while token.as_ref().is_some_and(|t| matches!(t.kind, Kind::String | Kind::Punct(Punct::Semi))) {
        token = next();
    }
    while token.as_ref().is_some_and(|t| matches!(t.kind, Kind::Keyword(Kw::Import | Kw::Export)) && !t.escaped) {
        let export = token.as_ref().is_some_and(|t| t.kind == Kind::Keyword(Kw::Export));
        let mut names = false;
        let mut last = "";
        let text = loop {
            let Some(t) = next() else { return out };
            // `export default "text"`, `export { a }` and a line with nothing but a string: those name no file.
            let first = last.is_empty();
            if export && (first && !matches!(t.kind, Kind::Punct(Punct::LBrace | Punct::Star)) || t.kind == Kind::String && !names && last != "from") {
                return out;
            }
            last = &source[t.start as usize..t.end as usize];
            match t.kind {
                Kind::Punct(Punct::LBrace) => names = true,
                Kind::Punct(Punct::RBrace) => names = false,
                // `{ "any name" as x }`
                Kind::String if names => {}
                Kind::String => break &source[t.start as usize + 1..t.end as usize - 1],
                Kind::Ident | Kind::Keyword(_) | Kind::Punct(Punct::Comma | Punct::Star) => {}
                // `import(...)`, `import.meta`
                _ => return out,
            }
        };
        token = next();
        // `with { type: "json" }` has a say in what is read.
        let attributes = token.as_ref().is_some_and(|t| t.kind == Kind::Keyword(Kw::With) || source.get(t.start as usize..t.end as usize) == Some("assert"));
        if attributes || text.contains('\\') {
            return out;
        }
        out.push((text, RequestKind::Static));
        if out.len() == LEADING {
            return out;
        }
        while token.as_ref().is_some_and(|t| t.kind == Kind::Punct(Punct::Semi)) {
            token = next();
        }
    }
    // `var a = require("a"), b = require("b");`
    let is = |t: &Option<crate::lexer::Token>, kind: Kind| t.as_ref().is_some_and(|t| t.kind == kind && !t.escaped);
    while [Kw::Var, Kw::Const].iter().any(|&w| is(&token, Kind::Keyword(w))) || token.as_ref().is_some_and(|t| t.kind == Kind::Ident && &source[t.start as usize..t.end as usize] == "let") {
        loop {
            if !is(&next(), Kind::Ident) || !is(&next(), Kind::Punct(Punct::Eq)) {
                return out;
            }
            let Some(callee) = next() else { return out };
            if &source[callee.start as usize..callee.end as usize] != "require" || !is(&next(), Kind::Punct(Punct::LParen)) {
                return out;
            }
            let Some(name) = next().filter(|t| t.kind == Kind::String) else { return out };
            let text = &source[name.start as usize + 1..name.end as usize - 1];
            if text.contains('\\') || !is(&next(), Kind::Punct(Punct::RParen)) {
                return out;
            }
            out.push((text, RequestKind::Require));
            if out.len() == LEADING {
                return out;
            }
            token = next();
            if !is(&token, Kind::Punct(Punct::Comma)) {
                break;
            }
        }
        while is(&token, Kind::Punct(Punct::Semi)) {
            token = next();
        }
    }
    out
}

fn parse_file(source: &str, mode: Mode, syntax: ParseOptions) -> Result<(Parsed, bool), ParseError> {
    let as_script = ParseOptions { module: false, ..syntax };
    let as_module = ParseOptions { module: true, ..syntax };
    match mode {
        Mode::Module => parse(source, as_module).map(|p| (p, true)),
        // `.cts` is CommonJS with TypeScript's module syntax (`export =`), which only parses
        // as a module; it is still treated as CommonJS.
        Mode::Script if syntax.ts => parse(source, as_module).map(|p| (p, false)),
        Mode::Script => parse(source, as_script).map(|p| (p, false)),
        Mode::Auto => match parse(source, as_script) {
            Ok(parsed) => Ok((parsed, false)),
            // Module syntax is a syntax error in a script, and usually near the top of the
            // file, so the failed attempt is cheap. If neither reading works, report the
            // error that got further: it is the better guess at what the file is.
            Err(script_error) => parse(source, as_module).map(|p| (p, true)).map_err(|module_error| {
                if module_error.pos >= script_error.pos { module_error } else { script_error }
            }),
        },
    }
}

/// Turns the discovery result into the final graph: modules renumbered in depth-first order
/// from the entries, so the numbering does not depend on thread timing.
/// Queues the modules that were held back (see `Context::unasked`) and have a name that is asked for. False when there are none.
///
/// A module asks for what it imports, whether it uses it or not. What it passes on it asks for when someone asks for that name of it.
fn ask_held(shared: &mut Shared) -> bool {
    /// `None`: every name (`import * as a`, `require`, `import()`).
    type Asked = (usize, Option<String>);
    let mut list: Vec<Asked> = Vec::new();
    let slot_of = |edge: &Edge| if let Edge::Module(id) = edge { Some(id.index()) } else { None };
    for module in shared.modules.iter().flatten() {
        let record = &module.record;
        let mut named = vec![false; module.edges.len()];
        for import in &record.imports {
            named[import.request] = true;
            if let Some(slot) = slot_of(&module.edges[import.request]) {
                list.push((
                    slot,
                    match &import.name {
                        ImportName::Default => Some("default".to_string()),
                        ImportName::Named(name) => Some(name.clone()),
                        ImportName::Namespace => None,
                    },
                ));
            }
        }
        for export in &record.exports {
            if let ExportSource::Indirect { request, .. } = export.source {
                named[request] = true;
            }
        }
        for &request in &record.star_exports {
            named[request] = true;
        }
        list.extend(module.edges.iter().zip(&named).filter(|(_, named)| !**named).filter_map(|(edge, _)| Some((slot_of(edge)?, None))));
    }
    let mut seen: crate::fxhash::FastSet<Asked> = list.iter().cloned().collect();
    let mut found = false;
    while let Some((slot, name)) = list.pop() {
        let Some(module) = shared.modules[slot].as_ref() else { continue };
        let record = &module.record;
        // The requests to follow, each with the name to ask for there.
        let mut follow: Vec<(usize, Option<String>)> = Vec::new();
        let mut own = false;
        for export in record.exports.iter().filter(|e| name.as_ref().is_none_or(|n| *n == e.exported)) {
            own = true;
            if let ExportSource::Indirect { request, name } = &export.source {
                follow.push((
                    *request,
                    match name {
                        ImportName::Default => Some("default".to_string()),
                        ImportName::Named(name) => Some(name.clone()),
                        ImportName::Namespace => None,
                    },
                ));
            }
        }
        if name.is_none() || !own && name.as_deref() != Some("default") {
            follow.extend(record.star_exports.iter().map(|&request| (request, name.clone())));
        }
        for (request, name) in follow {
            if module_edge_is_held(shared, slot, request) {
                let held = shared.held.get_mut(&slot).expect("held");
                let at = held.iter().position(|(r, _)| *r == request).expect("held");
                let (_, path) = held.swap_remove(at);
                if held.is_empty() {
                    shared.held.remove(&slot);
                }
                let target = shared.register(path);
                shared.modules[slot].as_mut().expect("a module").edges[request] = Edge::Module(ModuleId(target as u32));
                found = true;
            }
            let Some(target) = slot_of(&shared.modules[slot].as_ref().expect("a module").edges[request]) else { continue };
            let asked = (target, name);
            if seen.insert(asked.clone()) {
                list.push(asked);
            }
        }
    }
    found
}

fn module_edge_is_held(shared: &Shared, slot: usize, request: usize) -> bool {
    shared.modules[slot].as_ref().is_some_and(|m| m.edges[request] == Edge::Unasked)
}

fn finish(shared: Shared, entry_slots: &[usize]) -> Graph {
    let Shared { mut modules, paths, mut diagnostics, mut watch_dirs, .. } = shared;
    let mut visited = vec![false; modules.len()];
    let mut new_id: Vec<Option<u32>> = vec![None; modules.len()];
    let mut order: Vec<usize> = Vec::new();
    let mut stack: Vec<usize> = entry_slots.iter().rev().copied().collect();
    while let Some(slot) = stack.pop() {
        if std::mem::replace(&mut visited[slot], true) {
            continue;
        }
        // A file that failed to read or parse leaves its slot empty; a diagnostic holds the
        // reason, and edges to it become unresolved.
        let Some(module) = &modules[slot] else { continue };
        new_id[slot] = Some(order.len() as u32);
        order.push(slot);
        // Pushed in reverse so the first import is visited first.
        for edge in module.edges.iter().rev() {
            if let Edge::Module(id) = edge {
                stack.push(id.index());
            }
        }
    }
    // A file that was read because one with an error names it is in no import: what is wrong with it is not said, whichever was read first.
    let unasked: crate::fxhash::FastSet<&Path> = visited.iter().zip(&paths).filter(|(seen, _)| !**seen).map(|(_, path)| path.as_path()).collect();
    diagnostics.retain(|d| d.file.as_deref().is_none_or(|file| !unasked.contains(file)));
    let mut result: Vec<Module> = order.iter().map(|&slot| *modules[slot].take().unwrap()).collect();
    for (index, module) in result.iter_mut().enumerate() {
        module.id = ModuleId(index as u32);
        for edge in &mut module.edges {
            if let Edge::Module(old) = *edge {
                *edge = match new_id[old.index()] {
                    Some(id) => Edge::Module(ModuleId(id)),
                    None => Edge::Unresolved,
                };
            }
        }
    }
    let entries = entry_slots.iter().filter_map(|&s| new_id[s].map(ModuleId)).collect();
    crate::missing::settle(&result, &mut diagnostics);
    // Thread timing also shuffles diagnostics; sort them so the output is stable.
    diagnostics.sort_by(|a, b| (&a.file, a.pos, &a.message).cmp(&(&b.file, b.pos, &b.message)));
    diagnostics.dedup_by(|a, b| a.file == b.file && a.pos == b.pos && a.message == b.message);
    Graph { copies: Copies::default(), outside_files: OutsideFiles::default(), keeps_names: false, jsx: JsxOptions::default(), decorator_metadata: false, experimental_decorators: false, assign_fields: false, defines: Default::default(), modules: result, entries, diagnostics, pure_calls: Vec::new(), watch_dirs: { watch_dirs.sort(); watch_dirs.dedup(); watch_dirs }, keeps_modules: false, kept_names: Mutex::new(None), kept_links: Mutex::new(None), kept_shake: Mutex::new(None), kept_settled: Default::default(), built_for: None, json_names: Default::default() }
}

const NODE_BUILTINS: &[&str] = &[
    "assert", "async_hooks", "buffer", "child_process", "cluster", "console", "constants", "crypto", "dgram", "diagnostics_channel", "dns", "domain", "events",
    "fs", "http", "http2", "https", "inspector", "module", "net", "os", "path", "perf_hooks", "process", "punycode", "querystring", "readline", "repl", "stream",
    "string_decoder", "sys", "timers", "tls", "trace_events", "tty", "url", "util", "v8", "vm", "wasi", "worker_threads", "zlib",
];

/// `fs`, `fs/promises`, `node:test`, ... The `node:` prefix always means a built-in.
pub fn is_node_builtin(specifier: &str) -> bool {
    if specifier.starts_with("node:") {
        return true;
    }
    let root = specifier.split('/').next().unwrap_or(specifier);
    NODE_BUILTINS.contains(&root)
}

/// For use by callers that hold a path relative to the working directory.
pub fn absolute(cwd: &Path, path: &str) -> PathBuf {
    normalize(&cwd.join(path))
}

#[cfg(test)]
mod tests;

/// A file given to `--inject` and the names it exports.
#[derive(Clone, Debug)]
pub struct Inject {
    pub path: PathBuf,
    pub names: Vec<String>,
}

impl Inject {
    /// The names `path` exports (not `default`), read from the file.
    pub fn read(path: &Path) -> Result<Inject, String> {
        let text = crate::reads::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let parsed = parse(&text, syntax_for(path)).map_err(|e| format!("{}: {}", path.display(), e.message))?;
        let record = ModuleRecord::build(&parsed);
        let names: Vec<String> = record.exports.iter().map(|e| e.exported.clone()).filter(|n| n != "default").collect();
        if names.is_empty() {
            return Err(format!("{}: has no named exports to inject", path.display()));
        }
        Ok(Inject { path: path.to_path_buf(), names })
    }
}

/// A name of a package (`react`, `@scope/pkg/sub`), not a path (`./a`, `/a`, `C:\a`), an address or a `#` import of the package itself.
fn is_package_name(specifier: &str) -> bool {
    let first = specifier.chars().next();
    let path_like = matches!(first, Some('.' | '/' | '#' | '\\')) || specifier.as_bytes().get(1) == Some(&b':') || specifier.contains("://") || specifier.starts_with("data:") || specifier.starts_with('\0');
    !specifier.is_empty() && !path_like
}

/// A module name with a query (`/a/logo.svg?raw`): the file, and the query without the `?`.
fn split_query(path: &Path) -> (PathBuf, String) {
    let text = path.to_string_lossy();
    // `\\?\C:\dir` (a Windows verbatim path) has a `?` that starts nothing: a query never holds a path separator.
    match text.rsplit_once('?') {
        Some((file, query)) if !file.is_empty() && !query.contains(['/', '\\']) && !text.starts_with('\0') => (PathBuf::from(file), query.to_string()),
        _ => (path.to_path_buf(), String::new()),
    }
}

/// The module `./a.wasm?init` is: `init(imports)` resolves to the instance, reading the file with Node's `fs` there and with `fetch` in a browser.
fn wasm_init_module(url: &str) -> String {
    format!(
        "export default async function init(imports) {{\n  const url = new URL({url}, import.meta.url);\n  if (typeof process !== \"undefined\" && process.versions && process.versions.node && url.protocol === \"file:\") {{\n    const {{ readFile }} = await import(\"node:fs/promises\");\n    const {{ fileURLToPath }} = await import(\"node:url\");\n    return (await WebAssembly.instantiate(await readFile(fileURLToPath(url)), imports)).instance;\n  }}\n  const response = await fetch(url);\n  if (WebAssembly.instantiateStreaming && (response.headers.get(\"content-type\") || \"\").startsWith(\"application/wasm\")) return (await WebAssembly.instantiateStreaming(response, imports)).instance;\n  return (await WebAssembly.instantiate(await response.arrayBuffer(), imports)).instance;\n}}\n"
    )
}

fn quote(text: &str) -> String {
    Json::String(text.to_string()).to_string()
}

/// What a worker query asks for: the script built alone (what `new Worker(new URL(...))` copies), or a module that makes the worker.
enum WorkerQuery {
    Bundled,
    Wrapper { shared: bool, inline: bool, url: bool },
}

fn worker_query(query: &str) -> Option<WorkerQuery> {
    let parts: Vec<&str> = query.split('&').collect();
    let has = |name: &str| parts.contains(&name);
    if has("rk-worker") {
        Some(WorkerQuery::Bundled)
    } else if has("worker") || has("sharedworker") {
        Some(WorkerQuery::Wrapper { shared: has("sharedworker"), inline: has("inline"), url: has("url") })
    } else {
        None
    }
}

/// What a query asks for by itself (as in Vite): `?raw` is the text, `?url` the address of a copied file, `?inline` a data URL.
/// `lang.css` or `lang.ts` in a query: the extension of the language the part is written in.
fn lang_extension(query: &str) -> Option<&str> {
    query.split('&').find_map(|part| part.strip_prefix("lang.")).filter(|ext| !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric()))
}

fn query_loader(query: &str) -> Option<Loader> {
    query.split('&').find_map(|part| match part.split_once('=').map_or(part, |(k, _)| k) {
        "raw" => Some(Loader::Text),
        "url" => Some(Loader::File),
        "inline" => Some(Loader::DataUrl),
        _ => None,
    })
}

/// How an entry is written as an import: a path is kept, a bare name is taken as relative to the project. A name that starts
/// with `/` is kept too, on Windows as well (there `/@rathkit/federation/core.js` is not an absolute path, but it is not
/// relative either: it is the id of a module a plugin supplies).
pub(crate) fn entry_specifier(entry: &str) -> String {
    let relative = entry == "." || entry == ".." || entry.starts_with("./") || entry.starts_with("../");
    if relative || entry.starts_with('/') || Path::new(entry).is_absolute() { entry.to_string() } else { format!("./{entry}") }
}

#[cfg(test)]
mod entry_tests {
    use super::entry_specifier;

    #[test]
    fn an_entry_that_starts_with_a_slash_is_not_made_relative() {
        assert_eq!(entry_specifier("/@rathkit/federation/core.js"), "/@rathkit/federation/core.js");
        assert_eq!(entry_specifier("src/main.js"), "./src/main.js");
        assert_eq!(entry_specifier("../x.js"), "../x.js");
    }
}

#[cfg(test)]
mod thread_tests {
    use super::*;

    /// A chain where each module imports the next three (only a few files are ever in flight), then a fan of a hundred leaves.
    fn write_project(dir: &Path) {
        let n = 300;
        for i in 0..n {
            let mut text = String::new();
            for j in (i + 1)..(i + 4).min(n) {
                text += &format!("import {{ f{j} }} from './m{j}.js';\n");
            }
            text += &format!("export function f{i}() {{ return {i}; }}\n");
            std::fs::write(dir.join(format!("m{i}.js")), text).unwrap();
        }
        let mut main = String::from("import './m0.js';\n");
        for k in 0..100 {
            std::fs::write(dir.join(format!("leaf{k}.js")), format!("export const l{k} = {k};\n")).unwrap();
            main += &format!("import './leaf{k}.js';\n");
        }
        std::fs::write(dir.join("main.js"), main).unwrap();
    }

    #[test]
    fn every_thread_count_finds_the_same_modules_in_the_same_order() {
        let dir = std::env::temp_dir().join(format!("rk-graph-threads-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        write_project(&dir);
        let shape = |threads: usize| {
            let options = GraphOptions { threads, ..GraphOptions::default() };
            let graph = build(&dir, &["main.js".to_string()], &options);
            assert!(!graph.has_errors(), "{:?}", graph.diagnostics.iter().map(|d| &d.message).collect::<Vec<_>>());
            graph.modules.iter().map(|m| (m.path.clone(), m.edges.len())).collect::<Vec<_>>()
        };
        let one = shape(1);
        assert_eq!(one.len(), 401);
        for threads in [2, 3, 4, 16] {
            assert_eq!(shape(threads), one, "threads: {threads}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Imports are handed to the other workers before the file that has them is done: some of them are not there, some come twice, and the
    /// files import the big one back.
    #[test]
    fn every_thread_count_says_the_same_of_a_file_with_missing_imports() {
        let dir = std::env::temp_dir().join(format!("rk-graph-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut main = String::new();
        for k in 0..90 {
            main += &format!("import './leaf{k}.js';\n");
            match k % 30 {
                7 => main += &format!("import './missing{k}.js';\n"),
                11 => main += "import './leaf3.js';\nimport './leaf80.js';\n",
                _ => {}
            }
            std::fs::write(dir.join(format!("leaf{k}.js")), format!("import './main.js';\nimport './leaf{}.js';\nexport const l{k} = {k};\n", (k * 7) % 90)).unwrap();
        }
        std::fs::write(dir.join("main.js"), main).unwrap();
        let found = |threads: usize| {
            let graph = build(&dir, &["main.js".to_string()], &GraphOptions { threads, ..GraphOptions::default() });
            let edges = |m: &Module| m.edges.iter().map(|e| if let Edge::Module(t) = e { Some(t.index()) } else { None }).collect::<Vec<_>>();
            let modules: Vec<_> = graph.modules.iter().map(|m| (m.path.clone(), edges(m))).collect();
            let said: Vec<_> = graph.diagnostics.iter().map(|d| (d.message.clone(), d.pos)).collect();
            (modules, said)
        };
        let one = found(1);
        assert_eq!((one.0.len(), one.1.len()), (91, 3), "{:?}", one.1);
        for threads in [2, 3, 4, 8, 16] {
            for _ in 0..5 {
                assert!(found(threads) == one, "threads: {threads}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_imports_at_the_top_are_found_and_nothing_else() {
        let find = |text: &str| leading_imports(text).into_iter().map(|(name, _)| name).collect::<Vec<_>>().join(" ");
        assert_eq!(find("/* a */ import './a';\nimport b from \"b\"\nimport c, { d, default as e } from './c'; // x\nimport * as f from 'f'\nlet x; import './late';"), "./a b ./c f");
        assert_eq!(find("#!/usr/bin/env node\n'use strict';\nimport { 'any name' as x, from } from './a'; import from from './from';"), "./a ./from");
        assert_eq!(find("import './a'; import('./b'); import './c';"), "./a");
        assert_eq!(find("import './a'; import.meta.url; import './c';"), "./a");
        assert_eq!(find("import './a'; import data from './b.json' with { type: 'json' }; import './c';"), "./a");
        assert_eq!(find("import './a'; import data from './b.json'\nassert { type: 'json' };"), "./a");
        assert_eq!(find("import './\\u0061'; import './b';"), "");
        assert_eq!(find("import './a'; import { b"), "./a");
        assert_eq!(find("import './a'; import { b } from 'unclosed"), "./a");
        assert_eq!(find("var x = 1;"), "");
        assert_eq!(find("'use strict';\nvar a = require('a'), b = require(\"./b\");\nconst c = require('c')\nlet d = require('d').e, f = require('f');"), "a ./b c d");
        assert_eq!(find("var a = require('a'), b = 1, c = require('c');"), "a");
        assert_eq!(find("var a = require('./\\u0061'); var b = require('b');"), "");
        assert_eq!(find("var a = require(b), c = require('c');"), "");
        assert_eq!(leading_imports("import 'a'; var b = require('b');"), [("a", RequestKind::Static), ("b", RequestKind::Require)]);
        assert_eq!(find(""), "");
        assert_eq!(find("export { default as a } from './a';\nexport * from './b'\nimport './c'; export * as d from \"./d\"; export { 'any name' as e } from './e';"), "./a ./b ./c ./d ./e");
        assert_eq!(find("import './a'; export { b }; import './c';"), "./a");
        assert_eq!(find("import './a'; export { b }\n'./text'; import './c';"), "./a");
        assert_eq!(find("import './a'; export default './text';"), "./a");
        assert_eq!(find("import './a'; export const b = './text';"), "./a");
        assert_eq!(leading_imports(&"export * from './a';".repeat(LEADING + 5)).len(), LEADING);
    }

    /// Two big files, the second named at the top of the first, and what it takes when one of them has an error.
    #[test]
    fn a_long_file_and_what_it_imports_say_the_same_on_every_thread_count() {
        let dir = std::env::temp_dir().join(format!("rk-graph-long-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let long = |head: &str, tail: &str| format!("{head}\n{}{tail}\n", "/* text */ ;[1, 2, 3].length;\n".repeat(LONG_FILE / 20));
        std::fs::write(dir.join("small.js"), "export const small = 1;\n").unwrap();
        std::fs::write(dir.join("broken.js"), "let 1;\n").unwrap();
        let found = |threads: usize| {
            let graph = build(&dir, &["main.js".to_string()], &GraphOptions { threads, ..GraphOptions::default() });
            let modules: Vec<_> = graph.modules.iter().map(|m| (m.path.file_name().unwrap().to_owned(), m.edges.len())).collect();
            let said: Vec<_> = graph.diagnostics.iter().map(|d| (d.file.as_ref().map(|f| f.file_name().unwrap().to_owned()), d.message.clone(), d.pos)).collect();
            (modules, said)
        };
        let top = "import { small } from './small.js';\nimport './core.js';";
        // (the first file, the second, how many modules there are and how much is said)
        for (main, core, modules, said) in [
            (long(top, "small;"), long("import './small.js';", ""), 3, 0),
            // The files a broken file names are not in the program, so what is wrong with them is not said.
            (long("import './broken.js';\nimport './missing.js';", "let 2;"), String::new(), 0, 1),
            (long("import './broken.js';\nimport './missing.js';", ""), String::new(), 1, 2),
            (long(top, ""), long("import './broken.js';", "let 2;"), 2, 1),
        ] {
            std::fs::write(dir.join("main.js"), main).unwrap();
            std::fs::write(dir.join("core.js"), core).unwrap();
            let one = found(1);
            assert_eq!((one.0.len(), one.1.len()), (modules, said), "{one:?}");
            for threads in [2, 4, 8] {
                for _ in 0..10 {
                    assert_eq!(found(threads), one, "threads: {threads}");
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
