//! Putting the modules together: one output file with every module's code in one scope.
//!
//! This is scope hoisting. The modules of the bundle are laid out in execution order and
//! their top-level names share one scope, so an import becomes a direct reference to the
//! declaration it names and costs nothing at run time. That needs three things:
//!
//! 1. **Rewriting references.** The output is made from the original source text with span
//!    edits (rename an identifier, drop `export`, turn `ns.name` into the name itself, turn
//!    `require("x")` into a call of the bundled module), not printed from the tree. Formatting
//!    and comments inside statements survive, and every edit is small and local.
//! 2. **Naming.** Top-level names from different modules may collide, so each needed
//!    declaration gets a unique final name. A name is also kept clear of any variable in an
//!    inner scope that could capture a reference to it.
//! 3. **Wrapping what cannot be hoisted.** CommonJS modules (and JSON) run lazily inside a
//!    function, since `require` may be called at any time or never.
//!
//! Known limits for now: without `--splitting` there is one output chunk (dynamic `import()`
//! of a bundled ES module runs that module on first use but loads nothing), and CommonJS code
//! becomes strict when the output is an ES module.

mod joined;
mod lower;
mod lower_class;
mod lower_es5;
mod lower_es5_blocks;
mod lower_es5_class;
mod lower_es5_gen;
mod lower_es5_stmt;
mod assign_fields;
mod es5_helpers;
mod refresh;
mod registry;
mod runner;
mod scripts;
mod std_decorators;
mod universal;

use crate::fxhash::{FastMap as HashMap, FastSet as HashSet};
use crate::json::Json;
use std::fmt::Write as _;

use crate::ast::{Ast, List, NodeId, NodeKind, flags};
use crate::loader::Asset;
use crate::graph::{Diagnostic, Edge, Graph, Module, ModuleId, ModuleKind};
use crate::link::{Binding, Linked, resolve_export};
use crate::module::{ImportName, RequestKind};
use crate::semantic::{ScopeKind, Semantic, SymbolId, SymbolKind};
pub(crate) use crate::enums::number_text;
use crate::enums::EnumValue;
use crate::shake::{Shaken, Use};

/// A thing that needs a name in the output.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    /// A module-level declaration.
    Symbol(ModuleId, SymbolId),
    /// The value of `export default <expression>`.
    Default(ModuleId),
    /// The namespace object of an ES module.
    Namespace(ModuleId),
    /// The function that runs a CommonJS (or JSON) module and returns its `exports`.
    Require(ModuleId),
    /// A binding imported from outside the bundle.
    External(String, ExtName),
    /// A local alias for a root's export that is not a plain name.
    Export(ModuleId, String),
    /// The function that runs a lazily initialized ES module.
    Init(ModuleId),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ExtName {
    /// What `default` stands for; with `marked`, by the `__esModule` convention, and the whole of what `require` gives otherwise, as Node has it.
    Default { marked: bool },
    Named(String),
    Namespace { marked: bool },
}

/// What the default import of an external module is where it is loaded with `require` or read from a global.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Interop {
    /// Its `default` when it says `__esModule`, but the whole of it for a file that Node runs as an ES module.
    #[default]
    Auto,
    /// The whole of it.
    Default,
    /// Its `default` when it says `__esModule`.
    Compat,
}

/// Text to put in place of a span: literal text, or a name decided later.
#[derive(Clone, Debug)]
enum Piece {
    Text(String),
    Name(Key),
    /// `init_x(), ` when the module is initialized lazily, nothing otherwise.
    Init(ModuleId),
    /// Source text between two offsets, with the module's other edits applied inside it.
    Range(u32, u32),
    /// `import("./chunk.js")` for the chunk that holds a module loaded dynamically.
    DynamicChunk(ModuleId),
    /// The address of the file that was copied for a module, as a string: from the folder of the chunk it is written in.
    FileAddress(ModuleId),
    /// What an outside module is imported by, as a string: for a copied file the address of the copy (see `Bundler::outside`).
    Outside(String),
}

#[derive(Clone, Debug)]
struct Edit {
    start: u32,
    end: u32,
    pieces: Vec<Piece>,
    /// For a shorthand property `{ a }`: the written name. If the replacement is that same
    /// name the property stays shorthand, otherwise it becomes `a: replacement`.
    shorthand: Option<String>,
    /// Applied to the statement's own text but not inside a `Piece::Range`: a decorator is
    /// cut out of the class and read back into the `__decorate` call after it.
    transparent: bool,
}

/// How an output statement is written.
#[derive(Debug)]
enum Form {
    /// The statement text with edits applied.
    Plain,
    /// `export default <expression>` and anonymous declarations: `var name = <text>;`.
    DefaultValue(Key),
    /// An anonymous `export default function` keeps hoisting by receiving a name.
    DefaultFunction(Key),
    /// A class declaration whose name changed: `let New = class Old { ... };`, so that
    /// references to `Old` inside the class still work.
    Class { key: Key, original: String, decorated: bool },
}

/// What kind of statement it is, which matters when a module is initialized lazily and its
/// declarations turn into assignments.
#[derive(Debug)]
enum Shape {
    /// A function declaration, which stays hoisted at the top of the bundle.
    Function,
    /// `var`/`let`/`const`.
    Vars(Vec<Declarator>),
    /// An enum or namespace: `var N;` and an immediately called function that fills it in.
    Declared { symbol: SymbolId, needs_var: bool, alone: bool },
    Other,
}

#[derive(Debug)]
struct Declarator {
    target: (u32, u32),
    init: Option<(u32, u32)>,
    /// `{ a, b } = x` needs parentheses to be a statement.
    object_pattern: bool,
}

struct Stmt {
    start: u32,
    end: u32,
    edits: Vec<Edit>,
    form: Form,
    shape: Shape,
    /// Module-level symbols the statement declares.
    declares: Vec<SymbolId>,
    /// Statements that follow it: the `__decorate` calls of a decorated class.
    trailer: Vec<Piece>,
    /// Needs a `;` after it when the text does not end with one.
    terminate: bool,
    /// `const x = f();` kept for the call, with `x` unused: only `f();` is written (the initializer's span, and
    /// whether it needs parentheses to start a statement).
    drop_binding: Option<((u32, u32), bool)>,
    /// It is an expression.
    expression: bool,
    /// It is `const x = ...` or `let x = ...` of a value that is the same wherever it is made
    /// (`crate::minify::relocate::plain`).
    constant: bool,
}

struct EsmCode {
    stmts: Vec<Stmt>,
    /// The module uses top-level `await`, which a lazy init function cannot do.
    has_tla: bool,
    /// Every top-level declaration comes from a statement that can become an assignment.
    hoistable: bool,
    /// The statements as they were last written; kept, with the scan, by a build that watches.
    written: std::sync::Mutex<Option<WrittenModule>>,
}

/// The text of a module's statements as `emit_chunk` writes them, and what it stands on besides the scan it is kept with.
struct WrittenModule {
    text: String,
    /// Where each statement ends in the text.
    ends: Vec<u32>,
    /// Every name in the text that the bundle gives, as it was given.
    names: Vec<(Key, String)>,
    /// `Bundler::cuts` was made for text that is minified afterwards.
    minified: bool,
}

/// The names the text of `stmts` takes from the bundle; `None` when it holds something else that the bundle decides (a lazy module's
/// init call, the file of a chunk).
fn names_written(id: ModuleId, stmts: &[Stmt]) -> Option<HashSet<Key>> {
    fn pieces(list: &[Piece], found: &mut HashSet<Key>) -> bool {
        list.iter().all(|piece| match piece {
            Piece::Name(key) => {
                found.insert(key.clone());
                true
            }
            // The edits inside a range are the statement's own.
            Piece::Text(_) | Piece::Range(..) => true,
            Piece::Init(_) | Piece::DynamicChunk(_) | Piece::FileAddress(_) | Piece::Outside(_) => false,
        })
    }
    let mut found = HashSet::default();
    for stmt in stmts {
        match &stmt.form {
            Form::Plain => {}
            Form::DefaultValue(key) | Form::DefaultFunction(key) | Form::Class { key, .. } => {
                found.insert(key.clone());
            }
        }
        match &stmt.shape {
            Shape::Declared { symbol, needs_var: true, .. } => {
                found.insert(Key::Symbol(id, *symbol));
            }
            Shape::Declared { .. } | Shape::Function | Shape::Vars(_) | Shape::Other => {}
        }
        if !pieces(&stmt.trailer, &mut found) || !stmt.edits.iter().all(|e| pieces(&e.pieces, &mut found)) {
            return None;
        }
    }
    Some(found)
}

/// What one module contributes.
enum Code {
    /// Statements of an ES module, hoisted into the bundle scope.
    Esm(EsmCode),
    /// A CommonJS or JSON module: the whole file as a function body.
    /// An ES module of the table `--hmr` builds: its statements as the usual output has them; the imports and exports are written at the end.
    Registry(EsmCode, Option<refresh::RefreshText>),
    Wrapped {
        edits: Vec<Edit>,
        json: bool,
        /// The code uses `require` as a value (`factory(require)`, `require.cache`), so it gets a
        /// `require` function: the literal specifiers it uses, mapped to what they load.
        require_cases: Option<Vec<(String, Vec<Piece>)>>,
    },
}

enum Item {
    /// Emit the module's statements here.
    Run(ModuleId),
    /// Initialize a lazily wrapped ES module here.
    RunLazy(ModuleId),
    /// Execute a CommonJS module here, as an `import` of it would.
    RunCommonJs(ModuleId),
}

/// The shape of the output file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Format {
    /// An ES module: `import` for externals, `export` for the entry's exports.
    #[default]
    Esm,
    /// A CommonJS module: `require` for externals, `module.exports` for the exports.
    Cjs,
    /// An immediately called function, for a `<script>` tag. Externals are globals.
    Iife,
}

pub use scripts::Scripts;
pub use universal::Universal;

#[derive(Clone)]
pub struct Options {
    /// Split into several files: one per entry, one per module loaded with `import()`, and
    /// shared chunks for what several of those use. Needs the esm format.
    pub splitting: bool,
    /// `/* webpackChunkName: "name" */` in an `import()` names the file.
    pub chunk_comments: bool,
    /// What stands at the end of each entry's file.
    pub entry_footer: Option<String>,
    /// With `splitting` and `Format::Iife`: how the scripts find one another on the page.
    pub scripts: Option<Scripts>,
    pub format: Format,
    /// With `Format::Cjs`: the one file is written for other loaders too.
    pub universal: Option<Universal>,
    /// For `Iife`: an external module that `globals` does not name is read from a global with a name like its own.
    pub guess_globals: bool,
    /// Nobody reads what the entries export, so it is left out (but for an entry that is also loaded with `import()`).
    pub unread_entries: bool,
    /// A `default` import of CommonJS follows the `__esModule` convention everywhere, as `@rollup/plugin-commonjs` has it, and not Node's rules in a package of ES modules.
    pub marked_default: bool,
    pub interop: Interop,
    /// For `Iife`: the global variable the entry's exports are assigned to.
    pub global_name: Option<String>,
    /// For `Iife`: which global holds each external module, as `(specifier, global)`.
    pub globals: Vec<(String, String)>,
    /// Replace `__dirname` and `__filename` in CommonJS modules by the original file's
    /// directory and path. Otherwise they name the bundle itself, which suits code that finds
    /// files next to the bundle, and breaks code that looks for files next to its own source.
    pub original_paths: bool,
    /// Write style sheets and copied files (a server build leaves them to the build for the browser; their names and addresses are the same).
    pub emit_assets: bool,
    /// The program runs on a server that has the copied files beside it, and may open what `new URL("./data.txt", import.meta.url)` names.
    pub opens_files: bool,
    /// The output is for a browser (a page, the dev server): the shims that import Node's own modules (`require`, `__dirname`) are not written.
    pub browser: bool,
    /// Shorten names and remove whitespace in the finished files.
    pub minify: crate::minify::Options,
    /// Keep the scan of a module that has no imports from other modules of the bundle with the module (for a build that is run again
    /// while most files are the same: watching), so the next build does not walk it again.
    pub keep_scans: bool,
    /// With `hmr`: called with every module as soon as they are written, before the files of the build are finished (the source
    /// map is the longest part), so a page can be told of the change at once.
    pub on_modules: Option<std::sync::Arc<dyn Fn(&[std::sync::Arc<HmrModule>]) + Send + Sync>>,
    /// Write a source map for each output file.
    pub sourcemap: SourceMapMode,
    /// With `SourceMapMode::None`: write the files as with `Linked`, naming a map that is made when it is asked for (the development server).
    pub map_later: bool,
    /// Put the original files' text into the map, so it works without them.
    pub sources_content: bool,
    /// The directory the output goes to, which the map's `sources` are relative to.
    pub map_base: Option<std::path::PathBuf>,
    /// Where the map of the one output file goes, when nothing but that file needs it: it is written there while the code is minified, and the output
    /// has no map (`MapFile::keep` puts it in place). When it cannot be, the output has the map as ever.
    pub map_file: Option<std::sync::Arc<crate::mapfile::MapFile>>,
    /// Plugins change the files yet: names keep the marks of their hashes until `Output::fill_in_hashes` is called.
    pub hash_later: bool,
    /// The name of the one output file without splitting, which a linked map is named after.
    pub file_name: Option<String>,
    /// Serve mode: `import.meta.hot` is the page's hot API (`globalThis.__rathkit_hot`) instead of nothing.
    pub hot: bool,
    /// The modules one by one, as Vite's module runner takes them (see `runner.rs`). Goes with `hmr`.
    pub runner: bool,
    /// Serve mode with module replacement: the modules are a table of functions (see `registry.rs`), not one scope-hoisted program.
    pub hmr: bool,
    /// With `hmr`: components keep their state when their module is replaced (React Fast Refresh; the page needs the runtime).
    pub react_refresh: bool,
    /// File names for entries, by position, where the name is not the entry file's own (`foo` or `foo.js`).
    pub entry_names: Vec<Option<String>>,
    /// Module federation: `import()` of a remote or a shared package asks the runtime.
    pub federation: Option<std::sync::Arc<crate::federation::Federation>>,
    /// Text put before and after the code of every script file and every style sheet file.
    pub banner_js: Option<String>,
    pub footer_js: Option<String>,
    pub banner_css: Option<String>,
    pub footer_css: Option<String>,
    /// Remove every `console.*(...)` call, and every `debugger` statement.
    /// How files are named: `[name]` and `[hash]` (a hash of what is in the file and in the files it loads) filled in. Entries and the
    /// other chunks have a template each; none means the names the build chooses (`name`, and `name-hash` or `chunk-hash` for the rest).
    pub entry_template: Option<String>,
    pub chunk_template: Option<String>,
    /// The template of the chunks an entry starts with, when they have one of their own (webpack's `output.filename` is also theirs).
    pub first_template: Option<String>,
    /// How style sheets are named, in the same way (`[extname]` is `.css`); none: after their script.
    pub css_template: Option<String>,
    /// The template of the sheets of chunks that are loaded later, when they have one of their own.
    pub css_later_template: Option<String>,
    /// Asked for that template, with the sheet's name (`home.css`), when the config has a function for it.
    pub css_namer: Option<CssNamer>,
    /// An `import()` of a chunk with style sheets loads them first (there is no page here whose links would).
    pub load_sheets: bool,
    /// Whether style sheets are minified, when that is not as the scripts are (Vite's `build.cssMinify`).
    pub css_minify: Option<bool>,
    /// All the styles are in one sheet, `style.css`, which no script loads (Vite's `build.cssCodeSplit: false`).
    pub one_sheet: bool,
    /// The templates name whole files, with the extension (as a Rollup or Vite config writes them).
    pub whole_names: bool,
    /// Asked for the template of each chunk before the two above (a config may have functions for them).
    pub namer: Option<Namer>,
    /// What `[name]` stands for in the names of entries, by position, where it is not the entry file's own; may have folders (`pages/home`).
    pub entry_bases: Vec<Option<String>>,
    /// The extension of each kind of output file, by the one it would have: `(".js", ".mjs")`.
    pub out_extensions: Vec<(String, String)>,
    /// What becomes of the legal comments (`/*! ... */`, `@license`, `@preserve`) of the modules when the output is minified.
    pub legal_comments: crate::legal::LegalComments,
    /// Every comment counts as one of those.
    pub all_comments: bool,
    /// What the finished text of scripts is not to hold.
    pub escape: crate::escape::Escape,
    /// The engines that the minifier may write newer syntax for, when they are not `target` (which also rewrites what the sources have).
    pub minify_target: Option<crate::target::Target>,
    /// The browsers of the style sheets, when they are others than those of `target` (`build.cssTarget` of Vite).
    pub css_target: Option<crate::target::Target>,
    /// The version of JavaScript the output may use; newer syntax is rewritten (or refused).
    pub target: crate::target::Target,
    /// For `Cjs`: how an entry's exports are written. `Auto` makes an entry whose only export is `default` the `module.exports` itself.
    pub cjs_exports: CjsExports,
    /// Library output with one file for each module, written in the folders the sources are in (`--preserve-modules`). Every module of the
    /// graph is an entry of the build (the first `preserve_entries` are the ones that were asked for); needs `outdir`.
    pub preserve_modules: bool,
    /// The folder the output tree starts at: the source file `root/a/b.ts` is written as `a/b.js`. Default: the folder the sources share.
    pub preserve_root: Option<std::path::PathBuf>,
    pub preserve_entries: usize,
    /// Of such output: a file imports the style sheet of its module (`--css-imports`).
    pub css_imports: bool,
    /// Of such output: `Counter.vue` becomes `Counter.js`, not `Counter.vue.js`, where that is free (`--module-names=short`).
    pub short_files: bool,
    /// Named groups that decide which chunk a module goes to (webpack's `splitChunks.cacheGroups`): see `ModuleGroups`.
    pub module_groups: ModuleGroups,
}

/// Which modules a group may take, by how they are reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GroupChunks {
    /// Modules an entry reaches without a dynamic `import()` on the way.
    Initial,
    /// Modules only a dynamic `import()` reaches.
    #[default]
    Async,
    All,
}

/// A named set of modules that is made one chunk (with a `name`) or one chunk for each set of roots that need the modules (without).
/// Only the modules `ModuleGroups::matches` lists can be in it; a root (an entry, or a module `import()` loads) is never moved out of its own chunk.
#[derive(Clone, Debug)]
pub struct ChunkGroup {
    /// What messages call the group, and the stem of the file of an unnamed group.
    pub key: String,
    /// The stem of the one file the group makes.
    pub name: Option<String>,
    pub chunks: GroupChunks,
    /// Of the groups that match one module the highest wins; with the same priority, the first.
    pub priority: i64,
    /// The roots that must reach a module (of the kinds `chunks` allows) for the group to take it.
    pub min_chunks: usize,
    /// The least total text size of the modules of the group (of one chunk, for an unnamed group).
    pub min_size: usize,
    /// Ignore `min_size` and `min_chunks`.
    pub enforce: bool,
}

/// The input of the chunk layout besides entries and dynamic imports: groups, and for each module (by path) the groups it matches.
/// webpack's cache groups fill it in; `output.manualChunks` could, with named groups that `enforce`.
#[derive(Clone, Debug, Default)]
pub struct ModuleGroups {
    pub groups: Vec<ChunkGroup>,
    pub matches: HashMap<std::path::PathBuf, Vec<usize>>,
    /// The groups are those of a Vite config: they take copied files, and a module that `import()` loads when something else has it too
    /// (its own file then only hands out what it exports).
    pub take_all: bool,
    /// A group takes what its modules use of others too: a file then does not load the one that loads it.
    pub with_imports: bool,
    /// The only entry may go in the file of what it loads at once, which other files then import from: it may export more than it says.
    pub takes_entry: bool,
}

/// How an entry written as CommonJS hands out its exports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CjsExports {
    /// An `exports` object with a getter for every name (`default` included), and `__esModule`.
    #[default]
    Named,
    /// As `Named`, except that an entry whose only export is `default` is `module.exports = value`, which `require()` returns
    /// as it is (what a package written as CommonJS by hand does).
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SourceMapMode {
    #[default]
    None,
    /// A `.map` file next to each output file, which the output points to.
    Linked,
    /// The map inside the output file, as a data URL.
    Inline,
    /// A `.map` file the output does not point to.
    External,
}

impl Default for Options {
    fn default() -> Self {
        Options { all_comments: false, escape: Default::default(), minify_target: None, css_target: None, first_template: None, css_later_template: None, splitting: false, scripts: None, entry_footer: None, chunk_comments: false, format: Format::Esm, universal: None, guess_globals: false, marked_default: false, interop: Interop::Auto, unread_entries: false, global_name: None, globals: Vec::new(), original_paths: false, emit_assets: true, opens_files: false, browser: false, minify: crate::minify::Options::default(), keep_scans: false, on_modules: None, sourcemap: SourceMapMode::None, map_later: false, sources_content: true, map_base: None, map_file: None, hash_later: false, file_name: None, hot: false, hmr: false, runner: false, react_refresh: false, entry_names: Vec::new(), federation: None, banner_js: None, footer_js: None, banner_css: None, footer_css: None, entry_template: None, chunk_template: None, css_template: None, css_namer: None, load_sheets: false, css_minify: None, one_sheet: false, whole_names: false, namer: None, entry_bases: Vec::new(), out_extensions: Vec::new(), legal_comments: crate::legal::LegalComments::default(), target: crate::target::Target::ESNEXT, cjs_exports: CjsExports::Named, preserve_modules: false, preserve_root: None, preserve_entries: 0, css_imports: false, short_files: false, module_groups: ModuleGroups::default() }
    }
}

/// The bundler `$b` with what it borrows borrowed again, once `$between` has run: everything else is moved over.
macro_rules! borrow_again {
    ($b:expr, $graph:expr, $linked:expr, $shaken:expr, $between:block) => {
        borrow_again!(@fields $b, $graph, $linked, $shaken, $between,
        param_consts, top_consts, copied, cjs_cuts, used_once, keys, key_refs, code, ns_entries, open_stars, pending_ns, helpers, errors,
        alias_values, original_paths, browser, hot, registry, react_refresh, registry_externals, tla_possible, tla_wrap,
        runner, out_extensions, target, legacy, cjs_exports, preserve, preserve_root, preserve_entries, jsx_tags, sheet_files, apart, joined,
        emitting, required, temps, temp_count, entry_names, federation, ready_calls, hashed, entry_bases, sheets_of, sheets_made, opens_files, format, global_name, globals, universal, unread_entries, marked_default, interop, wrapped, splitting, scripts, script_links,
        module_groups, plan, single_name, single_given, mapping, lines, marks, tags, cuts, nesting, only_living, keep_scans, scan_salt, reach,
        written_digest, journal, scans_to_keep
        )
    };
    (@fields $b:expr, $graph:expr, $linked:expr, $shaken:expr, $between:block, $($field:ident),*) => {{
        let Bundler { graph: _, linked: _, shaken: _, $($field),* } = $b;
        $between
        Bundler { graph: $graph, linked: $linked, shaken: $shaken, $($field),* }
    }};
}

/// What the chunks are finished from.
enum Emitted {
    /// The text of each chunk with its layout for the minifier, and what the chunks are made of.
    Text { raws: Vec<(String, crate::minify::Layout)>, chunk_infos: Vec<ChunkInfo>, settings: crate::minify::Options },
    /// Nothing is left to do (the modules of the development server).
    Done(Output),
    /// The modules one by one, for Vite's module runner.
    Modules(Vec<RunnerModule>),
}

/// A file of output.
#[derive(Clone)]
pub struct OutputFile {
    pub name: String,
    pub code: String,
    /// The source map (JSON), when asked for and not inline.
    pub map: Option<String>,
    /// For a copied file: its bytes (and `code` is empty).
    pub data: Option<Vec<u8>>,
    /// For a copied file: where it was copied from.
    pub original: Option<String>,
    /// The name plugins know a style sheet by: that of its file without the folder and the hash.
    pub title: Option<String>,
}

/// The finished bundle.
pub use registry::{HmrModule, hot_module};
pub use runner::{RunnerModule, answer as answer_runner, runner_modules};

pub struct Output {
    /// Every file, entries first.
    pub files: Vec<OutputFile>,
    /// What each script chunk is made of, in the order of `files`.
    pub chunks: Vec<ChunkInfo>,
    /// With `Options::hmr`: every module as a hot update sends it.
    pub hmr: Option<Vec<std::sync::Arc<HmrModule>>>,
}

impl Output {
    /// Puts the hashes in the names of the files, and in every text that has such a name. The hash of a file is one of its text and of the texts of
    /// all the files it loads, directly or through others, so a name changes when anything that runs with the file does. (The style sheet of
    /// a script is named with it, and is part of what is hashed.)
    pub fn fill_in_hashes(&mut self) {
        let (files, infos) = (&mut self.files, &mut self.chunks);
        let count = infos.len();
        if !infos.iter().any(|info| marks_in(&info.file).next().is_some()) {
            return;
        }
        let mut texts: Vec<Vec<&str>> = vec![Vec::new(); count];
        for file in files.iter().filter(|f| f.data.is_none()) {
            if let Some(c) = marks_in(&file.name).next().map(|(_, c)| c).filter(|&c| c < count) {
                texts[c].push(&file.code);
            }
        }
        // The text of each with the marks left out, and the files whose marks are in it, in the order they are met.
        let (mut own, mut loads): (Vec<u64>, Vec<Vec<usize>>) = (Vec::with_capacity(count), Vec::with_capacity(count));
        for (c, texts) in texts.iter().enumerate() {
            let (mut hash, mut list) = (0xcbf29ce484222325, Vec::new());
            for text in texts {
                let mut from = 0;
                for (place, other) in marks_in(text) {
                    hash = hash_text(hash, &text[from..place.start]);
                    from = place.end;
                    if other != c && other < count && !list.contains(&other) {
                        list.push(other);
                    }
                }
                hash = hash_text(hash, &text[from..]);
            }
            own.push(hash);
            loads.push(list);
        }
        // `text` with the hash of its chunk in the place of each mark.
        let filled = |text: &str, hashes: &[u64]| -> Option<String> {
            let mut places = marks_in(text).filter(|(_, c)| *c < hashes.len()).peekable();
            places.peek()?;
            let mut out = String::with_capacity(text.len());
            let mut from = 0;
            for (place, c) in places {
                out.push_str(&text[from..place.start]);
                out.push_str(&digits(hashes[c], place.len()));
                from = place.end;
            }
            out.push_str(&text[from..]);
            Some(out)
        };
        let mut hashes: Vec<u64> = Vec::with_capacity(count);
        let mut used: HashSet<String> = HashSet::default();
        for c in 0..count {
            let (mut seen, mut list) = (vec![false; count], vec![c]);
            seen[c] = true;
            let mut next = 0;
            let mut hash = 0u64;
            while let Some(&at) = list.get(next) {
                next += 1;
                hash = hash_text(hash ^ own[at], "");
                for &other in &loads[at] {
                    if !std::mem::replace(&mut seen[other], true) {
                        list.push(other);
                    }
                }
            }
            hashes.push(hash);
            // Two files of the same text are two files.
            while let Some(name) = filled(&infos[c].file, &hashes) {
                if used.insert(name) {
                    break;
                }
                hashes[c] = hash_text(hashes[c], "again");
            }
        }
        let fill = |text: &mut String| {
            if let Some(out) = filled(text, &hashes) {
                *text = out;
            }
        };
        for file in files {
            fill(&mut file.name);
            if file.data.is_none() {
                fill(&mut file.code);
            }
            file.map.as_mut().map(fill);
        }
        for info in infos {
            fill(&mut info.file);
            fill(&mut info.name);
            info.imports.iter_mut().chain(&mut info.dynamic_imports).chain(&mut info.css).chain(&mut info.assets).for_each(fill);
        }
    }

    /// The text of the main file: the only one without splitting, otherwise the first entry's.
    pub fn code(&self) -> &str {
        self.files.first().map_or("", |f| &f.code)
    }

    /// The same, for who needs nothing else.
    pub fn into_code(self) -> String {
        self.files.into_iter().next().map(|f| f.code).unwrap_or_default()
    }
}

/// What a script chunk is made of, as plugins ask to know it.
#[derive(Clone, Debug, Default)]
pub struct ChunkInfo {
    pub file: String,
    pub name: String,
    pub is_entry: bool,
    pub is_dynamic_entry: bool,
    /// The entry module the chunk stands for.
    pub facade_module: Option<String>,
    /// The modules in the chunk: path and size of the original text.
    pub modules: Vec<(String, usize)>,
    /// Those of `modules` that were shaken out entirely (Rollup's `chunk.modules` leaves them out).
    pub shaken_out: Vec<String>,
    /// Chunks and external modules the chunk imports when it loads.
    pub imports: Vec<String>,
    /// Chunks and external modules it may import later.
    pub dynamic_imports: Vec<String>,
    pub exports: Vec<String>,
    /// The style sheet file with the rules of the chunk's modules.
    pub css: Option<String>,
    /// The copied files its modules (scripts and style sheets) point to.
    pub assets: Vec<String>,
}

/// The template for the name of a chunk's file, asked with what is known of the chunk (its file name is not final yet).
pub type Namer = std::sync::Arc<dyn Fn(&ChunkInfo) -> Result<Option<String>, String> + Send + Sync>;

/// The same for the file of a style sheet, by its name.
pub type CssNamer = std::sync::Arc<dyn Fn(&str) -> Result<Option<String>, String> + Send + Sync>;

/// Whether a name made by a template is one of a file in the output folder, or in a folder under it.
fn stays_inside(name: &str) -> bool {
    !name.contains(['\\', '\0']) && name.split('/').all(|part| !matches!(part, "" | "." | "..")) && !name.split('/').next().is_some_and(|first| first.contains(':'))
}

/// The name of a module's file without its extension, as part of the name of an output file.
fn file_stem(graph: &Graph, id: ModuleId) -> String {
    let name = graph.module(id).path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "chunk".to_string());
    name.chars().map(|c| if c.is_control() || "\"#$%&*+,:;<=>?[]^`{|}\\/".contains(c) { '_' } else { c }).collect()
}

/// The digits of a hash in a file name. A build that answers for esbuild has capitals (`RATHKIT_HASHES`): what is built on esbuild tells its names by them.
fn hash_digits() -> &'static [u8; 36] {
    static CAPITALS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *CAPITALS.get_or_init(|| std::env::var_os("RATHKIT_HASHES").is_some_and(|v| v == "capitals")) { b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ" } else { b"0123456789abcdefghijklmnopqrstuvwxyz" }
}

/// `length` letters and digits for a hash.
fn digits(mut hash: u64, length: usize) -> String {
    let mut text = String::new();
    let mut left = hash;
    for i in 0..length {
        if i > 0 && i % 8 == 0 {
            hash = (hash ^ i as u64).wrapping_mul(0x100000001b3).rotate_left(23);
            left = hash;
        }
        text.push(hash_digits()[(left % 36) as usize] as char);
        left /= 36;
    }
    text
}

/// What stands for the hash of chunk `c` in the names and texts of files until it is known: as long as the hash, and not something a program says.
/// (No shorter than the number of the chunk needs, and at least six letters; so is the hash then.)
fn mark_of(c: usize, length: usize) -> String {
    let mut number = Vec::new();
    let mut left = c;
    while left > 0 || number.len() < 2 || number.len() + 2 * MARK.len() < length {
        number.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[left % 36]);
        left /= 36;
    }
    number.reverse();
    format!("{MARK}{}{MARK_END}", String::from_utf8(number).expect("letters and digits"))
}
/// A file name for people to read while its hash is not known.
pub fn without_marks(name: &str) -> String {
    match marks_in(name).next() {
        Some((place, _)) => format!("{}[hash]{}", &name[..place.start], &name[place.end..]),
        None => name.to_string(),
    }
}

const MARK: &str = "!~";
const MARK_END: &str = "~!";

/// The marks in `text`: where each is, and its chunk.
fn marks_in(text: &str) -> impl Iterator<Item = (std::ops::Range<usize>, usize)> + '_ {
    let bytes = text.as_bytes();
    text.match_indices(MARK).filter_map(move |(at, _)| {
        let from = at + MARK.len();
        let digits = bytes[from..].iter().take(33).take_while(|b| b.is_ascii_digit() || b.is_ascii_lowercase()).count();
        if digits < 2 || !bytes[from + digits..].starts_with(MARK_END.as_bytes()) {
            return None;
        }
        let number = bytes[from..from + digits].iter().try_fold(0usize, |n, b| n.checked_mul(36)?.checked_add(if b.is_ascii_digit() { b - b'0' } else { b - b'a' + 10 } as usize))?;
        Some((at..from + digits + MARK_END.len(), number))
    })
}

/// `hash` with `text` added to it, eight bytes at a time. The same on every machine.
fn hash_text(mut hash: u64, text: &str) -> u64 {
    let mut add = |word: u64| hash = (hash.rotate_left(5) ^ word).wrapping_mul(0x517cc1b727220a95);
    let words = text.as_bytes().chunks_exact(8);
    let mut last = [0u8; 8];
    last[..words.remainder().len()].copy_from_slice(words.remainder());
    let end = u64::from_le_bytes(last);
    words.for_each(|word| add(u64::from_le_bytes(word.try_into().expect("eight bytes"))));
    add(end);
    add(text.len() as u64);
    hash ^= hash >> 32;
    hash = hash.wrapping_mul(0x9e3779b97f4a7c15);
    hash ^ (hash >> 29)
}

/// Builds the bundle for `graph`, keeping what `shaken` says to keep.
pub fn bundle(graph: &Graph, linked: &Linked, shaken: &Shaken, options: &Options) -> Result<Output, Vec<Diagnostic>> {
    let mut b = prepare(graph, linked, shaken, options);
    let result = b.emit(options).and_then(|emitted| b.finish(emitted, options));
    b.give_scans_back();
    result
}

/// The least source text, in bytes, of a program whose syntax trees `bundle_once` drops early: those of a small one are not worth a thread.
/// (`RATHKIT_DROP_TREES=always` drops those of every program, for checking small ones.)
const TREES_WORTH_DROPPING: usize = 1 << 20;

/// The least source text, in bytes, of a module whose tree goes in a watching build too, where a later build may have to make it again.
pub(crate) const TREE_WORTH_DROPPING: usize = 128 << 10;

/// As `bundle`, for a graph that no other build is made from: the syntax trees of a big program are dropped once the text of the chunks is made.
/// The minifier makes its own, which came on top of them: a third of the memory of a big build.
/// So is the text of the modules, when no source map needs it.
pub fn bundle_once(graph: &mut Graph, linked: &Linked, shaken: &Shaken, options: &Options) -> Result<Output, Vec<Diagnostic>> {
    let bytes: usize = graph.modules.iter().map(|m| m.source.len()).sum();
    let kept = options.keep_scans || graph.keeps_modules;
    let always = std::env::var_os("RATHKIT_DROP_TREES").is_some_and(|v| v == "always");
    if !options.minify.any() || bytes < TREES_WORTH_DROPPING && !always {
        return bundle(graph, linked, shaken, options);
    }
    let mut b = prepare(graph, linked, shaken, options);
    let emitted = b.emit(options)?;
    // Taken apart, the bundler borrows the graph no more; the compiler sees to it that nothing in it still points into a tree.
    let mut b = borrow_again!(b, graph, linked, shaken, {
        let mut trees = Vec::with_capacity(graph.modules.len());
        for module in &mut graph.modules {
            if kept {
                // What asks for it in a later build has it made again.
                let Module { parsed: Some(tree), source, legal, record, .. } = module else { continue };
                if source.len() < TREE_WORTH_DROPPING && !always {
                    continue;
                }
                let Some(mut parsed) = tree.release(source, record) else { continue };
                *legal = std::mem::take(&mut parsed.legal);
                trees.push(parsed);
                continue;
            }
            if let Some(mut parsed) = module.parsed.take().and_then(|tree| tree.into_parsed()) {
                module.legal = std::mem::take(&mut parsed.legal);
                trees.push(parsed);
                if options.sourcemap == SourceMapMode::None {
                    // The text of the chunks holds all that is written of it but the legal comments.
                    let kept = module.legal.iter().map(|&(_, end)| end as usize).max().unwrap_or(0);
                    module.cut_off = module.source.len() - kept;
                    let source = std::sync::Arc::make_mut(&mut module.source);
                    source.truncate(kept);
                    source.shrink_to_fit();
                }
            }
        }
        std::thread::spawn(move || drop(trees));
    });
    let result = b.finish(emitted, options);
    b.give_scans_back();
    result
}

/// A bundler with what the analyses of the whole program found.
fn prepare<'a>(graph: &'a Graph, linked: &'a Linked, shaken: &'a Shaken, options: &Options) -> Bundler<'a> {
    let mut b = Bundler::new(graph, linked, shaken);
    if options.minify.any() {
        let on = |name: &str| std::env::var_os(name).is_none_or(|v| v != "off");
        // (Other scripts of the page may use and change what the top level of a script declares.)
        let whole = options.minify.syntax && !graph.modules.iter().any(|m| m.record.script) && !options.preserve_modules && !options.hmr && options.federation.is_none();
        let tops = whole && on("RATHKIT_TOPCONST");
        let one_file = graph.entries.len() == 1 && !options.splitting;
        let cjs = whole && options.format == Format::Esm && on("RATHKIT_CJS_SHAKE");
        let timing = std::env::var_os("RATHKIT_TIMING").is_some();
        let timed = |name: &str, started: std::time::Instant| {
            if timing {
                eprintln!("  {name}: {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
            }
        };
        let param_consts = || {
            let started = std::time::Instant::now();
            let found = crate::paramconst::analyze(graph, linked, shaken);
            timed("constant parameters", started);
            found
        };
        let top_consts = || {
            let started = std::time::Instant::now();
            let found = crate::topconst::analyze(graph, linked, shaken, one_file);
            timed("top-level constants", started);
            found
        };
        let cjs_cuts = || {
            let started = std::time::Instant::now();
            let found = crate::cjs_exports::plan(graph, &|id| shaken.modules[id.index()].included);
            timed("unused CommonJS exports", started);
            found
        };
        let once = || {
            let started = std::time::Instant::now();
            let forced = std::env::var_os("RATHKIT_NEST_BYTES").is_some();
            let big = |m: &&Module| m.kind != ModuleKind::Esm && (forced || m.source.len() >= NEST_BYTES) && shaken.modules[m.id.index()].included;
            let found: Vec<&Module> = graph.modules.iter().filter(big).collect();
            let of = |i: usize| {
                let find = || std::sync::Arc::new(used_once(found[i]));
                (found[i].id, if graph.keeps_modules { found[i].memo.used_once.get_or_init(find).clone() } else { find() })
            };
            // In a rebuild they are known.
            let known = graph.keeps_modules && found.iter().all(|m| m.memo.used_once.get().is_some());
            let found = if known { (0..found.len()).map(of).collect() } else { crate::par::map(found.len(), of).into_iter().collect() };
            timed("functions used once", started);
            found
        };
        // For a source map: where the lines of each module begin. The minifier, beside which the rest of the map is made ready, has use for every
        // thread; the analyses have not.
        let lines = || -> crate::fxhash::FastMap<u32, std::sync::Arc<crate::sourcemap::Lines>> {
            let started = std::time::Instant::now();
            let of: Vec<&Module> = graph.modules.iter().filter(|m| shaken.modules[m.id.index()].included).collect();
            let found = crate::par::map(of.len(), |i| (of[i].id.index() as u32, std::sync::Arc::new(crate::sourcemap::Lines::new(&of[i].source))));
            timed("lines of the sources", started);
            found.into_iter().collect()
        };
        // Each reads the whole program and none what another found.
        let bytes: usize = graph.modules.iter().map(|m| m.source.len()).sum();
        let (params, tops, cjs, once) = if bytes >= SCAN_PARALLEL_BYTES && crate::par::workers() > 1 {
            // Two of them ask for all that these modules export. Listed by the first to ask, the other would wait for each.
            let exposed: Vec<ModuleId> = graph.modules.iter().zip(crate::paramconst::exposed_modules(graph)).filter(|(_, exposed)| *exposed).map(|(m, _)| m.id).collect();
            crate::par::map(exposed.len(), |i| linked.exports(graph, exposed[i]).len());
            let analyses = || crate::par::join(|| crate::par::join(param_consts, once), || crate::par::join(|| tops.then(top_consts), || cjs.then(cjs_cuts)));
            let mapping = !matches!(options.sourcemap, SourceMapMode::None);
            let ((params, once), (tops, cjs)) = if mapping {
                let (found, lines) = crate::par::join(analyses, lines);
                b.lines = std::sync::Arc::new(lines);
                found
            } else {
                analyses()
            };
            (params, tops, cjs, once)
        } else {
            (param_consts(), tops.then(top_consts), cjs.then(cjs_cuts), once())
        };
        b.param_consts = std::sync::Arc::new(params);
        b.used_once = std::sync::Arc::new(once);
        if let Some(found) = tops {
            b.top_consts = std::sync::Arc::new(found);
        }
        if let Some(found) = cjs {
            b.cjs_cuts = std::sync::Arc::new(found);
        }
    }
    b
}

/// One output file: the modules that live in it, and the roots whose exports it carries.
struct Chunk {
    file: String,
    modules: Vec<ModuleId>,
    roots: Vec<ModuleId>,
    /// What `[name]` stands for in a name template: the entry's own or given name, a lazy chunk's module, or `chunk`.
    base: String,
    /// Named by the build (an entry the command line or a plugin gave a file name): templates leave it be.
    given: bool,
    is_entry: bool,
    /// The `ModuleGroups` group the chunk was made for.
    group: Option<usize>,
}

/// The short names in order: `a` to `z`, `A` to `Z`, `$`, `_`, then those of two characters and more.
fn short_name(mut i: usize) -> String {
    const FIRST: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ$_";
    let mut name = Vec::new();
    loop {
        name.push(FIRST[i % FIRST.len()]);
        match (i / FIRST.len()).checked_sub(1) {
            Some(rest) => i = rest,
            None => break,
        }
    }
    String::from_utf8(name).expect("letters")
}

/// How chunks refer to one another.
struct ChunkLinks {
    /// For each chunk, the names it imports from each other chunk.
    imports: Vec<std::collections::BTreeMap<usize, Vec<Key>>>,
    /// For each chunk, the names other chunks import from it.
    exports: Vec<Vec<Key>>,
    /// For each chunk, the externals it refers to.
    externals: Vec<Vec<Key>>,
    /// For each chunk, the chunks that must run before it, in order.
    deps: Vec<Vec<usize>>,
    /// The name each of `exports` goes by between the files, where that is not its own (see `short_names`).
    short: HashMap<Key, String>,
}

#[derive(Default)]
struct ChunkPlan {
    chunks: Vec<Chunk>,
    /// The chunk each module is in.
    of_module: Vec<Option<usize>>,
    /// The chunk that carries each root's exports.
    root_chunk: HashMap<ModuleId, usize>,
}

#[derive(Default, Clone, Copy)]
struct Helpers {
    esm: bool,
    decorate: bool,
    std_decorators: bool,
    metadata: bool,
    to_default: bool,
    to_ns: bool,
    require_shim: bool,
    path_shim: bool,
    /// `__spreadValues`, `__spreadProps` and `__objRest`: object spread and rest written for an older target.
    spread: bool,
    /// `__publicField`, `__privateGet` and the others: class fields and private members written for an older target.
    class_private: bool,
    async_fn: bool,
    for_await: bool,
    async_gen: bool,
    /// `__ck`, `__tpl`, `__arr`: object literals, tagged templates and iterables written for an es5 target.
    es5_object: bool,
    es5_template: bool,
    es5_array: bool,
    es5_iter: bool,
    es5_generator: bool,
    es5_class: bool,
    /// `__scriptUrl`: `import.meta.url` in a script that is no ES module.
    script_url: bool,
}

impl Helpers {
    /// Every helper `other` needs, this one needs too.
    fn or(&mut self, other: &Helpers) {
        macro_rules! merge {
            ($($field:ident),*) => { $(self.$field |= other.$field;)* };
        }
        merge!(esm, decorate, std_decorators, metadata, to_default, to_ns, require_shim, path_shim, spread, class_private, async_fn, for_await, async_gen, es5_object, es5_template, es5_array, es5_iter, es5_generator, es5_class, script_url);
    }
}

/// How many scans were taken from the module they were kept with instead of being made again, over the life of the process (for tests).
pub static REUSED_SCANS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many builds took the names of the last one (see `Bundler::allocate_names`); for tests.
pub static REUSED_NAMES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The same for the text of modules (`EsmCode::written`).
pub static REUSED_TEXTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// What the scan of a module that was kept with it (`Memo::scan`) holds: the scan's result, what must be true for it to stand, and what
/// the scan did to the bundler besides (the keys it registered, in order, and the helpers it asked for).
struct ScanMemo {
    salt: u64,
    code: Code,
    journal: Vec<(Key, Option<ModuleId>)>,
    helpers: Helpers,
}

#[derive(Clone, Debug, Default)]
struct SheetFile {
    /// The sheet of its module.
    own: Option<String>,
    /// The sheets to import where this file would be: it is a sheet's, and nothing reads a name from it.
    stands_for: Option<Vec<String>>,
    /// It is not written.
    dropped: bool,
}

struct Bundler<'a> {
    graph: &'a Graph,
    linked: &'a Linked,
    shaken: &'a Shaken,
    /// Parameters that have one value at every call (`paramconst`), written in place of their reads when the output is minified.
    param_consts: std::sync::Arc<crate::paramconst::ParamConsts>,
    /// Top-level constants written as their values where they are read (`topconst`).
    top_consts: std::sync::Arc<crate::topconst::TopConsts>,
    /// Statements of CommonJS modules that write exports nothing reads (`cjs_exports`), cut from the text.
    cjs_cuts: std::sync::Arc<crate::cjs_exports::Cuts>,
    /// The files that are copied for their imports, by path (see `graph::Copies`).
    copied: std::sync::Arc<std::collections::BTreeMap<String, Asset>>,
    /// Per CommonJS module that may be cut, the functions that are used once (see `tell_body`).
    used_once: std::sync::Arc<HashMap<ModuleId, std::sync::Arc<Vec<UsedOnce>>>>,
    /// Keys in the order first seen, with the modules whose code refers to each.
    keys: Vec<Key>,
    key_refs: crate::fxhash::FastMap<Key, Vec<Option<ModuleId>>>,
    code: HashMap<ModuleId, Code>,
    ns_entries: HashMap<ModuleId, Vec<(String, Vec<Piece>)>>,
    /// Of the modules with a namespace object, and of the roots: what they have an `export *` of whose names only the running program knows, with
    /// the text for its namespace.
    open_stars: HashMap<ModuleId, Vec<(crate::link::OpenStar, Vec<Piece>)>>,
    pending_ns: Vec<ModuleId>,
    helpers: Helpers,
    errors: Vec<Diagnostic>,
    /// Entry exports whose value is an expression: `var alias = expr;` after everything ran.
    alias_values: Vec<(ModuleId, Key, Vec<Piece>)>,
    original_paths: bool,
    browser: bool,
    hot: bool,
    registry: bool,
    /// As `registry`, written for Vite's module runner (see `runner.rs`).
    runner: bool,
    react_refresh: bool,
    registry_externals: Vec<String>,
    /// The target lacks top-level await and the output can hold the whole program in an async function (one chunk, nothing exported).
    tla_possible: bool,
    /// Some module does use top-level await, so the program is wrapped.
    tla_wrap: bool,
    out_extensions: Vec<(String, String)>,
    /// `--target`: syntax newer than this is rewritten.
    target: crate::target::Target,
    /// The target lacks some syntax of es2015 (arrow functions, `let`, classes, ...), so the helpers and templates written into the
    /// output use only es5.
    legacy: bool,
    cjs_exports: CjsExports,
    preserve: bool,
    preserve_root: Option<std::path::PathBuf>,
    preserve_entries: usize,
    /// What elements that stay as JSX name: a component's name begins with a capital.
    jsx_tags: std::sync::Arc<std::sync::Mutex<HashSet<Key>>>,
    /// With `--css-imports`, for each file what it has to do with style sheets.
    sheet_files: Vec<SheetFile>,
    /// The CommonJS and JSON modules that `import()` loads into a chunk of their own (see `find_apart`).
    apart: HashSet<ModuleId>,
    /// What webpack's comments ask of the modules that `import()` loads.
    joined: joined::Joined,
    /// The chunk being written, which a relative `import()` is written from.
    emitting: usize,
    /// The ES modules that something asks for with `require`: what it gets says `__esModule`, as with the other bundlers and with Node.
    required: HashSet<ModuleId>,
    /// The temporaries rewritten code uses, each declared once at the top of the chunk of the module that uses it.
    temps: Vec<(ModuleId, String)>,
    temp_count: u32,
    /// Names of files have marks in them that hashes take the place of.
    hashed: bool,
    entry_names: Vec<Option<String>>,
    entry_bases: Vec<Option<String>>,
    /// With `load_sheets`: the sheets each chunk needs, and the files of sheets and assets, which are made before the scripts.
    sheets_of: Vec<Vec<String>>,
    sheets_made: Option<Vec<OutputFile>>,
    opens_files: bool,
    federation: Option<std::sync::Arc<crate::federation::Federation>>,
    /// Module federation: chunks whose code reads shared packages and remotes wait for the runtime to have loaded them
    /// before they run, and what they call to do it.
    ready_calls: HashMap<usize, Vec<Piece>>,
    format: Format,
    global_name: Option<String>,
    globals: Vec<(String, String)>,
    universal: Option<Universal>,
    unread_entries: bool,
    marked_default: bool,
    interop: Interop,
    /// ES modules that run when first loaded, not at startup.
    wrapped: HashSet<ModuleId>,
    splitting: bool,
    /// The files are plain scripts: CommonJS (`format`), put into functions when they are finished.
    scripts: Option<Scripts>,
    /// For those: the files each one needs, and whether it has an `await` at the top.
    script_links: Vec<(Vec<usize>, bool)>,
    module_groups: ModuleGroups,
    plan: ChunkPlan,
    /// Whether output text is tagged with where it came from (see `mark_copy`).
    single_name: String,
    /// The name of the one file was given (`--outfile`, a webpack config): name templates do not apply to it.
    single_given: bool,
    mapping: bool,
    /// The sources the tags in the text refer to.
    marks: Marks,
    /// Where the lines of the modules begin, by module number, for those that was found out about early.
    lines: std::sync::Arc<crate::fxhash::FastMap<u32, std::sync::Arc<crate::sourcemap::Lines>>>,
    /// The characters of the tags: no text of the program has them.
    tags: Tags,
    /// Per module, the comments written output leaves out, as `(start, end, what stands in their place)`, in order; see `comment_cuts`.
    cuts: Vec<std::sync::Arc<Vec<(u32, u32, &'static str)>>>,
    /// The output is minified, so the bodies of big CommonJS modules may be cut for the minifier (see `nest_plan`).
    nesting: bool,
    /// Of a condition with a known value, only the part that runs is written: in output that is read as it is.
    only_living: bool,
    /// Scans of modules that are kept from one build to the next are kept with them (`Options::keep_scans`).
    keep_scans: bool,
    /// What goes into every scan's validity that is the same for all modules of the build.
    scan_salt: u64,
    /// For every module a number that changes when anything it reaches does (`Graph::reach_hashes`); empty unless scans are kept.
    reach: Vec<u64>,
    /// For every module a number for what is written as constants in it (parameters, trailing arguments, top-level constants); empty unless scans are kept.
    written_digest: Vec<u64>,
    /// The keys registered since the scan of a module began, in order, when it is being recorded.
    journal: Option<Vec<(Key, Option<ModuleId>)>>,
    /// Scans to hand back to their modules when the bundler is done: the module, and what the scan stands on.
    scans_to_keep: Vec<(ModuleId, u64, Vec<(Key, Option<ModuleId>)>, Helpers)>,
}

impl Bundler<'_> {
    /// The code is only read once it is made, so what was kept (or just made) goes back to the module for the next build.
    fn give_scans_back(&mut self) {
        for (id, salt, journal, helpers) in self.scans_to_keep.drain(..) {
            if let Some(code) = self.code.remove(&id) {
                *self.graph.module(id).memo.scan.lock().unwrap() = Some(Box::new(ScanMemo { salt, code, journal, helpers }));
            }
        }
    }
}

/// A stretch of a chunk's text, `start..end`, that `mark` accounts for.
#[derive(Clone, Copy, Debug)]
struct Span {
    start: u32,
    end: u32,
    mark: usize,
    replacement: bool,
}

const NONE: u32 = u32::MAX;

/// What the segments of a map need to say about a source.
enum SourceText<'m> {
    None,
    Module(ModuleId),
    Given(Option<&'m str>),
}

/// Where the body of a CommonJS module is cut: the source offsets of the text kept before it, the boundaries between its pieces (the
/// first is where the body starts and the last where it ends), and the text kept after it.
pub struct Nest {
    prefix: (u32, u32),
    cuts: Vec<u32>,
    suffix: (u32, u32),
    /// For each part between two cuts, whether it is one statement (and the white space and comments before it).
    lone: Vec<bool>,
    /// The big functions among its statements that are cut too, in order. Each starts and ends at one of `cuts`.
    inner: Vec<InnerNest>,
}

/// A function whose body is cut: like `Nest`, with the number of its parameters.
struct InnerNest {
    prefix: (u32, u32),
    cuts: Vec<u32>,
    suffix: (u32, u32),
    lone: Vec<bool>,
    params: usize,
}

/// A function that one name reads: where it stands, its name, and the place of that name.
pub struct UsedOnce {
    start: u32,
    end: u32,
    name: String,
    used: u32,
}

/// The least size of a CommonJS module whose body is cut.
const NEST_BYTES: usize = 128 * 1024;

/// The functions of a module that are declared once and read once.
fn used_once(module: &Module) -> Vec<UsedOnce> {
    use crate::semantic::symbol_flags::{DYNAMIC, EXPORTED};
    let Some(parsed) = module.parsed.as_ref() else { return Vec::new() };
    let (ast, sem) = (&parsed.ast, &parsed.semantic);
    if crate::shake::has_direct_eval(sem) {
        return Vec::new();
    }
    // The functions, and every name that is the one use of something, in one pass: most of those are of other things, and are passed over below.
    let found = crate::par::gather(ast.node_count(), 1 << 15, |range| {
        let once = |n: NodeId| {
            let (name, declares) = match ast[n].kind {
                NodeKind::Function { name: Some(name), .. } => (name, true),
                NodeKind::Ident(_) => (n, false),
                _ => return None,
            };
            let sym = sem.symbol_of(name)?;
            let symbol = sem.symbol(sym);
            (symbol.reads == 1 && symbol.writes == 0 && symbol.flags & (DYNAMIC | EXPORTED) == 0).then_some((sym, n, declares))
        };
        crate::ast::Ast::numbered(range).filter_map(once).collect()
    });
    let functions: Vec<(crate::semantic::SymbolId, NodeId)> = found.iter().filter(|(_, _, declares)| *declares).map(|&(sym, n, _)| (sym, n)).collect();
    let mut at: HashMap<crate::semantic::SymbolId, Option<usize>> = HashMap::default();
    for (k, (sym, _)) in functions.iter().enumerate() {
        // Of two functions with one name the last counts: neither may move.
        at.entry(*sym).and_modify(|e| *e = None).or_insert(Some(k));
    }
    if at.is_empty() {
        return Vec::new();
    }
    let uses: Vec<(usize, u32)> = found.iter().filter(|(_, _, declares)| !declares).filter_map(|&(sym, n, _)| Some(((*at.get(&sym)?)?, ast[n].span.start))).collect();
    let one = |(k, used): (usize, u32)| {
        let (sym, n) = functions[k];
        UsedOnce { start: ast[n].span.start, end: ast[n].span.end, name: ast.atom(sem.symbol(sym).name).to_string(), used }
    };
    uses.into_iter().map(one).collect()
}

/// A statement in a body that is cut: the number of the cut that ends it, its module, and the source it is written from.
struct BodyStatement {
    cut: usize,
    module: ModuleId,
    from: u32,
    to: u32,
}

/// What is made about the sources of a chunk while its text is minified: their JSON-escaped texts for the
/// map, and where their lines begin. Both are by module number.
#[derive(Default)]
struct SourcePrep<'a> {
    escaped: crate::fxhash::FastMap<u32, String>,
    lines: crate::fxhash::FastMap<u32, std::sync::Arc<crate::sourcemap::Lines>>,
    /// The maps that came with the modules (`//# sourceMappingURL=`), for those that have one.
    inputs: crate::fxhash::FastMap<u32, Option<std::sync::Arc<crate::sourcemap::Input>>>,
    /// The first part of the map with the texts of the sources, which are most of a map, when it was written beside the minifier. The map has the
    /// sources in that order.
    written: Option<Ahead<'a>>,
    /// The path the map shows for each module.
    shown: crate::fxhash::FastMap<u32, String>,
}

/// The first part of a map, written before its positions are traced: the sources are the modules of the chunk in the order they come.
struct Ahead<'a> {
    /// The sources in it, as `Traced::sources` says it.
    keys: Vec<(u32, u32)>,
    builder: crate::sourcemap::Builder<'a>,
    /// `None`: it is in the file of `Options::map_file`.
    json: Option<String>,
}

/// The first index at or after `from` of the byte that the tag characters (U+E000..U+E003, in UTF-8 EE 80 80..83) begin with, or the end.
/// Most text has none of them for a long way, so eight bytes are looked at in one step.
fn next_tag_byte(bytes: &[u8], mut from: usize) -> usize {
    while let Some(word) = bytes.get(from..from + 8) {
        let word = u64::from_le_bytes(word.try_into().expect("eight bytes")) ^ 0xEEEE_EEEE_EEEE_EEEE;
        let zero = word.wrapping_sub(0x0101_0101_0101_0101) & !word & 0x8080_8080_8080_8080;
        if zero != 0 {
            return from + (zero.trailing_zeros() / 8) as usize;
        }
        from += 8;
    }
    bytes[from..].iter().position(|&b| b == 0xEE).map_or(bytes.len(), |i| from + i)
}

/// The four characters that tag what came from where while a text is put together, for a source map: `U+E000` to `U+E003`, or the same place in one
/// of the next blocks of 64 private characters when a program has those itself (icon fonts and tables of encodings do). In UTF-8 they are `EE`, this
/// byte and `80` to `83`. A copy is `copy`, a number, `NUMBER_END`, the text and `CLOSE`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Tags(u8);

impl Default for Tags {
    fn default() -> Tags {
        Tags(0x80)
    }
}

/// The last byte of each tag.
const TAG_COPY: u8 = 0x80;
const TAG_REPLACEMENT: u8 = 0x81;
const TAG_CLOSE: u8 = 0x82;
const TAG_NUMBER_END: u8 = 0x83;

/// Whether `c` can be a part of a name, a keyword or a number.
pub(crate) fn in_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '\\') || (!c.is_ascii() && c.is_alphanumeric())
}

impl Tags {
    /// Tags that none of `texts` has. `None` when every block has one of its characters in use.
    fn not_in<'t>(texts: impl Iterator<Item = &'t str>) -> Option<Tags> {
        let mut used = 0u64;
        for text in texts {
            let bytes = text.as_bytes();
            let mut i = next_tag_byte(bytes, 0);
            while i < bytes.len() {
                if let Some(&[block, 0x80..=0x83]) = bytes.get(i + 1..i + 3) {
                    used |= 1 << (block & 0x3f);
                }
                i = next_tag_byte(bytes, i + 1);
            }
        }
        (used != u64::MAX).then(|| Tags(0x80 | used.trailing_ones() as u8))
    }

    fn char(self, tag: u8) -> char {
        char::from_u32(0xE000 | u32::from(self.0 & 0x3f) << 6 | u32::from(tag & 0x3f)).expect("a private character")
    }

    /// The tag that stands at `i`.
    fn at(self, bytes: &[u8], i: usize) -> Option<u8> {
        match bytes.get(i..i + 3) {
            Some(&[0xEE, block, tag @ 0x80..=0x83]) if block == self.0 => Some(tag),
            _ => None,
        }
    }

    /// The first character of `text` that is no tag.
    fn first(self, text: &str) -> Option<char> {
        let bytes = text.as_bytes();
        let mut i = 0;
        while let Some(tag) = self.at(bytes, i) {
            i += 3;
            if tag == TAG_COPY || tag == TAG_REPLACEMENT {
                i += bytes[i..].iter().take_while(|b| b.is_ascii_digit()).count() + 3;
            }
        }
        text[i..].chars().next()
    }

    /// The last character of `text` that is no tag.
    fn last(self, text: &str) -> Option<char> {
        let bytes = text.as_bytes();
        let mut end = text.len();
        while let Some(tag) = end.checked_sub(3).and_then(|i| self.at(bytes, i)) {
            end -= 3;
            if tag == TAG_NUMBER_END {
                end -= bytes[..end].iter().rev().take_while(|b| b.is_ascii_digit()).count() + 3;
            }
        }
        text[..end].chars().next_back()
    }

    /// Whether the last word of `before` and the first of `after` would be one word, as in `return"a"===NODE_ENV?x:y` where `x` is what stays.
    fn would_join(self, before: &str, after: &str) -> bool {
        self.first(after).is_some_and(in_word) && self.last(before).is_some_and(in_word)
    }

    fn is_in(self, text: &str) -> bool {
        let bytes = text.as_bytes();
        let mut i = next_tag_byte(bytes, 0);
        while i < bytes.len() {
            if self.at(bytes, i).is_some() {
                return true;
            }
            i = next_tag_byte(bytes, i + 1);
        }
        false
    }

    /// `text` without its tags.
    fn strip(self, text: &str) -> std::borrow::Cow<'_, str> {
        if !self.is_in(text) {
            return std::borrow::Cow::Borrowed(text);
        }
        let [copy, replacement, close, number_end] = [TAG_COPY, TAG_REPLACEMENT, TAG_CLOSE, TAG_NUMBER_END].map(|tag| self.char(tag));
        let mut out = String::with_capacity(text.len());
        let mut in_number = false;
        for c in text.chars() {
            if c == copy || c == replacement {
                in_number = true;
            } else if c == number_end {
                in_number = false;
            } else if c != close && !in_number {
                out.push(c);
            }
        }
        std::borrow::Cow::Owned(out)
    }
}

#[cfg(test)]
mod tag_tests {
    use super::*;

    #[test]
    fn words_are_seen_through_tags() {
        let tags = Tags::default();
        let [copy, close, end] = [TAG_COPY, TAG_CLOSE, TAG_NUMBER_END].map(|tag| tags.char(tag));
        for (before, after, joins) in [("return", "x", true), ("return", "(x", false), ("a ", "x", false), ("", "x", false), ("1", "in", true), ("é", "é", true), ("a", "", false)] {
            assert_eq!(tags.would_join(before, after), joins, "{before:?} {after:?}");
            assert_eq!(tags.would_join(&format!("{copy}12{end}{before}{close}{copy}7{end}"), &format!("{close}{copy}305{end}{after}{close}")), joins, "{before:?} {after:?} with tags");
        }
    }

    #[test]
    fn tag_characters_are_found_wherever_they_stand() {
        for gap in 0..20 {
            for (c, tag) in [('\u{E000}', true), ('\u{E003}', true), ('\u{E004}', false), ('\u{D7FF}', false), ('\u{EE80}', false), ('î', false), ('\u{F000}', false)] {
                let text = format!("{}{c}{}", "x".repeat(gap), "é".repeat(gap % 5));
                assert_eq!(Tags::default().is_in(&text), tag, "{text:?}");
                assert_eq!(Tags::default().is_in(&format!("{}{text}", '\u{E010}')), tag, "after a near miss: {text:?}");
                assert_eq!(Tags::not_in([text.as_str()].into_iter()), Some(Tags(if tag { 0x81 } else { 0x80 })), "{text:?}");
            }
        }
    }

    #[test]
    fn tags_are_characters_that_no_text_has() {
        let all: String = ('\u{E000}'..='\u{EFFF}').collect();
        assert_eq!(Tags::not_in([all.as_str()].into_iter()), None);
        let but_one = all.replace(['\u{EFC0}', '\u{EFC1}', '\u{EFC2}', '\u{EFC3}'], "");
        let tags = Tags::not_in(["x", but_one.as_str()].into_iter()).expect("the last block");
        assert_eq!(tags.char(TAG_COPY), '\u{EFC0}');
        let text = format!("{but_one}{}12{}a{}", tags.char(TAG_COPY), tags.char(TAG_NUMBER_END), tags.char(TAG_CLOSE));
        assert_eq!(tags.strip(&text), format!("{but_one}a"));
        assert_eq!(tags.strip(&but_one), but_one);
    }
}

/// The path a map shows for a module: from the folder the map is in, when that is known.
fn shown_path(module: &Module, options: &Options) -> String {
    match &options.map_base {
        Some(base) => crate::sourcemap::relative(base, &module.path),
        None => module.path.display().to_string(),
    }
}

/// The segments of one range of anchors with the sources and names they used.
#[derive(Default)]
struct Traced<'m> {
    segments: crate::sourcemap::Stretch,
    /// (module, slot in that module's own input map or `u32::MAX` for the module itself, whose path is known without tracing)
    keys: crate::fxhash::FastMap<(u32, u32), u32>,
    sources: Vec<((u32, u32), String, SourceText<'m>)>,
    name_keys: crate::fxhash::FastMap<&'m str, u32>,
    names: Vec<&'m str>,
    /// The replacement that wrote the first segment that one wrote, or `NONE`.
    first_replacement: u32,
    /// And the last such segment.
    last_replacement: u32,
}

/// What is handed from each range of a map to the next.
struct Numbering<'m, 'p> {
    escaped: &'p mut crate::fxhash::FastMap<u32, String>,
    shown: &'p crate::fxhash::FastMap<u32, String>,
    builder: crate::sourcemap::Builder<'m>,
    /// Where each source sits in the map.
    source_index: crate::fxhash::FastMap<(u32, u32), u32>,
    last_replacement: u32,
    /// Where the segments so far leave off.
    encoder: crate::sourcemap::Encoder,
}

/// What the segments of one range are written with: where the range before leaves off, and where its own sources and names sit in the map.
struct Start {
    encoder: crate::sourcemap::Encoder,
    sources: Vec<u32>,
    names: Vec<u32>,
}

/// The name each key is written as.
type Names = crate::fxhash::FastMap<Key, String>;

/// The names of a build and everything `allocate_names` made them from, kept with the graph for the next build.
struct KeptNames {
    /// What each module of the bundle uses. The same `Arc` is the same module, not read again since.
    used: Vec<(ModuleId, std::sync::Arc<crate::graph::ModuleNames>)>,
    /// The modules with a direct `eval`.
    evals: Vec<ModuleId>,
    entries: Vec<ModuleId>,
    keys: Vec<Key>,
    refs: crate::fxhash::FastMap<Key, Vec<Option<ModuleId>>>,
    /// The name each of `keys` would have if nothing else had it.
    bases: Vec<String>,
    names: std::sync::Arc<Names>,
}

/// A piece of output text that came from a module: a copy of source text from `start`, or a
/// replacement for the text between `start` and `end`.
#[derive(Clone, Copy, Debug)]
struct Mark {
    module: ModuleId,
    start: u32,
    end: u32,
}

/// Statements written side by side: the text of each part, and where in it each statement ends (after its line break).
struct Rendered {
    parts: Vec<(String, Vec<usize>)>,
    /// The part and the statement in it that come next.
    part: usize,
    next: usize,
}

impl Rendered {
    /// Appends the next `count` statements to `out`, with a cut after each.
    fn write(&mut self, mut count: usize, out: &mut String, cuts: &mut Vec<usize>) {
        while count > 0 {
            let (text, ends) = &self.parts[self.part];
            let last = (self.next + count).min(ends.len());
            let from = if self.next == 0 { 0 } else { ends[self.next - 1] };
            let base = out.len();
            out.push_str(&text[from..ends[last - 1]]);
            cuts.extend(ends[self.next..last].iter().map(|&end| base + end - from));
            count -= last - self.next;
            self.next = last;
            if last == ends.len() {
                (self.part, self.next) = (self.part + 1, 0);
            }
        }
    }
}

/// The least source in bytes that one thread takes of the statements of a chunk to write (`RATHKIT_RENDER_BYTES`: another, for checking small programs).
fn render_bytes() -> usize {
    static BYTES: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *BYTES.get_or_init(|| std::env::var("RATHKIT_RENDER_BYTES").ok().and_then(|v| v.parse().ok()).unwrap_or(16 << 10).max(1))
}

/// The marks of a build, by number. Modules are written side by side and each has many marks, so a thread takes a block of numbers at a time and
/// keeps its marks in a lane of its own: with one counter and shared lists, most of the time a mark took was waiting for other threads.
struct Marks {
    next: std::sync::atomic::AtomicUsize,
    lanes: Vec<Lane>,
}

/// The blocks a thread has taken: the first number of each, and its marks. (With more threads than lanes, some share one.) Lanes do not share a
/// cache line.
#[derive(Default)]
#[repr(align(128))]
struct Lane(std::sync::Mutex<Vec<(usize, Vec<Mark>)>>);

/// How many numbers a thread takes at a time.
const MARK_BLOCK: usize = 64;

impl Default for Marks {
    fn default() -> Marks {
        Marks { next: std::sync::atomic::AtomicUsize::new(0), lanes: (0..32).map(|_| Lane::default()).collect() }
    }
}

impl Marks {
    fn add(&self, mark: Mark) -> usize {
        static THREADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        thread_local! {
            static LANE: usize = THREADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let mut blocks = self.lanes[LANE.with(|lane| *lane) % self.lanes.len()].0.lock().expect("marks");
        if let Some((first, marks)) = blocks.last_mut().filter(|(_, marks)| marks.len() < MARK_BLOCK) {
            marks.push(mark);
            return *first + marks.len() - 1;
        }
        let first = self.next.fetch_add(MARK_BLOCK, std::sync::atomic::Ordering::Relaxed);
        let mut marks = Vec::with_capacity(MARK_BLOCK);
        marks.push(mark);
        blocks.push((first, marks));
        first
    }

    fn get(&self, number: usize) -> Mark {
        let first = number - number % MARK_BLOCK;
        let find = |lane: &Lane| lane.0.lock().expect("marks").iter().rev().find(|(at, _)| *at == first).map(|(_, marks)| marks[number - first]);
        self.lanes.iter().find_map(find).expect("a mark that was made")
    }

    /// All the marks, by number; the next ones are numbered from the start again. A number that a thread took and did not use has the mark before it
    /// in its block: no text has that number, and who asks which modules have marks hears of none that has not.
    fn take(&self) -> Vec<Mark> {
        let count = self.next.swap(0, std::sync::atomic::Ordering::Relaxed);
        let mut blocks: Vec<(usize, Vec<Mark>)> = self.lanes.iter().flat_map(|lane| std::mem::take(&mut *lane.0.lock().expect("marks"))).collect();
        blocks.sort_unstable_by_key(|(first, _)| *first);
        let mut all = Vec::with_capacity(count);
        for (_, marks) in blocks {
            all.extend_from_slice(&marks);
            all.extend(std::iter::repeat_n(marks[marks.len() - 1], MARK_BLOCK - marks.len()));
        }
        all
    }
}

/// The least source in bytes from which the modules are scanned side by side: the threads run since the files were read (measured on the benchmark
/// workloads).
const SCAN_PARALLEL_BYTES: usize = 48 * 1024;

/// `RATHKIT_SCAN_BYTES`: another `BIG_LIST` (for checking small programs).
fn scan_split_bytes() -> Option<usize> {
    static BYTES: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *BYTES.get_or_init(|| std::env::var("RATHKIT_SCAN_BYTES").ok().and_then(|v| v.parse().ok()))
}

/// A statement of an ES module that stays, what it declares, and of a declaration of several the declarators that stay.
type Live = (NodeId, Vec<SymbolId>, Option<Vec<NodeId>>);

/// The size in bytes from which the statements of one list are scanned side by side (`Scanner::walk_in_stretches`).
const BIG_LIST: usize = 32 * 1024;

impl<'a> Bundler<'a> {
    fn new(graph: &'a Graph, linked: &'a Linked, shaken: &'a Shaken) -> Bundler<'a> {
        Bundler {
            copied: copies_of(graph, shaken),
            graph,
            linked,
            shaken,
            param_consts: Default::default(),
            top_consts: Default::default(),
            cjs_cuts: Default::default(),
            used_once: Default::default(),
            keys: Vec::new(),
            key_refs: Default::default(),
            code: HashMap::default(),
            ns_entries: HashMap::default(),
            open_stars: HashMap::default(),
            pending_ns: Vec::new(),
            helpers: Helpers::default(),
            errors: Vec::new(),
            alias_values: Vec::new(),
            original_paths: false,
            browser: false,
            hot: false,
            registry: false,
            runner: false,
            react_refresh: false,
            registry_externals: Vec::new(),
            tla_possible: false,
            tla_wrap: false,
            out_extensions: Vec::new(),
            target: crate::target::Target::ESNEXT,
            legacy: false,
            cjs_exports: CjsExports::Named,
            preserve: false,
            preserve_root: None,
            preserve_entries: 0,
            jsx_tags: Default::default(),
            sheet_files: Vec::new(),
            apart: HashSet::default(),
            joined: Default::default(),
            emitting: 0,
            required: required_modules(graph),
            temps: Vec::new(),
            temp_count: 0,
            entry_names: Vec::new(),
            entry_bases: Vec::new(),
            sheets_of: Vec::new(),
            sheets_made: None,
            opens_files: false,
            hashed: false,
            federation: None,
            ready_calls: HashMap::default(),
            format: Format::Esm,
            global_name: None,
            globals: Vec::new(),
            universal: None,
            unread_entries: false,
            marked_default: false,
            interop: Interop::Auto,
            wrapped: HashSet::default(),
            splitting: false,
            scripts: None,
            script_links: Vec::new(),
            module_groups: ModuleGroups::default(),
            plan: ChunkPlan::default(),
            single_name: "bundle.js".to_string(),
            single_given: false,
            mapping: false,
            marks: Marks::default(),
            lines: Default::default(),
            tags: Tags::default(),
            cuts: Vec::new(),
            nesting: false,
            only_living: false,
            keep_scans: false,
            scan_salt: 0,
            reach: Vec::new(),
            written_digest: Vec::new(),
            journal: None,
            scans_to_keep: Vec::new(),
                }
    }

    /// What the chunk being written imports an outside module by, as a string.
    fn outside(&self, spec: &str) -> String {
        match self.copied.get(spec) {
            Some(copy) => json_string(&address_from(&self.plan.chunks[self.emitting].file, &copy.url, &copy.name)),
            None if self.graph.outside_files.has(std::path::Path::new(spec)) => {
                let address = relative_specifier(&self.plan.chunks[self.emitting].file, &self.graph.outside_files.from_output(std::path::Path::new(spec)));
                json_string(address.strip_prefix("./").filter(|rest| rest.starts_with("../")).unwrap_or(&address))
            }
            None => json_string(spec),
        }
    }

    fn included(&self, id: ModuleId) -> bool {
        self.shaken.modules[id.index()].included
    }

    /// Makes the text of the chunks.
    fn emit(&mut self, options: &Options) -> Result<Emitted, Vec<Diagnostic>> {
        self.original_paths = options.original_paths;
        self.browser = options.browser;
        self.entry_names = options.entry_names.clone();
        self.entry_bases = options.entry_bases.clone();
        self.opens_files = options.opens_files;
        self.hot = options.hot;
        self.registry = options.hmr;
        self.runner = options.runner;
        self.react_refresh = options.hmr && options.react_refresh;
        self.out_extensions = options.out_extensions.clone();
        self.target = options.target;
        self.legacy = options.target.lacks_es2015();
        self.cjs_exports = options.cjs_exports;
        self.preserve = options.preserve_modules && !options.hmr;
        self.preserve_root = options.preserve_root.clone();
        self.preserve_entries = options.preserve_entries;
        self.federation = options.federation.clone();
        self.scripts = (options.format == Format::Iife && options.splitting && !options.preserve_modules && !options.hmr).then(|| options.scripts.clone().unwrap_or_else(|| Scripts { name: "rkpChunks".into(), base: None, apart: false, around: None }));
        self.format = if self.scripts.is_some() { Format::Cjs } else { options.format };
        self.splitting = (self.preserve || options.splitting) && self.format != Format::Iife && !options.hmr;
        self.global_name = options.global_name.clone();
        self.module_groups = options.module_groups.clone();
        self.globals = options.globals.clone();
        self.universal = options.universal;
        self.unread_entries = options.unread_entries;
        self.marked_default = options.marked_default;
        self.interop = options.interop;
        let graph = self.graph;
        self.mapping = options.sourcemap != SourceMapMode::None;
        if let Some(name) = &options.file_name {
            self.single_name = name.clone();
            self.single_given = true;
        }
        // Minifying takes the comments out itself; this is for text that is written as it was read.
        // The development server's output is not read for its layout, and each cut is one more mark in its source map.
        let layout = !options.hmr && !options.hot;
        let written_as_read = !options.minify.any();
        self.only_living = written_as_read && layout;
        if self.mapping {
            // Names and strings are looked at as they are read too: `"\ue000"` may be written as that character.
            let read = graph.modules.iter().flat_map(|m| [Some(m.source.as_str()), m.path.to_str(), m.parsed.as_ref().map(|p| p.ast.all_names())]).flatten();
            match Tags::not_in(read.chain(graph.defines.texts())) {
                Some(tags) => self.tags = tags,
                None => self.errors.push(Diagnostic {
                    severity: crate::graph::Severity::Error,
                    message: "a source map cannot be made: the program has characters from every block of U+E000 to U+EFFF, and one has to be free to keep track of what came from where. Build without a source map".to_string(),
                    file: None,
                    pos: None,
                }),
            }
        }
        self.tla_possible = !self.target.supports(crate::target::Feature::TopLevelAwait) && self.target.supports(crate::target::Feature::Generator) && !self.splitting && !options.hmr && (self.format == Format::Esm || (self.format == Format::Iife && self.global_name.is_none()));
        // Scan every module that will be emitted, collecting edits and the names they need.
        let included: Vec<ModuleId> = graph.modules.iter().filter(|m| self.included(m.id)).map(|m| m.id).collect();
        self.apart = self.find_apart();
        self.keep_scans = options.keep_scans && self.federation.is_none() && !self.registry;
        if self.keep_scans {
            self.scan_salt = self.compute_scan_salt();
            let shaken = self.shaken;
            self.written_digest = self.compute_written_digest();
            self.reach = self.graph.reach_hashes(|id, h| {
                use std::hash::Hash;
                shaken.modules[id.index()].included.hash(h);
                shaken.enums.module_digest(id.index()).hash(h);
            });
            crate::minify::next_build();
        }
        let before_scan = std::time::Instant::now();
        let n_scanned = included.len();
        let scan_bytes: usize = included.iter().map(|&id| self.graph.module(id).source.len()).sum();
        // Scanning copies no text, so what `copy` will leave out is worked out beside it, when there is enough of it to pay for a thread.
        // Of a module that is not in the output nothing is written.
        let mut written = vec![false; graph.modules.len()];
        included.iter().for_each(|id| written[id.index()] = true);
        let beside = written_as_read && crate::par::worth_it(graph.modules.len(), uncut_bytes(graph, layout, &written));
        // A program one module of which cannot be written alone is not tried again in the next build of a server.
        static NUMBERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if self.registry && !self.mapping && !NUMBERED.load(std::sync::atomic::Ordering::Relaxed) && !graph.modules.iter().any(|m| self.included(m.id) && m.parsed.as_ref().is_some_and(|p| p.waits)) {
            if written_as_read {
                self.cuts = written_cuts(graph, layout, self.target, &written);
            }
            if let Some(done) = self.run_registry_by_module(&included, options) {
                return done.map(Emitted::Done);
            }
            NUMBERED.store(self.keep_scans, std::sync::atomic::Ordering::Relaxed);
        }
        let target = self.target;
        // Where scans are kept, those of the last build are not work: only the first build, and one after a change to many files, has enough for threads.
        let (new, new_bytes) = if self.keep_scans {
            let new = included.iter().map(|&id| graph.module(id)).filter(|m| m.memo.scan.lock().unwrap().is_none());
            new.fold((0, 0), |(n, bytes), m| (n + 1, bytes + m.source.len()))
        } else {
            (included.len(), scan_bytes)
        };
        let scan = || {
            if self.federation.is_none() && new_bytes >= SCAN_PARALLEL_BYTES && crate::par::worth_it(new, new_bytes) {
                self.scan_in_parallel(&included);
            } else {
                for id in included {
                    self.scan(id);
                }
            }
        };
        let cuts = || if written_as_read { written_cuts(graph, layout, target, &written) } else { Vec::new() };
        self.cuts = if beside { crate::par::join(scan, cuts).1 } else { (scan(), cuts()).1 };
        if std::env::var_os("RATHKIT_TIMING").is_some() {
            eprintln!("  scan: {:.1} ms ({} modules, {} KB){}", before_scan.elapsed().as_secs_f64() * 1000.0, n_scanned, scan_bytes / 1024, crate::par::memory_note());
        }
        if self.registry {
            return if self.runner { Ok(Emitted::Modules(self.run_runner(options))) } else { self.run_registry(options).map(Emitted::Done) };
        }
        // What each root (an entry, or with splitting a module loaded by `import()`) exports.
        if options.chunk_comments && self.splitting && !self.preserve {
            self.joined = self.find_joined();
            self.register_eager();
        }
        let roots = self.roots();
        let root_exports = self.root_exports(&roots);
        if !self.target.supports(crate::target::Feature::TopLevelAwait) {
            let modules_with_tla: Vec<&Module> = graph.modules.iter().filter(|m| self.included(m.id) && matches!(self.code.get(&m.id), Some(Code::Esm(code)) if code.has_tla)).collect();
            if let Some(first) = modules_with_tla.first() {
                let target = self.target.name();
                let reason = if !self.tla_possible {
                    Some("the output is split, or is not an ES module or an IIFE without a global name")
                } else if root_exports.iter().any(|(_, list)| !list.is_empty()) {
                    Some("an entry exports something, and an export cannot wait for the await")
                } else {
                    None
                };
                match reason {
                    Some(reason) => self.errors.push(Diagnostic {
                        severity: crate::graph::Severity::Error,
                        message: format!("top-level await is not available in the target {target} (it came with es2022), and it can only be rewritten when the program is one file with nothing exported: {reason}"),
                        file: Some(first.path.clone()),
                        pos: None,
                    }),
                    None => {
                        self.tla_wrap = true;
                        if self.lowers_async_functions() {
                            self.helpers.async_fn = true;
                        }
                    }
                }
            }
        }
        // Namespace objects bring in the names of everything they expose.
        while let Some(id) = self.pending_ns.pop() {
            let linked = self.linked;
            let entries = linked.exports(graph, id).iter().map(|(name, binding)| (name.clone(), self.binding_pieces(Some(id), binding))).collect();
            self.ns_entries.insert(id, entries);
            self.note_open_stars(id);
        }
        if !self.errors.is_empty() {
            return Err(std::mem::take(&mut self.errors));
        }
        if self.format == Format::Iife || self.scripts.is_some() {
            let missing: Vec<String> = self
                .keys
                .iter()
                .filter_map(|k| match k {
                    Key::External(spec, _) if !self.globals.iter().any(|(s, _)| s == spec) => Some(spec.clone()),
                    _ => None,
                })
                .collect();
            let mut seen = Vec::new();
            for spec in missing {
                if options.guess_globals {
                    self.globals.push((spec.clone(), universal::guessed(&spec)));
                } else if !seen.contains(&spec) {
                    self.errors.push(Diagnostic {
                        severity: crate::graph::Severity::Error,
                        message: format!("The iife format needs a global for the external module '{spec}' (--global {spec}=Name)"),
                        file: None,
                        pos: None,
                    });
                    seen.push(spec);
                }
            }
        }
        let forced = self.compute_wrapped();
        if self.format != Format::Esm && !self.tla_wrap && self.scripts.is_none() {
            for module in &graph.modules {
                if let Some(Code::Esm(code)) = self.code.get(&module.id) {
                    if code.has_tla && !self.wrapped.contains(&module.id) && self.included(module.id) {
                        self.errors.push(Diagnostic {
                            severity: crate::graph::Severity::Error,
                            message: "Top-level await is only available in the esm output format".to_string(),
                            file: Some(module.path.clone()),
                            pos: None,
                        });
                    }
                }
            }
            if !self.errors.is_empty() {
                return Err(std::mem::take(&mut self.errors));
            }
        }
        // (A module that shares its file is started by whoever asks for it.)
        let at_once: Vec<ModuleId> = roots.iter().copied().filter(|id| !self.joined.members.contains_key(id)).collect();
        let order = self.execution_order(&at_once, &forced);
        // Groups can make chunks that import from each other (a vendors chunk whose package calls back into the app's own chunk): the
        // layout is made again without the group of a chunk that is in a cycle, and a warning names it. The chunks of the
        // roots alone have no cycle, so this ends.
        let mut dropped: HashSet<usize> = HashSet::default();
        let (names, mut links) = loop {
            self.plan = if self.preserve { self.preserve_plan(&roots, options) } else if self.splitting { self.split_plan(&roots, &dropped) } else { self.single_plan() };
            self.ready_calls.clear();
            self.federation_waits();
            let names = self.allocate_names();
            let links = self.chunk_links(&root_exports, &order);
            if self.splitting && !self.preserve && !self.module_groups.groups.is_empty() {
                if let Some(group) = self.group_in_cycle(&links) {
                    eprintln!("warning: the chunk group '{}' would make chunks that import each other; its modules stay in their own chunks", self.module_groups.groups[group].key);
                    dropped.insert(group);
                    continue;
                }
            }
            break (names, links);
        };
        if options.chunk_comments {
            self.name_chunks_by_comments();
        }
        if let Err(message) = if self.preserve { Ok(()) } else { {
            // For the patterns of a Rollup or Vite config a chunk of shared code is named after the last of its modules to run, as there.
            if options.whole_names {
                let place: HashMap<ModuleId, usize> = order.iter().enumerate().map(|(at, item)| match item { Item::Run(m) | Item::RunLazy(m) | Item::RunCommonJs(m) => (*m, at) }).collect();
                for chunk in self.plan.chunks.iter_mut().filter(|c| c.roots.is_empty() && c.group.is_none()) {
                    if let Some(&last) = chunk.modules.iter().max_by_key(|m| place.get(m)) {
                        chunk.base = file_stem(self.graph, last);
                    }
                }
            }
            let infos = if options.namer.is_some() { self.chunk_infos(&roots, &root_exports, &links) } else { Vec::new() };
            let starts = if options.first_template.is_some() { self.starting_chunks(&links.deps) } else { Vec::new() };
            self.rename_chunks(options, &infos, &starts)
        } } {
            return Err(vec![Diagnostic { severity: crate::graph::Severity::Error, message, file: None, pos: None }]);
        }
        if options.minify.identifiers && self.format == Format::Esm && !self.preserve && !options.hmr {
            self.short_names(&mut links, &root_exports);
        }
        let chunk_infos = self.chunk_infos(&roots, &root_exports, &links);
        let timing = std::env::var_os("RATHKIT_TIMING").is_some();
        // The scripts name the sheets they load, so those are made first.
        let mut chunk_infos = chunk_infos;
        if options.css_imports && self.preserve {
            let settings = crate::minify::Options { ..options.minify };
            self.sheets_made = Some(self.style_and_asset_files(&settings, options, &mut chunk_infos)?);
            self.sheet_files = self.sheet_files_of(&links, &chunk_infos);
        } else if options.load_sheets && (self.format == Format::Esm || self.scripts.is_some()) && options.emit_assets {
            let settings = crate::minify::Options { ..options.minify };
            self.sheets_made = Some(self.style_and_asset_files(&settings, options, &mut chunk_infos)?);
            let count = self.plan.chunks.len();
            self.sheets_of = (0..count)
                .map(|c| {
                    // Those of a chunk and of all it imports, in the order they run.
                    let (mut seen, mut list, mut stack) = (vec![false; count], Vec::new(), vec![(c, 0)]);
                    seen[c] = true;
                    while let Some((at, next)) = stack.pop() {
                        if let Some(&dep) = links.deps[at].get(next) {
                            stack.push((at, next + 1));
                            if !std::mem::replace(&mut seen[dep], true) {
                                stack.push((dep, 0));
                            }
                        } else {
                            list.extend(chunk_infos[at].css.clone());
                        }
                    }
                    list
                })
                .collect();
        }
        if self.scripts.is_some() {
            self.script_links = (0..self.plan.chunks.len())
                .map(|c| {
                    let waits = self.ready_calls.contains_key(&c) || self.plan.chunks[c].modules.iter().any(|m| matches!(self.code.get(m), Some(Code::Esm(code)) if code.has_tla));
                    (links.deps[c].clone(), waits)
                })
                .collect();
        }
        let mut raws = Vec::new();
        self.nesting = options.minify.any();
        for c in 0..self.plan.chunks.len() {
            let mut exports: Vec<(String, Vec<Piece>)> = Vec::new();
            for (root, list) in &root_exports {
                if self.plan.root_chunk.get(root) == Some(&c) {
                    exports.extend(list.iter().cloned());
                }
            }
            let started = std::time::Instant::now();
            raws.push(self.emit_chunk(c, &order, &exports, &names, &links));
            if timing {
                eprintln!("  emit chunk {c}: {:.1} ms{}", started.elapsed().as_secs_f64() * 1000.0, crate::par::memory_note());
            }
        }
        // Frameworks that use decorators read class names at run time (Nest builds its module
        // tokens from them), so shortening them breaks those programs unless asked for.
        let keep_names = options.minify.keep_names.unwrap_or(graph.decorator_metadata || graph.experimental_decorators);
        let written_for = options.minify_target.as_ref().unwrap_or(&self.target);
        let settings = crate::minify::Options { keep_top_level: !options.minify.top_level && (self.format == Format::Iife || graph.modules.iter().any(|m| m.record.script)), keep_names: Some(keep_names), legacy: !written_for.supports(crate::target::Feature::Template) || !written_for.supports(crate::target::Feature::OptionalCatch), old_assign: !written_for.supports(crate::target::Feature::LogicalAssignment), old_null: !written_for.supports(crate::target::Feature::OptionalChain) || !written_for.supports(crate::target::Feature::NullishCoalescing), strict: self.format == Format::Esm || self.format == Format::Cjs && !(0..self.plan.chunks.len()).any(|chunk| self.is_sloppy_chunk(graph, chunk)), ..options.minify };
        if !self.keep_scans {
            // The chunks' text is made; the scans of the modules (their edits, and what the namespaces list) are not read again, and the
            // minifier is about to want the memory. With `keep_scans` they go back to their modules instead, for the next build.
            self.release_scans();
        }
        if timing {
            eprintln!("  emitted: {}", crate::par::memory_note());
        }
        Ok(Emitted::Text { raws, chunk_infos, settings })
    }

    /// Minifies the chunks and writes the files. No syntax tree of a module is read any more (see `bundle_once`).
    fn finish(&mut self, emitted: Emitted, options: &Options) -> Result<Output, Vec<Diagnostic>> {
        let (raws, mut chunk_infos, settings) = match emitted {
            Emitted::Text { raws, chunk_infos, settings } => (raws, chunk_infos, settings),
            Emitted::Done(output) => return Ok(output),
            Emitted::Modules(_) => unreachable!("asked for by `runner_modules` alone"),
        };
        let marks = self.marks.take();
        // The chunks are independent from here on, so with several they are finished side by side.
        let finish = |c: usize, (raw, layout): (String, crate::minify::Layout)| {
            // A file with no `"use strict"` at its top is minified as what it is.
            let sloppy = self.is_sloppy_chunk(self.graph, c) && (self.format != Format::Esm || self.graph.modules.iter().any(|m| m.record.script));
            let settings = crate::minify::Options { sloppy, strict: settings.strict && !sloppy, ..settings.clone() };
            self.finish_chunk(c, raw, layout, options, &settings, &marks)
        };
        let results: Vec<Result<OutputFile, Vec<Diagnostic>>> = if raws.len() < 2 {
            raws.into_iter().enumerate().map(|(c, raw)| finish(c, raw)).collect()
        } else {
            let sizes: Vec<usize> = raws.iter().map(|(raw, _)| raw.len()).collect();
            let raws: Vec<_> = raws.into_iter().map(|raw| std::sync::Mutex::new(Some(raw))).collect();
            crate::par::map_big_first(raws.len(), |c| sizes[c], |c| finish(c, raws[c].lock().expect("a chunk").take().expect("each chunk is finished once")))
        };
        let mut files = Vec::new();
        for result in results {
            files.push(result?);
        }
        let legal = self.legal_files(&files, options, &settings);
        files.extend(legal);
        match self.sheets_made.take() {
            Some(made) => files.extend(made),
            None => files.extend(self.style_and_asset_files(&settings, options, &mut chunk_infos)?),
        }
        if self.sheet_files.iter().any(|file| file.dropped) {
            let dropped: HashSet<&str> = self.sheet_files.iter().zip(&self.plan.chunks).filter(|(file, _)| file.dropped).map(|(_, chunk)| chunk.file.as_str()).collect();
            files.retain(|file| !dropped.contains(file.name.as_str()));
            chunk_infos.retain(|info| !dropped.contains(info.file.as_str()));
        }
        // Two files cannot have one name: one of them would be lost.
        let mut named: crate::fxhash::FastMap<&str, usize> = Default::default();
        for (i, file) in files.iter().enumerate() {
            let other = *named.entry(file.name.as_str()).or_insert(i);
            // (With `--outfile a.css` the sheet is written in the place of the script that stands for it.)
            let of_sheet = |name: &str| self.plan.chunks.iter().any(|chunk| chunk.file == name && !chunk.roots.is_empty() && chunk.roots.iter().all(|root| self.graph.module(*root).css.is_some()));
            if other != i && (files[other].code != file.code || files[other].data != file.data) && !of_sheet(&file.name) {
                let message = format!("Two output files share the same path but have different contents: {} (`[dir]`, `[name]` or `[hash]` in `--entry-names`, `--chunk-names` or `--asset-names` tells them apart)", file.name);
                return Err(vec![Diagnostic { severity: crate::graph::Severity::Error, message, file: None, pos: None }]);
            }
        }
        let mut output = Output { files, chunks: chunk_infos, hmr: None };
        if self.hashed && !options.hash_later {
            output.fill_in_hashes();
        }
        Ok(output)
    }

    /// With module federation, what a chunk of the application reads from a shared package or a remote is there only once the
    /// runtime has loaded it. Entry points wait for that before their own code, but a chunk of code they share, or that a
    /// module of the application the entry does not import shares with an exposed one, may run first. So every chunk with
    /// application code in it waits too (unless it is the runtime itself, or loaded by the runtime to get a package).
    fn federation_waits(&mut self) {
        let Some(federation) = self.federation.clone() else { return };
        let graph = self.graph;
        let Some(core) = graph.modules.iter().find(|m| m.path == federation.core_path()).map(|m| m.id) else { return };
        let Some(binding) = resolve_export(graph, core, "ready") else { return };
        let fallbacks: Vec<std::path::PathBuf> = federation.fallback_paths();
        let reach = |starts: Vec<ModuleId>, dynamic: bool| -> HashSet<ModuleId> {
            let mut seen = HashSet::default();
            let mut stack = starts;
            while let Some(id) = stack.pop() {
                if !seen.insert(id) {
                    continue;
                }
                let module = graph.module(id);
                for (request, edge) in module.record.requests.iter().zip(&module.edges) {
                    if let Edge::Module(t) = edge {
                        if dynamic || request.kind != RequestKind::Dynamic {
                            stack.push(*t);
                        }
                    }
                }
            }
            seen
        };
        let mut fallbacks = fallbacks;
        // A container that is a module of the application is loaded by the runtime too.
        fallbacks.extend(federation.internal_paths());
        let fallback_ids: Vec<ModuleId> = graph.modules.iter().filter(|m| fallbacks.contains(&m.path)).map(|m| m.id).collect();
        // The runtime and the copies it loads to give a package: they cannot wait for themselves.
        let mut inner = reach(vec![core], false);
        inner.extend(reach(fallback_ids.clone(), false));
        // The application: the entry points and what is exposed, with everything they reach.
        let mut roots: Vec<ModuleId> = graph.entries.clone();
        for (request, edge) in graph.module(core).record.requests.iter().zip(&graph.module(core).edges) {
            if let (Edge::Module(t), RequestKind::Dynamic) = (edge, request.kind) {
                if !fallback_ids.contains(t) {
                    roots.push(*t);
                }
            }
        }
        let app = reach(roots, true);
        for c in 0..self.plan.chunks.len() {
            let modules = &self.plan.chunks[c].modules;
            if modules.contains(&core) || !modules.iter().any(|m| app.contains(m) && !inner.contains(m)) {
                continue;
            }
            let Some(&first) = modules.first() else { continue };
            let pieces = self.binding_pieces(Some(first), &binding);
            self.ready_calls.insert(c, pieces);
        }
    }

    /// `() =>` or, for an es5 target, `function ()`: the start of a function whose body is a block.
    fn arrow_head(&self) -> String {
        self.arrow_head_with("")
    }

    fn arrow_head_with(&self, params: &str) -> String {
        if self.legacy { format!("function ({params})") } else { format!("({params}) =>") }
    }

    /// `prefix` and a function with `params` that returns the expression `body`.
    fn arrow_expr(&self, prefix: &str, params: &str, body: &str) -> String {
        if self.legacy { format!("{prefix}function ({params}) {{ return {body}; }}") } else { format!("{prefix}({params}) => {body}") }
    }

    /// The target has no async functions, so `__async` runs a generator in their place.
    fn lowers_async_functions(&self) -> bool {
        !self.target.supports(crate::target::Feature::AsyncFunction)
    }

    /// The extension a kind of output file gets (`.js` by default; `--out-extension:.js=.mjs`).
    fn out_extension(&self, default: &str) -> String {
        self.out_extensions.iter().find(|(from, _)| from == default).map_or_else(|| default.to_string(), |(_, to)| to.clone())
    }

    /// Names the chunks by the templates. Where a `[hash]` goes the name has a mark of the chunk: the hash is one of the finished text, which has
    /// the names of other files in it, so the marks are replaced when all of it is there (see `fill_in_hashes`).
    fn rename_chunks(&mut self, options: &Options, infos: &[ChunkInfo], starts: &[bool]) -> Result<(), String> {
        let (entry_template, chunk_template) = (options.entry_template.as_deref(), options.chunk_template.as_deref());
        if entry_template.is_none() && chunk_template.is_none() && options.namer.is_none() && self.out_extensions.is_empty() {
            return Ok(());
        }
        let n = self.plan.chunks.len();
        let mut used: HashSet<String> = HashSet::default();
        let ext = self.out_extension(".js");
        for c in 0..n {
            let chunk = &self.plan.chunks[c];
            let old_ext = if chunk.file.ends_with(".mjs") { ".mjs" } else { ".js" };
            let stem = chunk.file.strip_suffix(old_ext).unwrap_or(&chunk.file).to_string();
            let asked = match (&options.namer, chunk.given) {
                (Some(namer), false) => namer(&infos[c])?,
                _ => None,
            };
            let own = if chunk.is_entry {
                entry_template
            } else if starts.get(c) == Some(&true) {
                options.first_template.as_deref()
            } else {
                chunk_template
            };
            let template = if chunk.given { None } else { asked.as_deref().or(own) };
            // A template of a whole name has the extension in it.
            let (template, own_ext) = match template {
                Some(t) if options.whole_names => match t.rfind('.').filter(|&at| matches!(&t[at..], ".js" | ".mjs" | ".cjs")) {
                    Some(at) => (Some(&t[..at]), Some(t[at..].to_string())),
                    None => (Some(t), Some(String::new())),
                },
                other => (other, None),
            };
            let base = match template {
                Some(t) => crate::loader::with_hash(&t.replace("[name]", &chunk.base), |length| mark_of(c, length)),
                None => stem,
            };
            if !stays_inside(&base) {
                return Err(format!("the name '{base}' made by a template is not one of a file in the output folder"));
            }
            let ext = if let Some(own) = own_ext { own } else if chunk.given && old_ext == ".mjs" { ".mjs".to_string() } else { ext.clone() };
            let mut name = format!("{base}{ext}");
            let mut counter = 2;
            while !used.insert(name.clone()) {
                name = format!("{base}-{counter}{ext}");
                counter += 1;
            }
            self.hashed |= name.contains(MARK);
            self.plan.chunks[c].file = name;
        }
        Ok(())
    }

    /// Which chunks an entry starts with: its own, and those that these import. The others are loaded later.
    fn starting_chunks(&self, deps: &[Vec<usize>]) -> Vec<bool> {
        let mut starts: Vec<bool> = self.plan.chunks.iter().map(|chunk| chunk.is_entry).collect();
        let mut work: Vec<usize> = (0..starts.len()).filter(|&c| starts[c]).collect();
        while let Some(c) = work.pop() {
            for &dep in &deps[c] {
                if !std::mem::replace(&mut starts[dep], true) {
                    work.push(dep);
                }
            }
        }
        starts
    }

    /// The name a map has for its file. (A map inside the file is not text that a hash can be put in later.)
    fn name_in_map(&self, file: &str, options: &Options) -> String {
        match marks_in(file).next() {
            Some((place, _)) if options.sourcemap == SourceMapMode::Inline => format!("{}{}", file[..place.start].trim_end_matches(['-', '.', '_']), &file[place.end..]),
            _ => file.to_string(),
        }
    }

    /// With `--css-imports`: which files are only there for a style sheet. What imports such a file imports the sheet itself, so a package that
    /// says its sheets have effects (`"sideEffects": ["*.css"]`) keeps them.
    fn sheet_files_of(&self, links: &ChunkLinks, infos: &[ChunkInfo]) -> Vec<SheetFile> {
        let count = self.plan.chunks.len();
        let read: HashSet<usize> = links.imports.iter().flat_map(|from| from.keys().copied()).collect();
        let module_of = |c: usize| self.plan.chunks[c].modules.first().map(|&m| self.graph.module(m));
        let is_sheet = |c: usize| module_of(c).is_some_and(|m| m.css.is_some());
        let alone: Vec<bool> = (0..count).map(|c| is_sheet(c) && !read.contains(&c) && !self.plan.chunks[c].is_entry).collect();
        let mut files: Vec<SheetFile> = infos.iter().map(|info| SheetFile { own: info.css.clone(), ..SheetFile::default() }).collect();
        for c in (0..count).filter(|&c| alone[c]) {
            // The sheets it imports in turn come first.
            let (mut seen, mut list, mut stack) = (vec![false; count], Vec::new(), vec![(c, 0)]);
            seen[c] = true;
            while let Some((at, next)) = stack.pop() {
                if let Some(&dep) = links.deps[at].get(next) {
                    stack.push((at, next + 1));
                    if is_sheet(dep) && !std::mem::replace(&mut seen[dep], true) {
                        stack.push((dep, 0));
                    }
                } else {
                    list.extend(infos[at].css.clone());
                }
            }
            files[c].stands_for = Some(list);
            files[c].dropped = true;
        }
        // The file of a picture that only sheets point to has nobody to import it.
        for c in (0..count).filter(|&c| !read.contains(&c) && !self.plan.chunks[c].is_entry && module_of(c).is_some_and(|m| m.asset.is_some())) {
            files[c].dropped = !(0..count).any(|other| !is_sheet(other) && links.deps[other].contains(&c));
        }
        files
    }

    /// The lines that import the sheets `list` in a file of the build.
    fn sheet_lines(&self, chunk: usize, list: &[String], out: &mut String) {
        for sheet in list {
            let file = json_string(&relative_specifier(&self.plan.chunks[chunk].file, sheet));
            let _ = if self.format == Format::Cjs { writeln!(out, "require({file});") } else { writeln!(out, "import {file};") };
        }
    }

    /// What each chunk holds and how it connects to the others.
    fn chunk_infos(&self, roots: &[ModuleId], root_exports: &[(ModuleId, Vec<(String, Vec<Piece>)>)], links: &ChunkLinks) -> Vec<ChunkInfo> {
        let graph = self.graph;
        let entry_count = if self.preserve { self.preserve_entries } else { graph.entries.len() };
        let order_of_root: HashMap<ModuleId, usize> = roots.iter().enumerate().map(|(i, &r)| (r, i)).collect();
        let mut infos = Vec::with_capacity(self.plan.chunks.len());
        for (c, chunk) in self.plan.chunks.iter().enumerate() {
            let first_root = chunk.roots.first().copied();
            let is_entry = first_root.is_some_and(|r| order_of_root.get(&r).is_some_and(|&i| i < entry_count));
            let mut info = ChunkInfo { file: chunk.file.clone(), name: if chunk.given { chunk.file.rsplit_once('.').map_or(chunk.file.clone(), |(s, _)| s.to_string()) } else { chunk.base.clone() }, is_entry, is_dynamic_entry: !is_entry && first_root.is_some(), ..ChunkInfo::default() };
            info.facade_module = first_root.map(|r| graph.module(r).path.to_string_lossy().into_owned());
            info.modules = chunk.modules.iter().map(|&m| (graph.module(m).path.to_string_lossy().into_owned(), graph.module(m).source.len())).collect();
            // (A style sheet has nothing a script reads and is in the output all the same.)
            info.shaken_out = chunk.modules.iter().filter(|&&m| graph.module(m).css.is_none()).filter(|&&m| { let shake = &self.shaken.modules[m.index()]; !shake.live.is_empty() && !shake.live.iter().any(|&l| l) }).map(|&m| graph.module(m).path.to_string_lossy().into_owned()).collect();
            for &dep in &links.deps[c] {
                info.imports.push(self.plan.chunks[dep].file.clone());
            }
            for key in &links.externals[c] {
                if let Key::External(spec, _) = key {
                    if !info.imports.contains(spec) {
                        info.imports.push(spec.clone());
                    }
                }
            }
            for &m in &chunk.modules {
                for (request, edge) in graph.module(m).record.requests.iter().zip(&graph.module(m).edges) {
                    if request.kind != RequestKind::Dynamic {
                        continue;
                    }
                    let target = match edge {
                        Edge::Module(t) => self.plan.root_chunk.get(t).map(|&d| self.plan.chunks[d].file.clone()),
                        Edge::External(spec) => Some(spec.clone()),
                        Edge::Unresolved | Edge::Unasked => None,
                    };
                    if let Some(t) = target {
                        if !info.dynamic_imports.contains(&t) {
                            info.dynamic_imports.push(t);
                        }
                    }
                }
            }
            for (root, list) in root_exports {
                if self.plan.root_chunk.get(root) == Some(&c) {
                    info.exports.extend(list.iter().map(|(name, _)| name.clone()));
                }
            }
            infos.push(info);
        }
        infos
    }

    /// The `.css` file of each chunk that holds style sheets, and the files the `file` loader copies.
    fn style_and_asset_files(&self, settings: &crate::minify::Options, options: &Options, infos: &mut [ChunkInfo]) -> Result<Vec<OutputFile>, Vec<Diagnostic>> {
        use crate::css::{self, RefKind, Replacement};
        let minified = options.css_minify.map(|on| crate::minify::Options { whitespace: on, syntax: on, ..settings.clone() });
        let settings = minified.as_ref().unwrap_or(settings);
        let graph = self.graph;
        let mut files = Vec::new();
        // Those written as data URLs that a server's program may open (`new URL("./data.txt", import.meta.url)`).
        let mut opened = crate::fxhash::FastSet::default();
        for module in graph.modules.iter().filter(|m| options.opens_files && self.included(m.id)) {
            for (request, edge) in module.record.requests.iter().zip(&module.edges) {
                if let (RequestKind::AssetUrl, Edge::Module(t)) = (request.kind, edge) {
                    if graph.module(*t).asset.as_ref().is_some_and(|asset| asset.inlined.is_some()) {
                        opened.insert(*t);
                    }
                }
            }
        }
        for (info, chunk) in infos.iter_mut().zip(&self.plan.chunks) {
            for &m in &chunk.modules {
                let module = graph.module(m);
                let own = module.asset.as_ref().filter(|_| self.included(m));
                // (What a script imports is a module of a chunk; a sheet's `url()` and `new URL` only point.)
                let pointed = module.record.requests.iter().zip(&module.edges).filter_map(|(request, edge)| match edge {
                    Edge::Module(t) if module.css.is_some() || matches!(request.kind, RequestKind::AssetUrl | RequestKind::WorkerUrl) => graph.module(*t).asset.as_ref().filter(|_| !opened.contains(t)),
                    _ => None,
                });
                let opens = module.record.requests.iter().zip(&module.edges).filter_map(|(_, edge)| if let Edge::Module(t) = edge { graph.module(*t).asset.as_ref().filter(|_| opened.contains(t)) } else { None });
                for asset in own.into_iter().chain(pointed).filter(|asset| asset.inlined.is_none()).chain(opens) {
                    if !info.assets.contains(&asset.name) {
                        info.assets.push(asset.name.clone());
                    }
                }
            }
        }
        if graph.modules.iter().any(|m| m.css.is_some() && self.included(m.id)) {
            // Sheets go out in the order a program would have run them: what a sheet imports comes first.
            let mut position = vec![usize::MAX; graph.modules.len()];
            let mut counter = 0;
            let mut starts = self.roots();
            starts.extend(graph.modules.iter().map(|m| m.id));
            for start in starts {
                if position[start.index()] != usize::MAX {
                    continue;
                }
                position[start.index()] = usize::MAX - 1;
                let mut stack = vec![(start, 0usize)];
                while let Some((id, next)) = stack.pop() {
                    let edges = &graph.module(id).edges;
                    let mut step = next;
                    let mut descended = false;
                    while step < edges.len() {
                        let edge = &edges[step];
                        step += 1;
                        if let Edge::Module(target) = edge {
                            if position[target.index()] == usize::MAX {
                                position[target.index()] = usize::MAX - 1;
                                stack.push((id, step));
                                stack.push((*target, 0));
                                descended = true;
                                break;
                            }
                        }
                    }
                    if !descended {
                        position[id.index()] = counter;
                        counter += 1;
                    }
                }
            }
            let mut named: HashSet<String> = HashSet::default();
            let starts = if options.css_later_template.is_some() {
                let place: HashMap<&str, usize> = infos.iter().enumerate().map(|(c, info)| (info.file.as_str(), c)).collect();
                self.starting_chunks(&infos.iter().map(|info| info.imports.iter().filter_map(|file| place.get(file.as_str()).copied()).collect()).collect::<Vec<_>>())
            } else {
                Vec::new()
            };
            for (c, chunk) in self.plan.chunks.iter().enumerate() {
                if options.one_sheet && c > 0 {
                    break;
                }
                let from = if options.one_sheet { &self.plan.chunks[..] } else { std::slice::from_ref(chunk) };
                let mut sheets: Vec<ModuleId> = from.iter().flat_map(|chunk| &chunk.modules).copied().filter(|&m| self.included(m) && graph.module(m).css.is_some()).collect();
                if sheets.is_empty() {
                    continue;
                }
                sheets.sort_by_key(|m| position[m.index()]);
                // `@import "x" screen` wraps what x holds.
                // The conditions pass on to what the sheet imports in turn; a sheet imported more than once keeps the first wrapping.
                let mut wrappers: HashMap<ModuleId, Vec<String>> = HashMap::default();
                let mut work: Vec<ModuleId> = sheets.clone();
                let mut visits = 0usize;
                while let Some(id) = work.pop() {
                    visits += 1;
                    if visits > graph.modules.len() * 8 + 64 {
                        break;
                    }
                    let module = graph.module(id);
                    let Some(sheet) = module.css.as_ref() else { continue };
                    let own = wrappers.get(&id).cloned().unwrap_or_default();
                    for r in sheet.parsed.refs.iter().filter(|r| r.kind == RefKind::Import) {
                        if let Some(Edge::Module(target)) = module.record.request_index(&r.specifier, RequestKind::Static).map(|i| &module.edges[i]) {
                            let mut chain = own.clone();
                            chain.extend(css::import_wrappers(&r.conditions));
                            if !chain.is_empty() && !wrappers.contains_key(target) {
                                wrappers.insert(*target, chain);
                                work.push(*target);
                            }
                        }
                    }
                }
                // The name of the file but for its hash: what is in the file has addresses from the folder it is in.
                let extension = self.out_extension(".css");
                // (The folders of an entry's name are not those of its sheet, which the template has its own for.)
                let own_base = chunk.base.rsplit('/').next().unwrap_or(&chunk.base);
                // (Nor is an extension left in the name of the script, as in Vite: `page.svelte` has the sheet `page.css`.)
                let own_base = if options.whole_names { own_base.rsplit_once('.').map_or(own_base, |(s, _)| if s.is_empty() { own_base } else { s }) } else { own_base };
                let own_base = if options.one_sheet { options.css_template.as_deref().filter(|name| !name.contains('[')).and_then(|name| name.rsplit_once('.')).map_or("style", |(stem, _)| stem) } else { own_base };
                // (A sheet that files import is named after its source: `index.scss` is `index.css`, `button.module.scss` is `button_module.css`.)
                let beside = options.css_imports.then(|| {
                    let source = graph.module(sheets[0]).path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let source = source.split('?').next().unwrap_or_default();
                    let stem = source.rsplit_once('.').map_or(source, |(stem, _)| stem).replace('.', "_");
                    let folder = chunk.file.rsplit_once('/').map_or(String::new(), |(folder, _)| format!("{folder}/"));
                    format!("{folder}{stem}{extension}")
                });
                let asked = match &options.css_namer {
                    Some(namer) => namer(&format!("{own_base}{extension}")).map_err(|message| vec![Diagnostic { severity: crate::graph::Severity::Error, message, file: None, pos: None }])?,
                    None => None,
                };
                let own = if starts.get(c) == Some(&false) { options.css_later_template.as_ref() } else { options.css_template.as_ref() };
                let unhashed = match asked.as_ref().or(own) {
                    None if beside.is_some() => beside.unwrap_or_default(),
                    Some(template) => template.replace("[name]", own_base).replace("[extname]", &extension).replace("[ext]", extension.trim_start_matches('.')),
                    None if options.one_sheet => format!("style{extension}"),
                    None => format!("{}{extension}", chunk.file.rsplit_once('.').map_or(chunk.file.as_str(), |(s, _)| s)),
                };
                if !stays_inside(&unhashed) {
                    return Err(vec![Diagnostic { severity: crate::graph::Severity::Error, message: format!("the name '{unhashed}' made by a template is not one of a file in the output folder"), file: None, pos: None }]);
                }
                let mut hoisted: Vec<String> = Vec::new();
                let mut body = String::new();
                // Places in the body that stand for places in a sheet: (offset, sheet, byte in the sheet's text).
                let mut anchors: Vec<(usize, ModuleId, u32)> = Vec::new();
                let mapping = options.sourcemap != SourceMapMode::None;
                // Minified sheets need nothing between them.
                let tight = settings.whitespace;
                let browsers = options.css_target.unwrap_or(self.target);
                let engines = crate::css_lower::Engines::of(browsers);
                // (For `rkp.transform('lightningcss', …)`, which says what each name is made of.)
                let mut parts: Option<Vec<String>> = std::env::var_os("RATHKIT_CSS_PARTS").map(|_| Vec::new());
                for &id in &sheets {
                    let module = graph.module(id);
                    let sheet = module.css.as_ref().expect("a sheet");
                    let replacements: Vec<Replacement> = sheet
                        .parsed
                        .refs
                        .iter()
                        .map(|r| {
                            let edge = module.record.request_index(&r.specifier, RequestKind::Static).map(|i| &module.edges[i]);
                            match (&r.kind, edge) {
                                (RefKind::Import, Some(Edge::Module(_))) => Replacement::Leave,
                                (RefKind::Import, _) => Replacement::Keep,
                                (RefKind::Url, Some(Edge::Module(target))) => match &graph.module(*target).asset {
                                    Some(asset) => Replacement::Text(asset.inlined.clone().unwrap_or_else(|| address_from(&unhashed, asset.sheet_url.as_ref().unwrap_or(&asset.url), &asset.name))),
                                    None => Replacement::Leave,
                                },
                                (RefKind::Url, _) => Replacement::Leave,
                                (RefKind::Compose, Some(Edge::Module(target))) => match &graph.module(*target).css {
                                    Some(other) => Replacement::Sheet(other.seed.clone(), other.parsed.values.clone()),
                                    None => Replacement::Leave,
                                },
                                (RefKind::Compose, _) => Replacement::Leave,
                            }
                        })
                        .collect();
                    let rendered = css::render_mapped(&sheet.text, &sheet.parsed, &replacements, sheet.local.then_some(sheet.seed.as_str()), settings.whitespace, mapping, crate::css_fold::Support::of(browsers), engines.as_ref());
                    if let Some(parts) = &mut parts {
                        parts.push(css_parts(&module.path.to_string_lossy(), &rendered.scopes));
                    }
                    for h in rendered.hoisted {
                        if !hoisted.contains(&h) {
                            hoisted.push(h);
                        }
                    }
                    let text = rendered.css.trim();
                    if text.is_empty() {
                        continue;
                    }
                    let (opening, closing) = match wrappers.get(&id) {
                        Some(chain) => (chain.iter().map(|w| format!("{w}{{")).collect::<String>(), "}".repeat(chain.len())),
                        None => (String::new(), String::new()),
                    };
                    let block = format!("{opening}{text}{closing}");
                    if mapping {
                        let lead = rendered.css.len() - rendered.css.trim_start().len();
                        let prefix = opening.len();
                        for &(offset, source) in &rendered.anchors {
                            if offset >= lead && offset - lead <= text.len() {
                                anchors.push((body.len() + prefix + offset - lead, id, source));
                            }
                        }
                    }
                    body.push_str(&block);
                    if !tight || !block.ends_with(['}', ';']) {
                        body.push('\n');
                    }
                }
                // Of all sheets together: that is the text that is compressed.
                if tight {
                    let written = if mapping { body.clone() } else { String::new() };
                    body = crate::css_order::order(body);
                    if mapping && written != body {
                        let places: Vec<(usize, (ModuleId, u32))> = anchors.iter().map(|&(at, id, source)| (at, (id, source))).collect();
                        anchors = crate::css_places::find(&written, &places, &body).into_iter().map(|(at, (id, source))| (at, id, source)).collect();
                    }
                }
                let mut out = String::new();
                // `@charset` has to be the first thing in the file.
                if let Some(charset) = hoisted.iter().find(|h| h.starts_with("@charset")) {
                    out.push_str(charset);
                    if !tight {
                        out.push('\n');
                    }
                }
                hoisted.retain(|h| !h.starts_with("@charset"));
                if let Some(banner) = &options.banner_css {
                    out.push_str(banner);
                    out.push('\n');
                }
                for h in hoisted {
                    out.push_str(&h);
                    if !tight || !h.ends_with(';') {
                        out.push('\n');
                    }
                }
                let body_at = out.len();
                out.push_str(&body);
                if let Some(footer) = &options.footer_css {
                    out.push_str(footer);
                    out.push('\n');
                }
                let hash = out.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
                let wanted = crate::loader::with_hash(&unhashed, |n| digits(hash, n));
                let mut name = wanted.clone();
                let mut counter = 2;
                while !named.insert(name.clone()) {
                    // (The number goes before the extension.)
                    let at = wanted.rfind('.').filter(|&at| !wanted[at..].contains('/')).unwrap_or(wanted.len());
                    name = format!("{}-{counter}{}", &wanted[..at], &wanted[at..]);
                    counter += 1;
                }
                if let Some(info) = infos.get_mut(c).filter(|_| !options.one_sheet) {
                    info.css = Some(name.clone());
                }
                let (folder, own_name) = name.rsplit_once('/').map_or((None, name.as_str()), |(folder, own)| (Some(folder), own));
                let mut map = None;
                if mapping {
                    let mut builder = crate::sourcemap::Builder::default();
                    let mut slots: HashMap<ModuleId, u32> = HashMap::default();
                    let mut inputs: HashMap<ModuleId, crate::sourcemap::Positions> = HashMap::default();
                    let mut generated = crate::sourcemap::Positions::new(&out);
                    for &(offset, id, source) in &anchors {
                        let module = graph.module(id);
                        let sheet = module.css.as_ref().expect("a sheet");
                        let slot = *slots.entry(id).or_insert_with(|| {
                            let shown = match &options.map_base {
                                Some(base) => crate::sourcemap::relative(&folder.map_or_else(|| base.clone(), |f| base.join(f)), &module.path),
                                None => module.path.display().to_string(),
                            };
                            builder.add_source(shown, options.sources_content.then_some(std::borrow::Cow::Borrowed(sheet.text.as_str())))
                        });
                        let (line, column) = generated.at((body_at + offset) as u32);
                        let (source_line, source_column) = inputs.entry(id).or_insert_with(|| crate::sourcemap::Positions::new(&sheet.text)).at(source);
                        builder.add(line, column, Some(crate::sourcemap::Origin { source: slot, line: source_line, column: source_column, name: None }));
                    }
                    let json = builder.finish(&self.name_in_map(&name, options));
                    match options.sourcemap {
                        SourceMapMode::Linked => {
                            let _ = write!(out, "/*# sourceMappingURL={own_name}.map */\n");
                            map = Some(json);
                        }
                        SourceMapMode::Inline => {
                            let _ = write!(out, "/*# sourceMappingURL=data:application/json;base64,{} */\n", base64(json.as_bytes()));
                        }
                        _ => map = Some(json),
                    }
                }
                if options.map_later {
                    let _ = write!(out, "/*# sourceMappingURL={own_name}.map */\n");
                }
                // (A build for a server says what the files would be, for its manifest, and leaves them to the build of the page.)
                if let Some(parts) = parts {
                    files.push(OutputFile { name: format!("{name}.parts.json"), code: format!("[{}]", parts.join(",")), map: None, data: None, original: None, title: None });
                }
                if options.emit_assets {
                    files.push(OutputFile { name, code: out, map, data: None, original: None, title: Some(format!("{own_base}{extension}")) });
                }
            }
        }
        // A copied file is written when something that stays in the bundle uses its value: a script that
        // kept the import, or a style sheet that points to it with `url()`.
        let mut used_by_sheets = crate::fxhash::FastSet::default();
        for module in graph.modules.iter().filter(|m| m.css.is_some() && self.included(m.id)) {
            for edge in &module.edges {
                if let Edge::Module(target) = edge {
                    used_by_sheets.insert(*target);
                }
            }
        }
        // (One file for what is the same. Two that are not the same are both given, and that is an error: see `emit`.)
        let mut seen: crate::fxhash::FastSet<(String, &[u8])> = crate::fxhash::FastSet::default();
        for module in &graph.modules {
            if let (true, Some(asset)) = (self.included(module.id) || used_by_sheets.contains(&module.id), &module.asset) {
                if options.emit_assets && (asset.inlined.is_none() || opened.contains(&module.id)) && seen.insert((asset.name.clone(), asset.data.as_slice())) {
                    files.push(OutputFile { name: asset.name.clone(), code: String::new(), map: None, data: Some(asset.data.as_ref().clone()), original: Some(asset.original.clone()), title: None });
                }
            }
        }
        for copy in self.copied.values().filter(|_| options.emit_assets) {
            if seen.insert((copy.name.clone(), copy.data.as_slice())) {
                files.push(OutputFile { name: copy.name.clone(), code: String::new(), map: None, data: Some(copy.data.as_ref().clone()), original: Some(copy.original.clone()), title: None });
            }
        }
        Ok(files)
    }

    /// The legal comments of the modules in chunk `c`, one after another, that are not already in `code` (text that is not minified keeps
    /// the comments inside what it copies, and loses only those between statements at the top of a module, which is where licenses are).
    fn legal_text(&self, c: usize, code: &str, every: bool) -> String {
        let mut all: Vec<String> = Vec::new();
        for &m in &self.plan.chunks[c].modules {
            let module = self.graph.module(m);
            let every = if every { crate::legal::every(&module.source) } else { Vec::new() };
            // The parser noted where they are; a module it did not parse (a sheet, JSON) has none worth keeping.
            for &(start, end) in module.parsed.as_ref().and_then(|tree| tree.held()).map_or(&module.legal, |parsed| &parsed.legal).iter().filter(|_| every.is_empty()).chain(&every) {
                let comment = module.source[start as usize..end as usize].trim_end().to_string();
                if !all.contains(&comment) && !code.contains(&comment) {
                    all.push(comment);
                }
            }
        }
        all.join("\n")
    }

    /// A file with the legal comments of its modules after the code (or named there), as `--legal-comments` says.
    fn with_legal_comments(&self, mut code: String, c: usize, file: &str, options: &Options, _settings: &crate::minify::Options) -> String {
        use crate::legal::LegalComments;
        if options.legal_comments == LegalComments::None || options.legal_comments == LegalComments::External {
            return code;
        }
        let text = self.legal_text(c, &code, options.all_comments);
        if text.is_empty() {
            return code;
        }
        if !code.ends_with('\n') {
            code.push('\n');
        }
        match options.legal_comments {
            LegalComments::Linked => {
                let _ = writeln!(code, "/*! For license information please see {}.LEGAL.txt */", file.rsplit_once('/').map_or(file, |(_, own)| own));
            }
            _ => {
                code.push_str(&text);
                code.push('\n');
            }
        }
        code
    }

    /// The files of legal comments (`--legal-comments=linked` and `external`), one for each file that has some.
    fn legal_files(&self, files: &[OutputFile], options: &Options, _settings: &crate::minify::Options) -> Vec<OutputFile> {
        use crate::legal::LegalComments;
        if !matches!(options.legal_comments, LegalComments::Linked | LegalComments::External) {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (c, chunk) in self.plan.chunks.iter().enumerate() {
            let text = match files.iter().find(|f| f.name == chunk.file) {
                Some(file) => self.legal_text(c, &file.code, options.all_comments),
                None => continue,
            };
            if !text.is_empty() {
                out.push(OutputFile { name: format!("{}.LEGAL.txt", chunk.file), code: format!("{text}\n"), map: None, data: None, original: None, title: None });
            }
        }
        out
    }

    /// The minifier on a chunk's text. A build that is not kept for the next one (no watch, no dev server) keeps its answer in the
    /// persistent cache instead (`cache.rs`); one that is kept reuses the pieces it still holds.
    fn minify_text(&self, text: &str, layout: &crate::minify::Layout, settings: &crate::minify::Options, anchors: Option<&mut crate::minify::Anchors>) -> Result<String, String> {
        if !settings.reserved.is_empty() && !self.graph.modules.iter().any(|m| m.record.script) {
            // (The pieces of a big text choose the names of the top level in another place.)
            crate::minify::minify_script(text, &crate::minify::Options { top_level: true, ..settings.clone() }, anchors)
        } else if self.graph.modules.iter().any(|m| m.record.script) {
            crate::minify::minify_script(text, settings, anchors)
        } else if self.keep_scans {
            crate::minify::minify_chunk(text, layout, settings, anchors)
        } else {
            crate::cache::minify_chunk(text, layout, settings, anchors)
        }
    }

    /// Gives the file of a module loaded by `import(/* webpackChunkName: "name" */ …)` that name.
    fn name_chunks_by_comments(&mut self) {
        for module in &self.graph.modules {
            for (request, edge) in module.record.requests.iter().zip(&module.edges) {
                let (RequestKind::Dynamic, Edge::Module(target)) = (request.kind, edge) else { continue };
                let Some(call) = module.source.get(request.span.start as usize..request.span.end as usize) else { continue };
                let (Some(name), Some(&c)) = (scripts::chunk_name(call), self.plan.root_chunk.get(target)) else { continue };
                let chunk = &mut self.plan.chunks[c];
                if !chunk.is_entry && !chunk.given {
                    chunk.base = name.to_string();
                }
            }
        }
    }

    /// What stands before and after the text of a file that is a plain script.
    fn script_around(&self, c: usize, raw: &str, options: &Options) -> Option<(String, String)> {
        let scripts = self.scripts.as_ref()?;
        let chunk = &self.plan.chunks[c];
        let (needs, waits) = &self.script_links[c];
        let file = scripts::ScriptFile {
            file: &chunk.file,
            needs: needs.iter().map(|&dep| self.plan.chunks[dep].file.as_str()).collect(),
            entry: chunk.is_entry,
            linked: !needs.is_empty() || raw.contains("require") || self.script_links.iter().any(|(needs, _)| needs.contains(&c)),
            waits: *waits,
            outside: self.globals.iter().filter(|(spec, _)| raw.contains(&format!("require({})", json_string(spec)))).map(|(spec, name)| (spec.as_str(), name.as_str())).collect(),
            exports: !self.unread_entries || chunk.roots.iter().any(|root| { let module = self.graph.module(*root); module.kind != ModuleKind::Esm && !module.record.plain }),
            given: scripts.around.clone().or_else(|| self.global_name.as_deref().map(scripts::global)).filter(|_| chunk.is_entry),
        };
        Some(scripts::around(scripts, &file, options.minify.whitespace, self.legacy))
    }

    /// The `#!` line of an entry, which says what runs the file: it stays the first line, before a banner too (unless that brings its own).
    fn hashbang(&self, c: usize, options: &Options) -> Option<&str> {
        let chunk = &self.plan.chunks[c];
        if !chunk.is_entry || self.scripts.is_some() || options.banner_js.as_ref().is_some_and(|banner| banner.starts_with("#!")) {
            return None;
        }
        let source = &self.graph.module(*chunk.roots.first()?).source;
        source.starts_with("#!").then(|| source.lines().next().unwrap_or_default().trim_end())
    }

    /// Minifies one chunk's text and builds its map, as asked for.
    fn finish_chunk(&self, c: usize, raw: String, mut layout: crate::minify::Layout, options: &Options, settings: &crate::minify::Options, marks: &[Mark]) -> Result<OutputFile, Vec<Diagnostic>> {
        let timing = std::env::var_os("RATHKIT_TIMING").is_some();
        let fail = |message: String| vec![Diagnostic { severity: crate::graph::Severity::Error, message: format!("{}: {message}", self.plan.chunks[c].file), file: None, pos: None }];
        let file = self.plan.chunks[c].file.clone();
        let started;
        let options = match self.hashbang(c, options) {
            Some(line) => {
                let mut changed = options.clone();
                changed.banner_js = Some([Some(line.to_string()), options.banner_js.clone()].into_iter().flatten().collect::<Vec<_>>().join("\n"));
                started = changed;
                &started
            }
            None => options,
        };
        let wrapped;
        let options = match self.script_around(c, &raw, options).or_else(|| options.entry_footer.clone().filter(|_| self.plan.chunks[c].is_entry).map(|after| (String::new(), after))) {
            Some((before, after)) => {
                let mut changed = options.clone();
                let banner = options.banner_js.iter().cloned().chain(Some(before).filter(|text| !text.is_empty())).collect::<Vec<_>>().join("\n");
                changed.banner_js = Some(banner).filter(|text| !text.is_empty());
                changed.footer_js = Some([after].into_iter().chain(options.footer_js.clone()).collect::<Vec<_>>().join("\n"));
                wrapped = changed;
                &wrapped
            }
            None => options,
        };
        // The minifier takes out what never runs, and Node reads the names of a CommonJS file from such a line.
        let listed;
        // (Asked first: the search reads the whole file, which takes longer than a rebuild of a large program.)
        let has_names = settings.syntax && self.format == Format::Cjs && self.plan.chunks[c].is_entry;
        let options = match has_names.then(|| raw.rfind(CJS_NAMES)).flatten().filter(|&at| at == 0 || raw.as_bytes()[at - 1] == b'\n') {
            Some(at) => {
                let names: String = raw[at + CJS_NAMES.len()..].lines().next().unwrap_or_default().split(' ').collect();
                let mut changed = options.clone();
                changed.footer_js = Some([format!("0&&(module.exports={{{names}")].into_iter().chain(options.footer_js.clone()).collect::<Vec<_>>().join("\n"));
                listed = changed;
                &listed
            }
            None => options,
        };
        if !self.mapping {
            let code = if settings.any() { self.minify_text(&raw, &layout, settings, None).map_err(fail)? } else { raw };
            let code = options.escape.apply(code, None);
            let code = self.with_legal_comments(code, c, &file, options, settings);
            let mut code = wrap_text(code, options.banner_js.as_deref(), options.footer_js.as_deref());
            if options.map_later {
                let _ = write!(code, "\n//# sourceMappingURL={}.map{}", file.rsplit_once('/').map_or(file.as_str(), |(_, name)| name), if options.minify.whitespace { "" } else { "\n" });
            }
            return Ok(OutputFile { name: file, code, map: None, data: None, original: None, title: None });
        }
        // A map names the sources from the file it is next to: one in a folder of the output is deeper than the output folder.
        let deeper;
        let options = match (&options.map_base, file.rsplit_once('/')) {
            (Some(base), Some((folder, _))) => {
                let mut changed = options.clone();
                changed.map_base = Some(base.join(folder));
                deeper = changed;
                &deeper
            }
            _ => options,
        };
        let tagging = std::time::Instant::now();
        let (text, spans) = self.split_tags(raw, &mut layout);
        // The modules this chunk holds something of: the marks are those of all chunks.
        let mut held: Vec<u32> = spans.iter().map(|s| marks[s.mark].module.index() as u32).collect();
        held.sort_unstable();
        held.dedup();
        if timing {
            eprintln!("  split tags: {:.1} ms", tagging.elapsed().as_secs_f64() * 1000.0);
        }
        // Without minifying the text stays as it is, and copies of source are exact, so word
        // and punctuation starts inside them stand in for tokens: no second parse.
        // The texts of the sources go into the map escaped. Which modules the chunk holds is known now, so a spare
        // core escapes them while the minifier works: the biggest one (ts5 is one 9 MB module) is not worth waiting for.
        let preparing = std::time::Instant::now();
        // About how long the segments of a map are: they are made later.
        let room = text.len();
        let to_file = options.map_file.as_ref().filter(|to| !self.hashed && self.plan.chunks.len() == 1 && matches!(options.sourcemap, SourceMapMode::Linked | SourceMapMode::External) && options.sources_content && options.banner_js.is_none() && to.begin());
        let much = to_file.is_none() && options.sources_content && self.graph.modules.iter().map(|m| m.source.len()).sum::<usize>() >= crate::sourcemap::IN_PLACE_BYTES;
        let escape = || {
            let started = std::time::Instant::now();
            let escaped = if much { self.escape_sources(&held) } else { Default::default() };
            if timing && much {
                eprintln!("  escape sources: {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
            }
            escaped
        };
        let index = || {
            let started = std::time::Instant::now();
            let index = self.index_sources(&held, options, !settings.any());
            // Modules that came with maps of their own are not sources of this map: what those maps lead to is, and that is found by tracing.
            let own = index.1.values().all(Option::is_none);
            if let (Some(to), false) = (to_file, own) {
                to.discard();
            }
            let written = (options.sources_content && !much && own).then(|| self.sources_in_order(&file, &spans, marks, options, room, to_file.map(|to| &**to)));
            if timing {
                eprintln!("  index and write sources: {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
            }
            (index, written)
        };
        let minify = || {
            if settings.any() {
                let mut anchors = crate::minify::Anchors::default();
                let code = self.minify_text(&text, &layout, settings, Some(&mut anchors)).map_err(fail)?;
                Ok::<_, Vec<Diagnostic>>((Some(code), anchors))
            } else {
                Ok((None, synthetic_anchors(&text, &spans).into()))
            }
        };
        let (minified, (((lines, inputs, shown), written), escaped)) = crate::par::join(minify, || if much { crate::par::join(index, escape) } else { (index(), escape()) });
        let (code, mut anchors) = minified?;
        let mut code = options.escape.apply(code.unwrap_or(text), Some(&mut anchors));
        let mut prep = SourcePrep { escaped, lines, inputs, written, shown };
        if timing {
            eprintln!("  minify with the sources made ready beside it: {:.1} ms", preparing.elapsed().as_secs_f64() * 1000.0);
        }
        let map = self.map_of(&self.name_in_map(&file, options), &code, &anchors, &spans, marks, options, &mut prep);
        code = self.with_legal_comments(code, c, &file, options, settings);
        code = wrap_text(code, options.banner_js.as_deref(), options.footer_js.as_deref());
        let map_name = format!("{}.map", file.rsplit_once('/').map_or(file.as_str(), |(_, name)| name));
        let mut map_file = None;
        // Minified code ends where its last statement does, and so does the comment after it.
        let end = if options.minify.whitespace { "" } else { "\n" };
        match options.sourcemap {
            SourceMapMode::Linked => {
                let _ = write!(code, "\n//# sourceMappingURL={map_name}{end}");
                map_file = Some(map);
            }
            SourceMapMode::Inline => {
                let _ = write!(code, "\n//# sourceMappingURL=data:application/json;base64,{}{end}", base64(map.as_bytes()));
            }
            _ => map_file = Some(map),
        }
        // An empty one is on the disk.
        let map_file = map_file.filter(|map| !map.is_empty());
        Ok(OutputFile { name: file, code, map: map_file, data: None, original: None, title: None })
    }

    /// The map of a chunk: where its tokens went, with the lines moved down by a banner.
    #[allow(clippy::too_many_arguments)]
    fn map_of(&self, file: &str, code: &str, anchors: &crate::minify::Anchors, spans: &[Span], marks: &[Mark], options: &Options, prep: &mut SourcePrep<'a>) -> String {
        let timing = std::env::var_os("RATHKIT_TIMING").is_some();
        let mapping = std::time::Instant::now();
        let mut map = self.build_map(file, code, anchors, spans, marks, options, prep);
        if timing {
            eprintln!("  build map: {:.1} ms", mapping.elapsed().as_secs_f64() * 1000.0);
        }
        // A banner comes before everything the map knows of: its lines move every mapping down.
        if let Some(banner) = options.banner_js.as_deref() {
            map = shift_map_lines(&map, banner.matches('\n').count() + 1);
        }
        map
    }

    /// Removes the tags from a chunk's text. What comes back are the pieces of the clean text
    /// that came from source files, in order and not overlapping.
    /// The text is closed up where it stands: a copy of a big bundle costs more than all the rest here.
    fn split_tags(&self, raw: String, layout: &mut crate::minify::Layout) -> (String, Vec<Span>) {
        let mut bytes = raw.into_bytes();
        // The offsets the layout holds move with the text they stand in.
        let mut points: Vec<usize> = Vec::with_capacity(layout.cuts.len() + 2 + 2 * layout.names.len());
        points.push(layout.head);
        points.extend_from_slice(&layout.cuts);
        points.push(layout.tail);
        // The names marked in kept text are not cuts, but move the same way.
        let cut_count = points.len();
        for (range, _, _) in &layout.names {
            points.push(range.start);
            points.push(range.end);
        }
        let order: Vec<usize> = {
            let mut order: Vec<usize> = (0..points.len()).collect();
            order.sort_by_key(|&i| points[i]);
            order
        };
        let sorted_points: Vec<usize> = order.iter().map(|&i| points[i]).collect();
        let original_points = std::mem::replace(&mut points, sorted_points);
        let mut moved = vec![0usize; points.len()];
        let mut next_point = 0;
        // How much of `bytes` is the text without the tags.
        let mut kept = 0;
        let mut spans: Vec<Span> = Vec::new();
        // Open tags: the mark, whether it replaces text, and where its current piece began.
        let mut open: Vec<(usize, bool, usize)> = Vec::new();
        let mut run = 0;
        let mut i = 0;
        while i + 2 < bytes.len() {
            // The tags are characters that UTF-8 writes as EE, a byte and 80..83 (see `Tags`). Most
            // text has none of the lead byte for a long way, so look at eight bytes at a time.
            while i + 8 <= bytes.len() {
                let word = u64::from_le_bytes(bytes[i..i + 8].try_into().expect("eight bytes")) ^ 0xEEEE_EEEE_EEEE_EEEE;
                let zero = word.wrapping_sub(0x0101_0101_0101_0101) & !word & 0x8080_8080_8080_8080;
                if zero != 0 {
                    i += (zero.trailing_zeros() / 8) as usize;
                    break;
                }
                i += 8;
            }
            if i + 2 >= bytes.len() {
                break;
            }
            let Some(tag) = self.tags.at(&bytes, i) else {
                i += 1;
                continue;
            };
            while next_point < points.len() && points[next_point] <= i {
                moved[next_point] = kept + points[next_point].saturating_sub(run);
                next_point += 1;
            }
            bytes.copy_within(run..i, kept);
            kept += i - run;
            i += 3;
            run = i;
            if tag == TAG_CLOSE {
                if let Some((mark, replacement, from)) = open.pop() {
                    if kept > from || replacement {
                        spans.push(Span { start: from as u32, end: kept as u32, mark, replacement });
                    }
                    if let Some(parent) = open.last_mut() {
                        parent.2 = kept;
                    }
                }
            } else if tag != TAG_NUMBER_END {
                let mut j = i;
                let mut mark = 0;
                while bytes[j] != 0xEE {
                    mark = mark * 10 + (bytes[j] - b'0') as usize;
                    j += 1;
                }
                i = j + 3;
                run = i;
                if let Some(parent) = open.last() {
                    // The enclosing piece ends where the nested one starts.
                    if kept > parent.2 || parent.1 {
                        spans.push(Span { start: parent.2 as u32, end: kept as u32, mark: parent.0, replacement: parent.1 });
                    }
                }
                open.push((mark, tag == TAG_REPLACEMENT, kept));
            }
        }
        while next_point < points.len() {
            moved[next_point] = kept + points[next_point].saturating_sub(run);
            next_point += 1;
        }
        bytes.copy_within(run.., kept);
        kept += bytes.len() - run;
        bytes.truncate(kept);
        let out = String::from_utf8(bytes).expect("text without whole characters");
        // `moved` follows the sorted points; put it back in the order they were listed in.
        let mut listed = vec![0usize; moved.len()];
        for (sorted, &original) in order.iter().enumerate() {
            listed[original] = moved[sorted];
        }
        let moved = listed;
        let _ = original_points;
        // The ends of fixed text and of bodies are cuts, so they move with them.
        let find = |at: usize| moved[1 + layout.cuts.binary_search(&at).expect("an end is a cut")];
        let fixed: Vec<_> = layout.fixed.iter().map(|r| find(r.start)..find(r.end)).collect();
        let bodies: Vec<_> = layout.bodies.iter().map(|r| find(r.start)..find(r.end)).collect();
        let names: Vec<_> = layout.names.iter().enumerate().map(|(i, (_, scope, declares))| (moved[cut_count + 2 * i]..moved[cut_count + 2 * i + 1], *scope, *declares)).collect();
        layout.head = moved[0];
        layout.tail = moved[cut_count - 1];
        layout.cuts = moved[1..cut_count - 1].to_vec();
        layout.fixed = fixed;
        layout.bodies = bodies;
        layout.names = names;
        (out, spans)
    }

    /// The map for one output file, from where its tokens went and which pieces of its text
    /// came from which source. Ranges of anchors are traced side by side; numbering sources and
    /// names and writing the segments (which depend on what came before) is one pass after.
    fn build_map(&self, file: &str, code: &str, anchors: &crate::minify::Anchors, spans: &[Span], marks: &[Mark], options: &Options, prep: &mut SourcePrep<'a>) -> String {
        let timing = std::env::var_os("RATHKIT_TIMING").is_some();
        let tracing = std::time::Instant::now();
        let generated = crate::sourcemap::Positions::new(code);
        let workers = crate::par::workers();
        // Small maps are traced in one go; RATHKIT_MAP_ANCHORS sets the least a range holds (tests use few).
        let least: usize = std::env::var("RATHKIT_MAP_ANCHORS").ok().and_then(|v| v.parse().ok()).unwrap_or(1_000).max(1);
        let parts = if anchors.len() < 4 * least { 1 } else { workers.min(anchors.len() / least).max(1) };
        let size = anchors.len().div_ceil(parts).max(1);
        let ranges = anchors.ranges(size);
        let lines = (&prep.lines, &prep.inputs);
        let trace = |range: &[(u32, &[crate::minify::Anchor])], written: u32| self.trace(range, written, code, spans, marks, options, generated.clone(), lines);
        let room = anchors.len() * 12 + (64 << 10);
        let (builder, source_index, ahead) = match prep.written.take() {
            Some(Ahead { keys, builder, json }) => (builder, keys.into_iter().zip(0..).collect(), Some(json)),
            None => Default::default(),
        };
        let numbering = Numbering { escaped: &mut prep.escaped, shown: &prep.shown, builder, source_index, last_replacement: NONE, encoder: Default::default() };
        // Up to the segments: what is to be written, and the sources when they are in the file already.
        fn head<'m>(done: Numbering<'m, '_>, ahead: Option<Option<String>>, file: &str, room: usize) -> (String, Option<crate::sourcemap::Builder<'m>>) {
            if std::env::var_os("RATHKIT_TIMING").is_some() {
                eprintln!("  source texts: {}", if ahead.is_some() { "written beside the minifier" } else { "written last" });
            }
            let Some(ahead) = ahead else { return (done.builder.head(file, room), None) };
            let in_file = ahead.is_none();
            let mut text = ahead.unwrap_or_default();
            done.builder.names_part(&mut text);
            (text, in_file.then_some(done.builder))
        }
        // The ranges are traced side by side. What the segments of each are written relative to (the numbers of the sources and names, and where the
        // range before leaves off) takes them in order, but little time; then all of them are written side by side.
        let ((mut json, in_file), written): ((String, Option<crate::sourcemap::Builder>), Vec<String>) = if ranges.len() <= 1 {
            let mut numbering = numbering;
            let written = ranges.iter().map(|r| {
                let mut part = trace(r, NONE);
                let start = self.number(&mut part, &mut numbering);
                part.segments.write(start.encoder, &start.sources, &start.names)
            });
            let written = written.collect();
            (head(numbering, ahead, file, room), written)
        } else {
            let mut numbering = numbering;
            let traced = crate::par::map(ranges.len(), |i| trace(&ranges[i], NONE));
            let starts: Vec<_> = traced
                .into_iter()
                .zip(&ranges)
                .map(|(mut part, range)| {
                    // Everything a replacement wrote answers to where the replaced text began; once is enough.
                    if part.first_replacement != NONE && part.first_replacement == numbering.last_replacement {
                        part = trace(range, numbering.last_replacement);
                    }
                    let start = self.number(&mut part, &mut numbering);
                    std::sync::Mutex::new(Some((part, start)))
                })
                .collect();
            let write = |i: usize| {
                let (part, start) = starts[i].lock().expect("a range").take().expect("each range is written once");
                part.segments.write(start.encoder, &start.sources, &start.names)
            };
            let (head, written) = crate::par::join(move || head(numbering, ahead, file, room), || crate::par::map(starts.len(), write));
            (head, written)
        };
        // Each part goes to the file as it is: to put them together first takes as much memory again.
        let to = options.map_file.as_ref().filter(|_| in_file.is_some());
        let all = || std::iter::once(json.as_str()).chain(written.iter().map(String::as_str)).chain(std::iter::once("\"}"));
        if to.is_some_and(|to| all().all(|part| to.write(part.as_bytes()).is_ok())) {
            to.expect("a map file").done();
            json = String::new();
        } else {
            if let Some(builder) = in_file {
                // The disk is full, or the like: whoever writes the map says so.
                json.insert_str(0, &builder.sources_part(file, 0));
            }
            for text in written {
                json.push_str(&text);
            }
            json.push_str("\"}");
        }
        if timing {
            eprintln!("  trace and write segments: {:.1} ms", tracing.elapsed().as_secs_f64() * 1000.0);
        }
        json
    }

    /// Gives the sources and names of a range their places in the map.
    /// A range lists them in the order it first uses them, so the lists are numbered and the segments are not looked at one by one.
    /// Returns what the segments of the range are written with.
    fn number<'m>(&'m self, part: &mut Traced<'m>, all: &mut Numbering<'m, '_>) -> Start {
        if part.last_replacement != NONE {
            all.last_replacement = part.last_replacement;
        }
        let Numbering { escaped, shown: paths, builder, source_index, encoder, .. } = all;
        let sources = std::mem::take(&mut part.sources).into_iter().map(|(key, shown, content)| {
            // A source another range met first keeps its place.
            *source_index.entry(key).or_insert_with(|| {
                let shown = if key.1 == u32::MAX { paths.get(&key.0).cloned().unwrap_or_default() } else { shown };
                let content = match content {
                    SourceText::None => None,
                    SourceText::Module(id) => match escaped.remove(&(id.index() as u32)) {
                        Some(ready) => return builder.add_source_escaped(shown, ready),
                        None => Some(std::borrow::Cow::Borrowed(self.graph.module(id).source.as_str())),
                    },
                    SourceText::Given(text) => text.map(std::borrow::Cow::Borrowed),
                };
                builder.add_source(shown, content)
            })
        });
        let sources: Vec<u32> = sources.collect();
        let names: Vec<u32> = std::mem::take(&mut part.names).into_iter().map(|n| builder.add_name(n)).collect();
        let end = part.segments.end(*encoder, &sources, &names);
        Start { encoder: std::mem::replace(encoder, end), sources, names }
    }

    /// How the body of a big CommonJS module can be cut for the minifier: the statements it holds are boundaries it can take
    /// pieces between. A module that is one function called at once (`var ts = {}; ((module) => { ... })(...)`) is cut inside that
    /// function. `None` when the module is small, is not made of statements that stand alone, or has edits where a cut would fall.
    fn nest_plan(&self, module: &Module, edits: &[Edit]) -> Option<std::sync::Arc<Nest>> {
        // The least size worth it: a smaller module costs more in names shared out than it gains. (`RATHKIT_NEST_BYTES` sets it,
        // for checking small programs; `RATHKIT_NEST=off` turns the cutting off.)
        let forced = std::env::var("RATHKIT_NEST_BYTES").ok().and_then(|v| v.parse::<usize>().ok());
        if !self.nesting || module.source.len() < forced.unwrap_or(NEST_BYTES) || std::env::var("RATHKIT_NEST").is_ok_and(|v| v == "off") {
            return None;
        }
        if !self.graph.keeps_modules {
            return self.nest_plan_anew(module, edits, forced).map(std::sync::Arc::new);
        }
        let spans: Vec<(u32, u32)> = edits.iter().map(|e| (e.start, e.end)).collect();
        let mut kept = module.memo.nest.lock().unwrap();
        if let Some((_, plan)) = kept.as_ref().filter(|(of, _)| *of == spans) {
            return plan.clone();
        }
        let plan = self.nest_plan_anew(module, edits, forced).map(std::sync::Arc::new);
        *kept = Some((spans, plan.clone()));
        plan
    }

    fn nest_plan_anew(&self, module: &Module, edits: &[Edit], forced: Option<usize>) -> Option<Nest> {
        let parsed = module.parsed.as_ref()?;
        let ast = &parsed.ast;
        let NodeKind::Program(list) = ast[ast.root].kind else { return None };
        let statements = ast.list(list);
        let start = if module.source.starts_with("#!") { module.source.find('\n').unwrap_or(module.source.len()) as u32 } else { 0 };
        let len = module.source.len() as u32;
        // The statement that is most of the module, if there is one.
        let biggest = statements.iter().max_by_key(|&&n| ast[n].span.end - ast[n].span.start).copied()?;
        let mut inner: Vec<NodeId> = statements.to_vec();
        let (mut from, mut to) = (start, len);
        if (ast[biggest].span.end - ast[biggest].span.start) as usize * 10 >= module.source.len() * 6 {
            // `(function () { ... })()` or `(() => { ... })()`: the statements of its block.
            let NodeKind::ExprStmt(mut call) = ast[biggest].kind else { return None };
            // `"production" !== process.env.NODE_ENV && (function () { ... })()`: what decides whether it runs is kept as text.
            while let NodeKind::Binary { right, .. } = ast[call].kind {
                call = right;
            }
            let NodeKind::Call { callee, .. } = ast[call].kind else { return None };
            let NodeKind::Function { body, .. } = ast[callee].kind else { return None };
            if ast[callee].has(flags::EXPR_BODY) {
                return None;
            }
            let NodeKind::Block(block) = ast[body].kind else { return None };
            inner = ast.list(block).to_vec();
            from = ast[body].span.start + 1;
            to = ast[body].span.end - 1;
        }
        if inner.len() < if forced.is_some() { 2 } else { 4 } {
            return None;
        }
        // What stays as text must be plain: no regular expression or template that its white space could change.
        let before = &module.source[start as usize..from as usize];
        let after = &module.source[to as usize..];
        if !crate::minify::plain_text(before) || !crate::minify::plain_text(after) {
            return None;
        }
        // An edit inside the text kept as it is, or one a cut would fall in or on the edge of, would be written twice or not at all.
        let touches = |a: u32, b: u32| edits.iter().any(|e| e.start < b && e.end > a);
        if (from > start && touches(start, from)) || (to < len && touches(to, len)) {
            return None;
        }
        let mut sorted: Vec<(u32, u32)> = edits.iter().map(|e| (e.start, e.end)).collect();
        sorted.sort_unstable();
        let mut reach: Vec<u32> = Vec::with_capacity(sorted.len());
        let mut top = 0;
        for &(_, end) in &sorted {
            top = top.max(end);
            reach.push(top);
        }
        let safe = |at: u32| {
            let before_at = sorted.partition_point(|e| e.0 < at);
            let straddles = before_at > 0 && reach[before_at - 1] > at;
            let on_edge = sorted[before_at..].iter().take_while(|e| e.0 == at).any(|e| e.1 == at);
            !straddles && !on_edge
        };
        // Boundaries after the statements (the minifier groups them, and moves functions from one group to another).
        // A function that is most of what one thread would have to do alone is cut as well (the type checker of TypeScript is two megabytes).
        // Its parameters must be plain names, and it must not be a generator or an async function: `yield` and `await` mean nothing in a piece.
        let cut_function = |n: NodeId| -> Option<InnerNest> {
            let NodeKind::Function { name: Some(_), params, body } = ast[n].kind else { return None };
            let span = ast[n].span;
            if ((span.end - span.start) as usize) < forced.unwrap_or(256 * 1024) || ast[n].has(flags::ASYNC) || ast[n].has(flags::GENERATOR) || ast[n].has(flags::EXPR_BODY) {
                return None;
            }
            let NodeKind::Block(block) = ast[body].kind else { return None };
            let list = ast.list(block);
            let params = ast.list(params);
            let directive = list.first().is_some_and(|&s| matches!(ast[s].kind, NodeKind::ExprStmt(_)) && ast[s].has(flags::DIRECTIVE));
            if list.len() < if forced.is_some() { 2 } else { 4 } || directive || params.iter().any(|&p| !matches!(ast[p].kind, NodeKind::BindingIdent(_))) {
                return None;
            }
            let (open, close) = (ast[body].span.start + 1, ast[body].span.end - 1);
            let plain = |a: u32, b: u32| crate::minify::plain_text(&module.source[a as usize..b as usize]);
            if touches(span.start, open) || touches(close, span.end) || !safe(span.start) || !safe(open) || !safe(close) || !safe(span.end) || !plain(span.start, open) || !plain(close, span.end) {
                return None;
            }
            let mut cuts = vec![open];
            let mut lone = Vec::with_capacity(list.len() + 1);
            let mut held = 0;
            for &s in list {
                held += 1;
                let end = ast[s].span.end;
                if end < close && safe(end) {
                    cuts.push(end);
                    lone.push(held == 1);
                    held = 0;
                }
            }
            cuts.push(close);
            lone.push(held == 1);
            Some(InnerNest { prefix: (span.start, open), cuts, suffix: (close, span.end), lone, params: params.len() })
        };
        let mut cuts = vec![from];
        let mut functions = Vec::new();
        let mut lone = Vec::with_capacity(inner.len() + 1);
        let mut held = 0;
        for &n in &inner {
            let (start, end) = (ast[n].span.start, ast[n].span.end);
            if let Some(function) = cut_function(n) {
                if start > cuts[cuts.len() - 1] {
                    cuts.push(start);
                    lone.push(held == 1);
                }
                held = 0;
                functions.push(function);
            }
            held += 1;
            if end < to && safe(end) {
                cuts.push(end);
                lone.push(held == 1);
                held = 0;
            }
        }
        cuts.push(to);
        lone.push(held == 1);
        Some(Nest { prefix: (start, from), cuts, suffix: (to, len), lone, inner: functions })
    }

    /// What is worked out once about each module a chunk holds, by module number, beside the minifier and not by every range of the trace:
    /// where its lines begin, the map that came with it if it has one, and the path the map shows. With the minifier running this is the work of
    /// one thread: it is done long before the minifier, which more threads would only slow down.
    fn index_sources(&self, ids: &[u32], options: &Options, alone: bool) -> (crate::fxhash::FastMap<u32, std::sync::Arc<crate::sourcemap::Lines>>, crate::fxhash::FastMap<u32, Option<std::sync::Arc<crate::sourcemap::Input>>>, crate::fxhash::FastMap<u32, String>) {
        let one = |k: usize| {
            let module = &self.graph.modules[ids[k] as usize];
            (self.lines.get(&ids[k]).cloned().unwrap_or_else(|| std::sync::Arc::new(crate::sourcemap::Lines::new(&module.source))), shown_path(module, options))
        };
        let bytes: usize = ids.iter().map(|&i| self.graph.modules[i as usize].source.len()).sum();
        let made: Vec<_> = if alone && crate::par::worth_it(ids.len(), bytes) { crate::par::map(ids.len(), one) } else { (0..ids.len()).map(one).collect() };
        let mut lines = crate::fxhash::FastMap::default();
        let mut inputs = crate::fxhash::FastMap::default();
        let mut shown = crate::fxhash::FastMap::default();
        for (&i, (l, path)) in ids.iter().zip(made) {
            lines.insert(i, l);
            shown.insert(i, path);
        }
        // Most modules have no map of their own. One that has costs many times what the rest here does: the map is another file, to be read and parsed.
        // Where a whole package has them that is more than the minifier does, so it is shared out.
        let input = |i: u32| {
            let module = &self.graph.modules[i as usize];
            crate::sourcemap::Input::find(&module.path, &module.source).map(std::sync::Arc::new)
        };
        let mapped: Vec<u32> = ids.iter().copied().filter(|&i| crate::sourcemap::Input::is_named(&self.graph.modules[i as usize].source)).collect();
        inputs.extend(ids.iter().map(|&i| (i, None)));
        if mapped.len() < 8 {
            inputs.extend(mapped.iter().map(|&i| (i, input(i))));
        } else {
            inputs.extend(mapped.iter().copied().zip(crate::par::map(mapped.len(), |k| input(mapped[k]))));
        }
        (lines, inputs, shown)
    }

    /// The texts of the modules a chunk holds, escaped for a map's `sourcesContent`, by module number.
    fn escape_sources(&self, ids: &[u32]) -> crate::fxhash::FastMap<u32, String> {
        let texts: Vec<&str> = ids.iter().map(|&i| self.graph.modules[i as usize].text()).collect();
        ids.iter().copied().zip(crate::sourcemap::escape_texts(&texts)).collect()
    }

    /// The first part of a map whose sources are the modules of `spans` in the order they come, and which those are (as `Traced::sources` says it).
    fn sources_in_order(&self, file: &str, spans: &[Span], marks: &[Mark], options: &Options, room: usize, to_file: Option<&crate::mapfile::MapFile>) -> Ahead<'a> {
        let mut builder = crate::sourcemap::Builder::default();
        let (mut keys, mut met) = (Vec::new(), vec![false; self.graph.modules.len()]);
        for span in spans {
            let id = marks[span.mark].module;
            if !std::mem::replace(&mut met[id.index()], true) {
                let module = self.graph.module(id);
                builder.add_source(shown_path(module, options), Some(std::borrow::Cow::Borrowed(module.text())));
                keys.push((id.index() as u32, u32::MAX));
            }
        }
        let in_file = to_file.is_some_and(|to| builder.stream_sources(file, |part| to.write(part)).is_ok());
        let json = (!in_file).then(|| builder.sources_part(file, room));
        Ahead { keys, builder, json }
    }

    /// Where each anchor of one range came from, without numbering anything yet. `written`: the replacement that has its segment already, or `NONE`.
    #[allow(clippy::too_many_arguments)]
    fn trace<'m>(&'m self, anchors: &[(u32, &[crate::minify::Anchor])], written: u32, code: &str, spans: &[Span], marks: &[Mark], options: &Options, mut generated: crate::sourcemap::Positions, prep: (&'m crate::fxhash::FastMap<u32, std::sync::Arc<crate::sourcemap::Lines>>, &'m crate::fxhash::FastMap<u32, Option<std::sync::Arc<crate::sourcemap::Input>>>)) -> Traced<'m> {
        let (lines, inputs) = prep;
        // What is known about each module once it has been met.
        struct Known<'m> {
            positions: crate::sourcemap::Positions<'m>,
            input: Option<&'m crate::sourcemap::Input>,
            /// Its place in `Traced::sources`, when it has no map of its own.
            slot: Option<u32>,
        }
        let mut known: Vec<Option<Known>> = (0..self.graph.modules.len()).map(|_| None).collect();
        let segments = crate::sourcemap::Stretch::with_capacity(anchors.iter().map(|(_, list)| list.len()).sum());
        let mut out = Traced { segments, first_replacement: NONE, last_replacement: NONE, ..Traced::default() };
        let Some(first) = anchors.first().and_then(|(_, list)| list.first()) else {
            return out;
        };
        let mut at = spans.partition_point(|s| s.end <= first.inp);
        let mut last_replacement = written;
        // A map that came with a module may list anything as a name.
        let mut odd = false;
        for anchor in anchors.iter().flat_map(|&(by, list)| list.iter().map(move |a| a.moved(by))) {
            // Code that is written elsewhere than it stood (a value at the read of its name) goes back in the text.
            if at > 0 && spans[at - 1].end > anchor.inp {
                at = spans.partition_point(|s| s.end <= anchor.inp);
            }
            while at < spans.len() && spans[at].end <= anchor.inp {
                at += 1;
            }
            let span = spans.get(at).filter(|s| s.start <= anchor.inp);
            // A call of a name now written `(0, x.y)`: engines say of such a call that it is at the `(` of its arguments. Without a place of its
            // own, that is where the name is, as it was for the call in the source.
            let out_at = anchor.out as usize;
            if at > 0 && out_at > 0 && code.as_bytes()[out_at - 1..].starts_with(b")(") && span.is_some_and(|s| !s.replacement && s.start == anchor.inp) && spans[at - 1].replacement && spans[at - 1].end == anchor.inp {
                continue;
            }
            let (line, column) = generated.at(anchor.out);
            let Some(span) = span else {
                out.segments.add(line, column, None);
                continue;
            };
            let mark = marks[span.mark];
            let module = self.graph.module(mark.module);
            let offset = if span.replacement {
                if last_replacement == at as u32 {
                    continue;
                }
                last_replacement = at as u32;
                out.last_replacement = last_replacement;
                if out.first_replacement == NONE {
                    out.first_replacement = last_replacement;
                }
                mark.start
            } else {
                mark.start + (anchor.inp - span.start)
            };
            let state = known[mark.module.index()].get_or_insert_with(|| Known {
                positions: match lines.get(&(mark.module.index() as u32)) {
                    Some(shared) => crate::sourcemap::Positions::with_lines(&module.source, shared.clone()),
                    None => crate::sourcemap::Positions::new(&module.source),
                },
                // A file that was itself built from other files says so in its own map.
                input: inputs.get(&(mark.module.index() as u32)).expect("every module with a mark was indexed").as_deref(),
                slot: None,
            });
            let (origin_line, origin_column) = state.positions.at(offset);
            // A name is worth recording when an identifier is written differently than in the source.
            let was = if span.replacement { module.source.get(mark.start as usize..mark.end as usize) } else { module.source.get(offset as usize..(offset + anchor.in_len) as usize) };
            let now = &code[anchor.out as usize..(anchor.out + anchor.out_len) as usize];
            // Its place among the names, when it is listed already: a listed name was looked at when it was, so one search tells both.
            let mut listed = None;
            let mut name = match was {
                Some(was) if was != now && is_identifier_name(now) => {
                    listed = out.name_keys.get(was).copied();
                    (!odd && listed.is_some() || is_identifier_name(was)).then_some(was)
                }
                _ => None,
            };
            let (source, line_in, column_in) = match state.input {
                Some(input) => {
                    let Some(hit) = input.lookup(origin_line, origin_column).filter(|h| h.source != u32::MAX) else {
                        out.segments.add(line, column, None);
                        continue;
                    };
                    if let Some(n) = hit.name {
                        let written = input.names.get(n as usize).map_or("", |n| n.as_str());
                        name = (written != now).then_some(written);
                        listed = None;
                    odd |= !is_identifier_name(written);
                    }
                    let key = (mark.module.index() as u32, hit.source);
                    let slot = *out.keys.entry(key).or_insert_with(|| {
                        let (path, content) = input.sources.get(hit.source as usize).map_or(("", None), |(path, content)| (path.as_str(), content.as_deref()));
                        let shown = match &options.map_base {
                            Some(base) => crate::sourcemap::relative(base, std::path::Path::new(path)),
                            None => path.to_string(),
                        };
                        out.sources.push((key, shown, SourceText::Given(content.filter(|_| options.sources_content))));
                        out.sources.len() as u32 - 1
                    });
                    (slot, hit.line, hit.origin_column)
                }
                None => {
                    let slot = *state.slot.get_or_insert_with(|| {
                        let key = (mark.module.index() as u32, u32::MAX);
                        out.sources.push((key, String::new(), if options.sources_content { SourceText::Module(mark.module) } else { SourceText::None }));
                        out.sources.len() as u32 - 1
                    });
                    (slot, origin_line, origin_column)
                }
            };
            let name = name.map(|n| {
                listed.or_else(|| out.name_keys.get(n).copied()).unwrap_or_else(|| {
                    out.names.push(n);
                    out.name_keys.insert(n, out.names.len() as u32 - 1);
                    out.names.len() as u32 - 1
                })
            });
            out.segments.add(line, column, Some(crate::sourcemap::Origin { source, line: line_in, column: column_in, name }));
        }
        out
    }

    /// The CommonJS and JSON modules that `import()` loads and nothing else does before: each gets a chunk of its own, like an ES module. One
    /// that an entry has anyway (it imports or requires it, itself or through others) stays in the entry's chunk, where nothing waits for it.
    fn find_apart(&self) -> HashSet<ModuleId> {
        let graph = self.graph;
        let mut lazy: HashSet<ModuleId> = HashSet::default();
        if !self.splitting || self.registry || self.preserve || self.federation.is_some() {
            return lazy;
        }
        let edges = |id: ModuleId| {
            let module = graph.module(id);
            module.record.requests.iter().zip(&module.edges).filter_map(|(request, edge)| if let Edge::Module(target) = edge { Some((request.kind, *target)) } else { None })
        };
        for module in graph.modules.iter().filter(|m| self.included(m.id)) {
            lazy.extend(edges(module.id).filter(|&(kind, t)| kind == RequestKind::Dynamic && graph.module(t).kind != ModuleKind::Esm && self.included(t)).map(|(_, t)| t));
        }
        if lazy.is_empty() {
            return lazy;
        }
        let mut seen: HashSet<ModuleId> = HashSet::default();
        let mut stack = graph.entries.clone();
        while let Some(id) = stack.pop() {
            if seen.insert(id) {
                lazy.remove(&id);
                stack.extend(edges(id).filter(|&(kind, t)| kind != RequestKind::Dynamic && self.included(t)).map(|(_, t)| t));
                stack.extend(self.bound_modules(id));
            }
        }
        lazy
    }

    /// Entries, and with splitting every module that `import()` loads into a chunk of its own.
    fn roots(&self) -> Vec<ModuleId> {
        let graph = self.graph;
        let mut roots = graph.entries.clone();
        if self.splitting {
            let mut dynamic: Vec<ModuleId> = Vec::new();
            for module in &graph.modules {
                if !self.included(module.id) {
                    continue;
                }
                for (request, edge) in module.record.requests.iter().zip(&module.edges) {
                    if let (Edge::Module(target), RequestKind::Dynamic) = (edge, request.kind) {
                        if self.starts_chunk(request.kind, *target) && self.included(*target) && !roots.contains(target) && !dynamic.contains(target) {
                            dynamic.push(*target);
                        }
                    }
                }
            }
            dynamic.sort();
            roots.extend(dynamic);
        }
        roots
    }

    fn single_plan(&self) -> ChunkPlan {
        let graph = self.graph;
        let modules: Vec<ModuleId> = graph.modules.iter().filter(|m| self.included(m.id)).map(|m| m.id).collect();
        let mut of_module = vec![None; graph.modules.len()];
        for m in &modules {
            of_module[m.index()] = Some(0);
        }
        let root_chunk = graph.entries.iter().map(|&e| (e, 0)).collect();
        // Without a name of its own the file is `bundle.js`, and `--entry-names` names it as it names the entry's file with splitting: `[name]` is
        // the name of the one entry (several entries share the file, so there it stays `bundle`).
        let base = match graph.entries.as_slice() {
            [_] if !self.single_given && self.entry_bases.first().is_some_and(Option::is_some) => self.entry_bases[0].clone().expect("a name"),
            [only] if !self.single_given => graph.module(*only).path.file_stem().map(|s| s.to_string_lossy().into_owned()).filter(|s| !s.is_empty() && !s.contains(['/', '\\'])).unwrap_or_else(|| "bundle".to_string()),
            _ => "bundle".to_string(),
        };
        ChunkPlan { chunks: vec![Chunk { file: self.single_name.clone(), modules, roots: graph.entries.clone(), base, given: self.single_given, is_entry: true, group: None }], of_module, root_chunk }
    }

    /// `--preserve-modules`: every module is a file of its own, named by where its source is (from the folder the sources share). The
    /// modules that are roots (the project's own) carry their exports; a file that only re-exports has a file too, with nothing but the
    /// links to the files its names are in.
    fn preserve_plan(&self, roots: &[ModuleId], options: &Options) -> ChunkPlan {
        let graph = self.graph;
        let is_script = |ext: &str| matches!(ext, "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts");
        let in_modules = |path: &std::path::Path| path.components().any(|c| c.as_os_str() == "node_modules");
        let root_dir: std::path::PathBuf = match &self.preserve_root {
            Some(dir) => dir.clone(),
            None => {
                let mut common: Option<std::path::PathBuf> = None;
                for &r in roots {
                    let path = &graph.module(r).path;
                    if in_modules(path) || !path.is_absolute() {
                        continue;
                    }
                    let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                    common = Some(match common {
                        None => dir,
                        Some(c) => c.components().zip(dir.components()).take_while(|(a, b)| a == b).map(|(a, _)| a).collect(),
                    });
                }
                common.unwrap_or_default()
            }
        };
        let extension = self.out_extension(".js");
        let mut used: HashSet<String> = HashSet::default();
        let mut chunks: Vec<Chunk> = Vec::new();
        let mut of_module = vec![None; graph.modules.len()];
        let mut root_chunk = HashMap::default();
        let name_of = |id: ModuleId, used: &mut HashSet<String>| -> String {
            let path = &graph.module(id).path;
            // (How a module is to be loaded is part of its name in the build: it is long, and says nothing to who reads the output.)
            let clean = |text: &str| text.split_once("__rk=").map_or(text, |(before, _)| before.trim_end_matches(['?', '&'])).chars().map(|c| if c.is_control() || "\"#$%&*+,:;<=>?[]^`{|}\\".contains(c) { '_' } else { c }).collect::<String>();
            let relative: String = match path.strip_prefix(&root_dir) {
                Ok(rest) if !in_modules(path) && path.is_absolute() => rest.components().map(|c| clean(&c.as_os_str().to_string_lossy())).collect::<Vec<_>>().join("/"),
                _ => {
                    let parts: Vec<String> = path.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                    match parts.iter().rposition(|p| p == "node_modules") {
                        Some(at) => std::iter::once("_deps".to_string()).chain(parts[at + 1..].iter().map(|p| clean(p))).collect::<Vec<_>>().join("/"),
                        None => format!("_external/{}", clean(&parts.last().cloned().unwrap_or_else(|| "module".to_string()))),
                    }
                }
            };
            let (stem, ext) = match relative.rsplit_once('.') {
                Some((stem, ext)) if !stem.is_empty() && !stem.ends_with('/') => (stem.to_string(), ext.to_ascii_lowercase()),
                _ => (relative.clone(), String::new()),
            };
            // A source that is not a script (JSON) keeps its extension in the name: `data.json.js`.
            let base = if is_script(&ext) || ext.is_empty() { stem } else { format!("{stem}.{ext}") };
            // (`Counter.vue` is `Counter.js` when no script of that name is beside it.)
            let base = match base.rsplit_once('.') {
                Some((short, _)) if options.short_files && !is_script(&ext) && !ext.is_empty() && !used.contains(&format!("{short}{extension}")) => short.to_string(),
                _ => base,
            };
            let mut name = format!("{base}{extension}");
            let mut counter = 2;
            while !used.insert(name.clone()) {
                name = format!("{base}-{counter}{extension}");
                counter += 1;
            }
            name
        };
        // Roots first (the entries asked for, then the rest of the project), so their names are the plain ones.
        let mut order: Vec<ModuleId> = roots.to_vec();
        order.extend(graph.modules.iter().map(|m| m.id).filter(|id| !roots.contains(id)));
        for id in order {
            let own = self.included(id);
            let root = roots.contains(&id);
            if !own && !root {
                continue;
            }
            let file = name_of(id, &mut used);
            let base = file.rsplit_once('/').map_or(file.as_str(), |(_, b)| b).rsplit_once('.').map_or(file.as_str(), |(b, _)| b).to_string();
            chunks.push(Chunk { file, modules: if own { vec![id] } else { Vec::new() }, roots: if root { vec![id] } else { Vec::new() }, base, given: true, is_entry: false, group: None });
            let index = chunks.len() - 1;
            if own {
                of_module[id.index()] = Some(index);
            }
            if root {
                root_chunk.insert(id, index);
            }
        }
        for (index, chunk) in chunks.iter_mut().enumerate() {
            chunk.is_entry = chunk.roots.first().is_some_and(|r| roots.iter().position(|x| x == r).is_some_and(|i| i < self.preserve_entries));
            let _ = index;
        }
        ChunkPlan { chunks, of_module, root_chunk }
    }

    /// Groups modules by which roots can reach them: modules reachable from exactly the same
    /// roots share a chunk, so a module used by two entries is in a chunk of its own.
    fn split_plan(&self, roots: &[ModuleId], dropped: &HashSet<usize>) -> ChunkPlan {
        let graph = self.graph;
        let words = roots.len().div_ceil(64).max(1);
        let mut reach: Vec<Vec<u64>> = vec![vec![0; words]; graph.modules.len()];
        // Modules that share a file count as one: the first of them.
        let place_of = |index: usize| self.joined.members.get(&roots[index]).and_then(|(first, _)| roots.iter().position(|root| root == first)).unwrap_or(index);
        for (index, &root) in roots.iter().enumerate() {
            let index = place_of(index);
            let mut stack = vec![root];
            // What the root exports may be declared in a module it reaches only through files of re-exports.
            if graph.module(root).kind == ModuleKind::Esm {
                stack.extend(self.linked.exports(graph, root).iter().filter_map(|(_, binding)| self.binding_module(binding)));
                stack.extend(self.starred_commonjs(root));
            }
            while let Some(id) = stack.pop() {
                let bits = &mut reach[id.index()];
                if bits[index / 64] >> (index % 64) & 1 == 1 {
                    continue;
                }
                bits[index / 64] |= 1 << (index % 64);
                stack.extend(self.loaded_with(id));
            }
        }
        let grouped = self.assign_groups(roots, &reach, dropped);
        // Modules reachable from exactly the same roots share a chunk; a module a group took goes to the chunk of the group instead
        // (one chunk for a named group, one for each set of roots for an unnamed one).
        let mut by_signature: std::collections::BTreeMap<(Option<usize>, Vec<u64>), usize> = std::collections::BTreeMap::new();
        let mut chunks: Vec<Chunk> = Vec::new();
        let mut of_module = vec![None; graph.modules.len()];
        let mut signatures: Vec<Vec<u64>> = Vec::new();
        for module in &graph.modules {
            let bits = &reach[module.id.index()];
            if !self.included(module.id) || bits.iter().all(|w| *w == 0) {
                continue;
            }
            let (group, key_bits) = match &grouped[module.id.index()] {
                Some((g, true)) => (Some(*g), Vec::new()),
                Some((g, false)) => (Some(*g), bits.clone()),
                None => (None, bits.clone()),
            };
            let index = *by_signature.entry((group, key_bits)).or_insert_with(|| {
                chunks.push(Chunk { file: String::new(), modules: Vec::new(), roots: Vec::new(), base: String::new(), given: false, is_entry: false, group });
                // A chunk of a group holds no root, so it is never a root's own: all bits set keeps it from looking like one.
                signatures.push(if group.is_some() { vec![u64::MAX; bits.len()] } else { bits.clone() });
                chunks.len() - 1
            });
            chunks[index].modules.push(module.id);
            of_module[module.id.index()] = Some(index);
        }
        // A root whose chunk is reached by no other root carries its exports itself; otherwise
        // it gets a thin file of its own that re-exports from the shared chunks.
        let mut root_chunk = HashMap::default();
        let popcount = |bits: &[u64]| bits.iter().map(|w| w.count_ones()).sum::<u32>();
        for (index, &root) in roots.iter().enumerate() {
            let joined = self.joined.members.contains_key(&root);
            let index = place_of(index);
            let own = of_module[root.index()].filter(|_| !joined).or_else(|| signatures.iter().position(|bits| joined && popcount(bits) == 1 && bits[index / 64] >> (index % 64) & 1 == 1));
            let shared = self.joined.members.get(&root).and_then(|(first, _)| root_chunk.get(first).copied());
            let exclusive = shared.or_else(|| own.filter(|&c| popcount(&signatures[c]) == 1 && signatures[c][index / 64] >> (index % 64) & 1 == 1 || chunks[c].group.is_some() && graph.entries.as_slice() == [root]));
            let chunk = match exclusive {
                Some(c) => c,
                None => {
                    chunks.push(Chunk { file: String::new(), modules: Vec::new(), roots: Vec::new(), base: String::new(), given: false, is_entry: false, group: None });
                    chunks.len() - 1
                }
            };
            chunks[chunk].roots.push(root);
            root_chunk.insert(root, chunk);
        }
        // File names: entries by their own name, the rest by a hash of their contents' paths.
        let mut used: HashSet<String> = HashSet::default();
        let entry_count = graph.entries.len();
        let order_of_root: HashMap<ModuleId, usize> = roots.iter().enumerate().map(|(i, &r)| (r, i)).collect();
        // The chunks of groups are named last, so a name a group asks for never takes the file name of an entry.
        let mut naming: Vec<usize> = (0..chunks.len()).collect();
        naming.sort_by_key(|&c| chunks[c].group.is_some() && chunks[c].roots.is_empty());
        for chunk_index in naming {
            let chunk = &mut chunks[chunk_index];
            // A virtual module's id (`\0virtual:x`) is not a file name; characters a file name cannot hold are replaced.
            let stem = |id: ModuleId| file_stem(graph, id);
            let mut hash: u64 = 0xcbf29ce484222325;
            let hashed: Vec<ModuleId> = if chunk.modules.is_empty() { chunk.roots.clone() } else { chunk.modules.clone() };
            for id in &hashed {
                for b in graph.module(*id).path.to_string_lossy().bytes() {
                    hash = (hash ^ b as u64).wrapping_mul(0x100000001b3);
                }
            }
            let digest = digits(hash, 8);
            let mut ext = ".js";
            let group_stem = chunk.group.filter(|_| chunk.roots.is_empty()).map(|g| {
                let group = &self.module_groups.groups[g];
                let clean = |text: &str| text.chars().map(|c| if c.is_control() || "\"#$%&*+,:;<=>?[]^`{|}\\/".contains(c) { '_' } else { c }).collect::<String>();
                match &group.name {
                    Some(name) => (clean(name), clean(name)),
                    None => (format!("{}-{digest}", clean(&group.key)), clean(&group.key)),
                }
            });
            let (base, name_base, given, is_entry) = match (&group_stem, chunk.roots.first()) {
                (Some((file, name)), _) => (file.clone(), name.clone(), false, false),
                (None, first) => match first {
                Some(&root) if order_of_root[&root] < entry_count => match self.entry_names.get(order_of_root[&root]).and_then(|n| n.as_deref()) {
                    Some(given) if given.ends_with(".mjs") => {
                        ext = ".mjs";
                        let b = given[..given.len() - 4].to_string();
                        (b.clone(), b, true, true)
                    }
                    Some(given) => {
                        let b = given.strip_suffix(".js").unwrap_or(given).to_string();
                        (b.clone(), b, true, true)
                    }
                    None => {
                        let b = self.entry_bases.get(order_of_root[&root]).cloned().flatten().unwrap_or_else(|| stem(root));
                        (b.clone(), b, false, true)
                    }
                },
                Some(&root) => (format!("{}-{digest}", stem(root)), stem(root), false, false),
                None => (format!("chunk-{digest}"), "chunk".to_string(), false, false),
                },
            };
            chunk.base = name_base;
            chunk.given = given;
            chunk.is_entry = is_entry;
            let mut name = format!("{base}{ext}");
            let mut counter = 2;
            while !used.insert(name.clone()) {
                name = format!("{base}-{counter}{ext}");
                counter += 1;
            }
            chunk.file = name;
        }
        ChunkPlan { chunks, of_module, root_chunk }
    }

    /// The modules that are loaded because `id` is: those it imports, and those that declare what it uses of a file of re-exports.
    fn loaded_with(&self, id: ModuleId) -> Vec<ModuleId> {
        let module = self.graph.module(id);
        let mut modules = self.bound_modules(id);
        for (request, edge) in module.record.requests.iter().zip(&module.edges) {
            // `import()` of an ES module starts a root of its own.
            if let Edge::Module(target) = edge {
                if !self.starts_chunk(request.kind, *target) && self.included(*target) {
                    modules.push(*target);
                }
            }
        }
        modules
    }

    /// The groups each module matches, with those of the modules that use it when groups take what their modules use.
    fn matching_groups(&self) -> Vec<Vec<usize>> {
        let graph = self.graph;
        let mut matching: Vec<Vec<usize>> = graph.modules.iter().map(|m| self.module_groups.matches.get(&m.path).cloned().unwrap_or_default()).collect();
        if self.module_groups.with_imports {
            let mut work: Vec<(ModuleId, usize)> = graph.modules.iter().filter(|m| self.included(m.id)).flat_map(|m| matching[m.id.index()].iter().map(move |&g| (m.id, g))).collect();
            let mut loaded: HashMap<ModuleId, Vec<ModuleId>> = HashMap::default();
            while let Some((id, group)) = work.pop() {
                for &target in loaded.entry(id).or_insert_with(|| self.loaded_with(id)).iter() {
                    let groups = &mut matching[target.index()];
                    if !groups.contains(&group) {
                        groups.push(group);
                        work.push((target, group));
                    }
                }
            }
        }
        matching
    }

    /// Which group takes each module: `Some((group, named))` (an unnamed group makes one chunk for each set of roots), or `None` for a
    /// module that stays in the chunk its roots make. A root is never taken (but see `take_all`). `chunks` decides which modules a group may take (reached
    /// by an entry without a dynamic `import()`, only by dynamic ones, or both), `min_chunks` counts the roots of those kinds that reach
    /// the module, the highest `priority` wins among the groups that match, and a group whose modules (in one chunk, when unnamed) total
    /// less than `min_size` takes none of them (the next group that matches may). `enforce` ignores both minimums.
    fn assign_groups(&self, roots: &[ModuleId], reach: &[Vec<u64>], dropped: &HashSet<usize>) -> Vec<Option<(usize, bool)>> {
        let graph = self.graph;
        let mut taken: Vec<Option<(usize, bool)>> = vec![None; graph.modules.len()];
        let groups = &self.module_groups.groups;
        if groups.is_empty() || self.module_groups.matches.is_empty() {
            return taken;
        }
        let matching = self.matching_groups();
        let entry_count = graph.entries.len().min(roots.len());
        let root_set: HashSet<ModuleId> = roots.iter().copied().collect();
        let count_in = |bits: &[u64], from: usize, to: usize| -> usize { (from..to).filter(|i| bits[i / 64] >> (i % 64) & 1 == 1).count() };
        // The modules each group could take: its test matched, and how the module is reached suits it.
        let mut candidates: Vec<(ModuleId, Vec<usize>)> = Vec::new();
        for module in &graph.modules {
            let id = module.id;
            let bits = &reach[id.index()];
            // (The only entry goes with what it loads at once, in a group that takes that: the file of the group is then the entry's.)
            let only_entry = self.module_groups.takes_entry && graph.entries.as_slice() == [id];
            let taken_too = only_entry || self.module_groups.take_all && !graph.entries.contains(&id) && count_in(bits, 0, roots.len()) > 1;
            if !self.included(id) || (root_set.contains(&id) && !taken_too) || bits.iter().all(|w| *w == 0) || (module.asset.is_some() && !self.module_groups.take_all) {
                continue;
            }
            let matching = &matching[id.index()];
            if matching.is_empty() {
                continue;
            }
            let (initial, deferred) = (count_in(bits, 0, entry_count), count_in(bits, entry_count, roots.len()));
            let mut eligible: Vec<usize> = matching.iter().copied().filter(|g| *g < groups.len() && !dropped.contains(g)).collect();
            eligible.retain(|&g| {
                let group = &groups[g];
                let (suits, count) = match group.chunks {
                    GroupChunks::Initial => (initial > 0, initial),
                    GroupChunks::Async => (initial == 0, deferred),
                    GroupChunks::All => (true, initial + deferred),
                };
                suits && (group.enforce || count >= group.min_chunks) && (!only_entry || group.chunks == GroupChunks::Initial && group.name.is_some())
            });
            if !eligible.is_empty() {
                eligible.sort_by_key(|&g| (std::cmp::Reverse(groups[g].priority), g));
                candidates.push((id, eligible));
            }
        }
        // A group (or a chunk of an unnamed one) that is too small is given up, and its modules go to their next choice.
        let mut refused: HashSet<(ModuleId, usize)> = HashSet::default();
        loop {
            let mut sizes: HashMap<(usize, Vec<u64>), (usize, Vec<ModuleId>)> = HashMap::default();
            for (id, eligible) in &candidates {
                let Some(&g) = eligible.iter().find(|g| !refused.contains(&(*id, **g))) else { continue };
                let key = if groups[g].name.is_some() { Vec::new() } else { reach[id.index()].clone() };
                let entry = sizes.entry((g, key)).or_insert((0, Vec::new()));
                entry.0 += graph.module(*id).source.len();
                entry.1.push(*id);
            }
            let mut changed = false;
            for ((g, _), (size, members)) in &sizes {
                if !groups[*g].enforce && *size < groups[*g].min_size {
                    for m in members {
                        changed |= refused.insert((*m, *g));
                    }
                }
            }
            if !changed {
                for (id, eligible) in &candidates {
                    if let Some(&g) = eligible.iter().find(|g| !refused.contains(&(*id, **g))) {
                        taken[id.index()] = Some((g, groups[g].name.is_some()));
                    }
                }
                return taken;
            }
        }
    }

    /// A cycle among the chunks that has a chunk of a group in it, as the group to give up (the first such chunk's), or `None`.
    fn group_in_cycle(&self, links: &ChunkLinks) -> Option<usize> {
        let n = self.plan.chunks.len();
        // 0: not seen, 1: on the path, 2: done.
        let mut state = vec![0u8; n];
        for start in 0..n {
            if state[start] != 0 {
                continue;
            }
            let mut path: Vec<(usize, usize)> = vec![(start, 0)];
            state[start] = 1;
            while let Some(&(node, next)) = path.last() {
                if next < links.deps[node].len() {
                    path.last_mut().unwrap().1 += 1;
                    let to = links.deps[node][next];
                    if state[to] == 1 {
                        let at = path.iter().position(|(c, _)| *c == to).unwrap_or(0);
                        if let Some(g) = path[at..].iter().find_map(|(c, _)| self.plan.chunks[*c].group) {
                            return Some(g);
                        }
                    } else if state[to] == 0 {
                        state[to] = 1;
                        path.push((to, 0));
                    }
                } else {
                    state[node] = 2;
                    path.pop();
                }
            }
        }
        None
    }

    /// The module a binding is declared in, if it is one of the bundle's (not an outside module).
    fn binding_module(&self, binding: &Binding) -> Option<ModuleId> {
        let module = match binding {
            Binding::Symbol { module, .. } | Binding::DefaultValue { module, .. } | Binding::CommonJs { module, .. } | Binding::Namespace(module) => *module,
            Binding::External { .. } => return None,
        };
        self.included(module).then_some(module)
    }

    /// The modules the imports of `id` are declared in. A file of re-exports that is left out of the output (it has nothing
    /// of its own to run) is passed over, and what it passes on is reached through the bindings.
    fn bound_modules(&self, id: ModuleId) -> Vec<ModuleId> {
        // Only imports that are used: one the shaker found no use for does not make the module it names part of the entry.
        let shaken = &self.shaken.modules[id.index()];
        let mut modules: Vec<ModuleId> = self.linked.links.imports[id.index()].iter().filter(|(symbol, _)| !shaken.demand_known || shaken.demanded.contains(symbol)).filter_map(|(_, b)| self.binding_module(b)).collect();
        // `import * as N from "pkg"` and `N.name`: the name is declared in a module that only files of re-exports (left out of the output)
        // connect to `pkg`, so the module that declares what is used is added here.
        for (part, live) in shaken.parts.iter().zip(&shaken.live) {
            if !live {
                continue;
            }
            for used in &part.uses {
                match used {
                    Use::Member(symbol, name) => {
                        if let Some(Binding::Namespace(target)) = self.linked.binding(id, *symbol) {
                            modules.extend(resolve_export(self.graph, *target, name).and_then(|b| self.binding_module(&b)));
                        }
                    }
                    Use::Has(symbol, name) if matches!(self.linked.binding(id, *symbol), Some(Binding::Namespace(t)) if crate::link::has_export(self.graph, *t, name).is_some()) => {}
                    Use::Path(symbol, names) => {
                        if let Some(Binding::Namespace(target)) = self.linked.binding(id, *symbol) {
                            modules.extend(crate::shake::follow_namespaces(self.graph, *target, names).and_then(|(b, _)| self.binding_module(&b)));
                        }
                    }
                    Use::Symbol(symbol) | Use::Has(symbol, _) => {
                        if let Some(Binding::Namespace(target)) = self.linked.binding(id, *symbol) {
                            modules.extend(self.linked.exports(self.graph, *target).iter().filter_map(|(_, binding)| self.binding_module(binding)));
                            modules.extend(self.starred_commonjs(*target));
                        }
                    }
                }
            }
        }
        modules
    }

    /// Whether loading `target` this way starts a chunk of its own: `import()` of an ES module, or of another that `find_apart` found.
    fn starts_chunk(&self, kind: RequestKind, target: ModuleId) -> bool {
        kind == RequestKind::Dynamic && (self.graph.module(target).kind == ModuleKind::Esm || self.apart.contains(&target)) && !self.joined.eager.contains(&target)
    }

    fn in_chunk(&self, module: ModuleId, chunk: usize) -> bool {
        self.plan.of_module[module.index()] == Some(chunk)
    }

    /// The chunk a name is defined in.
    fn key_home(&self, key: &Key) -> Option<usize> {
        match key {
            Key::Symbol(m, _) | Key::Default(m) | Key::Namespace(m) | Key::Require(m) | Key::Init(m) => self.plan.of_module[m.index()],
            Key::Export(root, _) => self.plan.root_chunk.get(root).copied(),
            Key::External(..) => None,
        }
    }

    /// Which names cross from one chunk to another, and which externals each chunk imports.
    fn chunk_links(&self, root_exports: &[(ModuleId, Vec<(String, Vec<Piece>)>)], order: &[Item]) -> ChunkLinks {
        let graph = self.graph;
        let n = self.plan.chunks.len();
        let mut used: HashMap<Key, std::collections::BTreeSet<usize>> = HashMap::default();
        for (key, referencers) in &self.key_refs {
            // Between the modules of one file nothing is linked: only what comes from outside it matters.
            if n == 1 && !matches!(key, Key::External(..)) {
                continue;
            }
            for r in referencers.iter().flatten() {
                if let Some(c) = self.plan.of_module[r.index()] {
                    used.entry(key.clone()).or_default().insert(c);
                }
            }
        }
        // What a root's exports and aliases refer to is used in the chunk that carries them.
        let keys_of = |pieces: &[Piece]| -> Vec<Key> { pieces.iter().filter_map(|p| if let Piece::Name(k) = p { Some(k.clone()) } else { None }).collect() };
        for (root, list) in root_exports {
            let Some(&c) = self.plan.root_chunk.get(root) else { continue };
            for (_, pieces) in list {
                for k in keys_of(pieces) {
                    used.entry(k).or_default().insert(c);
                }
            }
        }
        for (root, _, pieces) in &self.alias_values {
            let Some(&c) = self.plan.root_chunk.get(root) else { continue };
            for k in keys_of(pieces) {
                used.entry(k).or_default().insert(c);
            }
        }
        let mut links = ChunkLinks { imports: vec![std::collections::BTreeMap::new(); n], exports: vec![Vec::new(); n], externals: vec![Vec::new(); n], deps: vec![Vec::new(); n], short: HashMap::default() };
        for key in &self.keys {
            let Some(chunks) = used.get(key) else { continue };
            if matches!(key, Key::External(..)) {
                for &c in chunks {
                    links.externals[c].push(key.clone());
                }
                continue;
            }
            let Some(home) = self.key_home(key) else { continue };
            for &c in chunks {
                if c != home {
                    links.imports[c].entry(home).or_default().push(key.clone());
                    if !links.exports[home].contains(key) {
                        links.exports[home].push(key.clone());
                    }
                }
            }
        }
        // Which chunks must run first: the ones whose modules this chunk imports, and the
        // ones whose names it uses, in the order the original modules would have run.
        let mut position: HashMap<ModuleId, usize> = HashMap::default();
        for (i, item) in order.iter().enumerate() {
            let (Item::Run(m) | Item::RunLazy(m) | Item::RunCommonJs(m)) = item;
            position.entry(*m).or_insert(i);
        }
        let first: Vec<usize> = (0..n).map(|c| self.plan.chunks[c].modules.iter().filter_map(|m| position.get(m).copied()).min().unwrap_or(usize::MAX)).collect();
        for c in 0..n {
            let mut deps: std::collections::BTreeSet<usize> = links.imports[c].keys().copied().collect();
            let mut sources: Vec<ModuleId> = self.plan.chunks[c].modules.clone();
            // A file that only re-exports a root must also run everything the root needs.
            if self.plan.chunks[c].modules.is_empty() {
                for &root in &self.plan.chunks[c].roots {
                    let mut stack = vec![root];
                    let mut seen = HashSet::default();
                    while let Some(id) = stack.pop() {
                        if !seen.insert(id) {
                            continue;
                        }
                        sources.push(id);
                        // (Its own file first of all: when nobody reads the exports of an entry, nothing else names that file.)
                        deps.extend(self.plan.of_module[id.index()].filter(|&d| d != c));
                        stack.extend(self.bound_modules(id));
                        for (request, edge) in graph.module(id).record.requests.iter().zip(&graph.module(id).edges) {
                            if let Edge::Module(t) = edge {
                                if !self.starts_chunk(request.kind, *t) && self.included(*t) {
                                    stack.push(*t);
                                }
                            }
                        }
                    }
                }
            }
            for id in sources {
                for (request, edge) in graph.module(id).record.requests.iter().zip(&graph.module(id).edges) {
                    if let Edge::Module(t) = edge {
                        if let (false, Some(d)) = (self.starts_chunk(request.kind, *t), self.plan.of_module[t.index()]) {
                            if d != c {
                                deps.insert(d);
                            }
                        }
                    }
                }
            }
            let mut deps: Vec<usize> = deps.into_iter().collect();
            deps.sort_by_key(|&d| (first[d], d));
            links.deps[c] = deps;
        }
        links
    }

    /// Gives what the files of the build take from each other names of one or two letters: `export { t as a }` and `import { a as t }`, where the
    /// minifier has already made the names inside the files short. No name is one that an entry point or `import()` gives from the same file. What
    /// most files import gets the shortest.
    fn short_names(&self, links: &mut ChunkLinks, root_exports: &[(ModuleId, Vec<(String, Vec<Piece>)>)]) {
        for c in 0..links.exports.len() {
            let taken: HashSet<&str> = root_exports.iter().filter(|(root, _)| self.plan.root_chunk.get(root) == Some(&c)).flat_map(|(_, list)| list.iter().map(|(name, _)| name.as_str())).collect();
            let mut files: HashMap<&Key, usize> = HashMap::default();
            for key in links.imports.iter().filter_map(|from| from.get(&c)).flatten() {
                *files.entry(key).or_default() += 1;
            }
            let mut keys = links.exports[c].clone();
            keys.sort_by_key(|key| std::cmp::Reverse(files.get(key).copied()));
            let mut names = (0..).map(short_name).filter(|name| !taken.contains(name.as_str()) && !matches!(name.as_str(), "as" | "do" | "if" | "in" | "of"));
            for key in &keys {
                links.short.extend(names.next().map(|name| (key.clone(), name)));
            }
            // The lists are written in the order of the short names, in every file: the same text again and again.
            links.exports[c] = keys;
            let place: HashMap<Key, usize> = links.exports[c].iter().cloned().zip(0..).collect();
            for from in &mut links.imports {
                if let Some(keys) = from.get_mut(&c) {
                    keys.sort_by_key(|key| place.get(key).copied());
                }
            }
        }
    }

    /// Decides which ES modules run lazily: the ones `import()` or `require()` load, and
    /// everything they import. Returns the modules in that group that cannot be wrapped (they
    /// run at startup instead).
    fn compute_wrapped(&mut self) -> Vec<ModuleId> {
        let graph = self.graph;
        let mut group: Vec<ModuleId> = Vec::new();
        let mut stack: Vec<ModuleId> = Vec::new();
        for module in &graph.modules {
            if !self.included(module.id) {
                continue;
            }
            for (request, edge) in module.record.requests.iter().zip(&module.edges) {
                let lazy_edge = request.kind == RequestKind::Require || (request.kind == RequestKind::Dynamic && !self.splitting);
                let eager = |target: &ModuleId| request.kind == RequestKind::Dynamic && self.joined.eager.contains(target);
                if let Edge::Module(target) = edge {
                    if !lazy_edge && !eager(target) {
                        continue;
                    }
                    if graph.module(*target).kind == ModuleKind::Esm && self.included(*target) {
                        stack.push(*target);
                    }
                }
            }
        }
        while let Some(id) = stack.pop() {
            if group.contains(&id) {
                continue;
            }
            group.push(id);
            let module = graph.module(id);
            for (request, edge) in module.record.requests.iter().zip(&module.edges) {
                if let (Edge::Module(target), RequestKind::Static) = (edge, request.kind) {
                    if graph.module(*target).kind == ModuleKind::Esm && self.included(*target) {
                        stack.push(*target);
                    }
                }
            }
        }
        group.extend(self.joined.lazy.iter().copied().filter(|&id| graph.module(id).kind == ModuleKind::Esm && self.included(id)));
        group.sort();
        group.dedup();
        let mut forced = Vec::new();
        for id in group {
            let ok = matches!(self.code.get(&id), Some(Code::Esm(code)) if !code.has_tla && code.hoistable);
            if ok {
                self.wrapped.insert(id);
                self.helpers.esm = true;
                self.register(Key::Init(id), None);
                for first in self.lazy_first(id) {
                    if let Item::RunCommonJs(m) = first {
                        self.register(Key::Require(m), Some(id));
                    }
                }
            } else {
                forced.push(id);
            }
        }
        // (What starts a module may be in another file than the modules that need it started.)
        if self.splitting || self.preserve {
            let mut wrapped: Vec<ModuleId> = self.wrapped.iter().copied().collect();
            wrapped.sort();
            for id in wrapped {
                for first in self.lazy_first(id) {
                    if let Item::RunLazy(m) = first {
                        if self.wrapped.contains(&m) {
                            self.register(Key::Init(m), Some(id));
                        }
                    }
                }
            }
        }
        forced
    }

    // ---- ordering ------------------------------------------------------------------------

    /// What a module that starts lazily has to start before its own statements run: the modules it imports, in their order. One that was shaken
    /// out is walked through.
    fn lazy_first(&self, id: ModuleId) -> Vec<Item> {
        let graph = self.graph;
        let imports = |id: ModuleId| {
            let module = graph.module(id);
            module.record.requests.iter().zip(&module.edges).rev().filter_map(|(r, e)| if let (Edge::Module(t), RequestKind::Static) = (e, r.kind) { Some(*t) } else { None })
        };
        let (mut first, mut seen, mut stack) = (Vec::new(), vec![id], imports(id).collect::<Vec<_>>());
        while let Some(id) = stack.pop() {
            if seen.contains(&id) {
                continue;
            }
            seen.push(id);
            let module = graph.module(id);
            match module.kind {
                ModuleKind::Esm if !self.included(id) => stack.extend(imports(id)),
                ModuleKind::Esm => first.push(Item::RunLazy(id)),
                ModuleKind::CommonJs if self.included(id) && !module.path.starts_with(crate::federation::ROOT) => first.push(Item::RunCommonJs(id)),
                _ => {}
            }
        }
        first
    }

    /// Modules in the order they execute: each module after the ones it imports, as the
    /// specification orders them. Modules that were shaken out are walked through (their own
    /// imports may still matter) but not emitted.
    fn execution_order(&self, root_modules: &[ModuleId], forced: &[ModuleId]) -> Vec<Item> {
        let graph = self.graph;
        let mut order = Vec::new();
        let mut seen = vec![false; graph.modules.len()];
        // `import()` and `require()` edges are not followed: what they load runs when they do,
        // except modules that could not be wrapped, which run at startup.
        // Those that wait (top-level await) run before the entry points, which may `await import()` them at once and would find them
        // not yet run; the others follow the entry points.
        let waits = |id: &ModuleId| matches!(self.code.get(id), Some(Code::Esm(code)) if code.has_tla);
        let mut roots: Vec<ModuleId> = forced.iter().copied().filter(|id| waits(id)).collect();
        roots.extend_from_slice(root_modules);
        roots.extend(forced.iter().copied().filter(|id| !waits(id)));
        for root in roots {
            if seen[root.index()] {
                continue;
            }
            seen[root.index()] = true;
            // Iterative post-order walk over static imports.
            let mut stack: Vec<(ModuleId, usize)> = vec![(root, 0)];
            while let Some((id, next)) = stack.pop() {
                let module = graph.module(id);
                let mut child = None;
                let mut position = next;
                while position < module.edges.len() {
                    if let (Edge::Module(target), RequestKind::Static) = (&module.edges[position], module.record.requests[position].kind) {
                        if !seen[target.index()] {
                            child = Some(*target);
                            position += 1;
                            break;
                        }
                    }
                    position += 1;
                }
                match child {
                    Some(target) => {
                        stack.push((id, position));
                        seen[target.index()] = true;
                        stack.push((target, 0));
                    }
                    None => {
                        if self.included(id) {
                            match module.kind {
                                ModuleKind::Esm if self.wrapped.contains(&id) => order.push(Item::RunLazy(id)),
                                ModuleKind::Esm => order.push(Item::Run(id)),
                                // What a federated import returns is read where it is used, not when the module is first imported:
                                // it is not there before the runtime has loaded it.
                                ModuleKind::CommonJs if module.path.starts_with(crate::federation::ROOT) => {}
                                ModuleKind::CommonJs => order.push(Item::RunCommonJs(id)),
                                ModuleKind::Json => {}
                            }
                        }
                    }
                }
            }
        }
        order
    }

    // ---- scanning ------------------------------------------------------------------------

    fn note_open_stars(&mut self, id: ModuleId) {
        if self.open_stars.contains_key(&id) {
            return;
        }
        let stars: Vec<_> = crate::link::open_stars(self.graph, id)
            .into_iter()
            .map(|star| {
                let binding = match &star {
                    crate::link::OpenStar::CommonJs(m) => Binding::Namespace(*m),
                    crate::link::OpenStar::External(spec) => Binding::External { specifier: spec.clone(), name: ImportName::Namespace },
                };
                let pieces = self.binding_pieces(Some(id), &binding);
                (star, pieces)
            })
            .collect();
        self.open_stars.insert(id, stars);
    }

    /// The CommonJS modules that `module` has an `export *` of.
    fn starred_commonjs(&self, module: ModuleId) -> impl Iterator<Item = ModuleId> + use<'_, 'a> {
        crate::link::open_stars(self.graph, module).into_iter().filter_map(|star| if let crate::link::OpenStar::CommonJs(m) = star { Some(m) } else { None }).filter(|m| self.included(*m))
    }

    fn register(&mut self, key: Key, from: Option<ModuleId>) {
        use std::collections::hash_map::Entry;
        if let Some(journal) = &mut self.journal {
            journal.push((key.clone(), from));
        }
        match self.key_refs.entry(key) {
            Entry::Occupied(mut found) => {
                let refs = found.get_mut();
                if !refs.contains(&from) {
                    refs.push(from);
                }
            }
            Entry::Vacant(slot) => {
                let key = slot.key().clone();
                slot.insert(vec![from]);
                if let Key::Namespace(id) = key {
                    if self.graph.module(id).kind == ModuleKind::Esm {
                        self.pending_ns.push(id);
                    }
                }
                self.keys.push(key);
            }
        }
    }

    /// Whether `module` follows Node's rules for importing CommonJS: `.mjs` files and files in
    /// a package with `"type": "module"`. Elsewhere the `__esModule` convention applies, as
    /// in Babel and webpack.
    fn node_mode(&self, module: Option<ModuleId>) -> bool {
        let Some(id) = module else { return true };
        let m = self.graph.module(id);
        let name = m.path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
        // (The package speaks for its JavaScript and TypeScript files. What a plugin made of `App.vue` is not one that Node could run.)
        match name.split('?').next().unwrap_or_default().rsplit_once('.').map(|(_, extension)| extension) {
            Some("mjs") => true,
            Some("js" | "jsx" | "ts" | "tsx" | "mts") | None => m.package.as_ref().is_some_and(|p| p.is_module),
            _ => false,
        }
    }

    /// Whether the default import of an external follows `__esModule` in `from`. (An `import` that stays one is the engine's to answer.)
    fn marks_external(&self, from: Option<ModuleId>) -> bool {
        self.format != Format::Esm
            && match self.interop {
                Interop::Auto => self.marked_default || !self.node_mode(from),
                Interop::Default => false,
                Interop::Compat => true,
            }
    }

    /// The text that stands for `binding`, as seen from code in `from`.
    fn binding_pieces(&mut self, from: Option<ModuleId>, binding: &Binding) -> Vec<Piece> {
        // What a federated import reads follows the `__esModule` convention, as the other bundlers read it.
        let node = self.node_mode(from);
        let marked = self.marked_default;
        let flag_of = |graph: &Graph, module: ModuleId| if node && !marked && !graph.module(module).path.starts_with(crate::federation::ROOT) { ", 1)" } else { ")" };
        match binding {
            Binding::Symbol { module, symbol } => {
                let key = Key::Symbol(*module, *symbol);
                self.register(key.clone(), from);
                vec![Piece::Name(key)]
            }
            Binding::DefaultValue { module, .. } => {
                let key = Key::Default(*module);
                self.register(key.clone(), from);
                vec![Piece::Name(key)]
            }
            Binding::Namespace(module) => {
                if self.graph.module(*module).kind == ModuleKind::Esm {
                    let key = Key::Namespace(*module);
                    self.register(key.clone(), from);
                    vec![Piece::Name(key)]
                } else {
                    self.helpers.to_ns = true;
                    let key = Key::Require(*module);
                    self.register(key.clone(), from);
                    let flag = flag_of(self.graph, *module);
                    vec![Piece::Text("(__toNs(".into()), Piece::Name(key), Piece::Text(format!("(){flag})"))]
                }
            }
            Binding::CommonJs { module, name } => {
                let key = Key::Require(*module);
                self.register(key.clone(), from);
                let flag = flag_of(self.graph, *module);
                match name {
                    ImportName::Named(n) => {
                        let access = if is_identifier_name(n) { format!("().{n})") } else { format!("()[{}])", json_string(n)) };
                        vec![Piece::Text("(0, ".into()), Piece::Name(key), Piece::Text(access)]
                    }
                    ImportName::Default => {
                        self.helpers.to_default = true;
                        vec![Piece::Text("(__toDefault(".into()), Piece::Name(key), Piece::Text(format!("(){flag})"))]
                    }
                    ImportName::Namespace => {
                        self.helpers.to_ns = true;
                        vec![Piece::Text("(__toNs(".into()), Piece::Name(key), Piece::Text(format!("(){flag})"))]
                    }
                }
            }
            Binding::External { specifier, name } => {
                let ext = match name {
                    ImportName::Default => ExtName::Default { marked: self.marks_external(from) },
                    ImportName::Named(n) => ExtName::Named(n.clone()),
                    ImportName::Namespace => ExtName::Namespace { marked: self.marks_external(from) },
                };
                let key = Key::External(specifier.clone(), ext);
                self.register(key.clone(), from);
                vec![Piece::Name(key)]
            }
        }
    }

    /// A bundler with this one's settings and nothing collected, for scanning a module on another thread.
    /// The scans of the modules, and what was gathered while they were made, are not wanted any more: they are freed on another thread,
    /// as freeing a large program's one allocation at a time takes as long as writing some of the output.
    fn release_scans(&mut self) {
        let junk = (std::mem::take(&mut self.code), std::mem::take(&mut self.ns_entries), std::mem::take(&mut self.key_refs), std::mem::take(&mut self.keys));
        std::thread::spawn(move || drop(junk));
    }

    fn scan_fork(&self) -> Bundler<'a> {
        let mut fork = Bundler::new(self.graph, self.linked, self.shaken);
        fork.original_paths = self.original_paths;
        fork.browser = self.browser;
        fork.hot = self.hot;
        fork.registry = self.registry;
        fork.runner = self.runner;
        fork.react_refresh = self.react_refresh;
        fork.tla_possible = self.tla_possible;
        fork.out_extensions = self.out_extensions.clone();
        fork.target = self.target;
        fork.param_consts = self.param_consts.clone();
        fork.top_consts = self.top_consts.clone();
        fork.legacy = self.legacy;
        fork.cjs_exports = self.cjs_exports;
        fork.copied = self.copied.clone();
        fork.preserve = self.preserve;
        fork.preserve_root = self.preserve_root.clone();
        fork.preserve_entries = self.preserve_entries;
        fork.jsx_tags = self.jsx_tags.clone();
        fork.sheet_files = self.sheet_files.clone();
        fork.entry_names = self.entry_names.clone();
        fork.entry_bases = self.entry_bases.clone();
        fork.opens_files = self.opens_files;
        fork.format = self.format;
        fork.global_name = self.global_name.clone();
        fork.globals = self.globals.clone();
        fork.universal = self.universal;
        fork.unread_entries = self.unread_entries;
        fork.marked_default = self.marked_default;
        fork.interop = self.interop;
        fork.splitting = self.splitting;
        fork.scripts = self.scripts.clone();
        fork.apart = self.apart.clone();
        fork.single_name = self.single_name.clone();
        fork.single_given = self.single_given;
        fork.mapping = self.mapping;
        fork.nesting = self.nesting;
        fork.only_living = self.only_living;
        fork
    }

    /// `scan` for every module, on all cores. A scan reads the graph and what tree shaking decided and writes only to the bundler's
    /// collections (the keys it asked for, in order; the helpers; its code), so each module is scanned by a bundler of its own that
    /// records its keys, and the records are replayed here in module order: the same keys in the same order as scanning one after the
    /// other. A scan that made an error is made again here, so the errors keep their order.
    /// With `keep_scans` the records are kept for the next build too, and a module that has a scan from the last one is left to `scan`.
    fn scan_in_parallel(&mut self, included: &[ModuleId]) {
        let this = &*self;
        let scanned = crate::par::map_big_first(included.len(), |i| this.graph.module(included[i]).source.len(), |i| {
            let module = this.graph.module(included[i]);
            if this.keep_scans && module.memo.scan.lock().unwrap().is_some() {
                return None;
            }
            let key = (this.keep_scans && module.parsed.is_some()).then(|| this.scan_digest(module));
            let mut fork = this.scan_fork();
            fork.journal = Some(Vec::new());
            fork.scan(included[i]);
            // Errors, temporaries and aliases are the bundle's and are numbered in order: such a module is scanned again below, in turn.
            let clean = fork.errors.is_empty() && fork.temp_count == 0 && fork.temps.is_empty() && fork.alias_values.is_empty();
            let code = fork.code.remove(&included[i]);
            let journal = fork.journal.take().unwrap_or_default();
            let helpers = std::mem::take(&mut fork.helpers);
            Some((clean, code, journal, helpers, key))
        });
        for (&id, scanned) in included.iter().zip(scanned) {
            match scanned {
                Some((true, Some(code), journal, helpers, key)) => {
                    self.helpers.or(&helpers);
                    self.code.insert(id, code);
                    if let Some(salt) = key {
                        for (key, from) in &journal {
                            self.register(key.clone(), *from);
                        }
                        self.scans_to_keep.push((id, salt, journal, helpers));
                    } else {
                        for (key, from) in journal {
                            self.register(key, from);
                        }
                    }
                }
                _ => self.scan(id),
            }
        }
    }

    fn scan(&mut self, id: ModuleId) {
        let module = self.graph.module(id);
        let key = (self.keep_scans && module.parsed.is_some()).then(|| self.scan_digest(module));
        if let Some(salt) = key {
            // A scan kept from the last build stands if nothing it depends on changed.
            let kept = module.memo.scan.lock().unwrap().take();
            match kept.map(|b| b.downcast::<ScanMemo>()) {
                Some(Ok(memo)) if memo.salt == salt => {
                    let ScanMemo { code, journal, helpers, .. } = *memo;
                    for (key, from) in &journal {
                        self.register(key.clone(), *from);
                    }
                    self.helpers.or(&helpers);
                    self.code.insert(id, code);
                    self.scans_to_keep.push((id, salt, journal, helpers));
                    REUSED_SCANS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return;
                }
                _ => {}
            }
        }
        self.scan_anew(id, key);
    }

    /// Scans a module; with a `key`, notes what it takes to keep the scan (`scans_to_keep`) if it can be kept.
    fn scan_anew(&mut self, id: ModuleId, key: Option<u64>) {
        let module = self.graph.module(id);
        let Some(parsed) = module.parsed.as_ref() else {
            // JSON: the value becomes `module.exports`.
            self.register(Key::Require(id), None);
            self.code.insert(id, Code::Wrapped { edits: Vec::new(), json: true, require_cases: None });
            return;
        };
        // To keep the scan, what it does to the bundler is recorded: it must not have used the counters that number temporaries, made an
        // error, or added an alias, which are the bundle's and not the module's.
        let before = key.map(|_| (self.temp_count, self.temps.len(), self.errors.len(), self.alias_values.len(), std::mem::take(&mut self.helpers)));
        if key.is_some() {
            self.journal = Some(Vec::new());
        }
        let defines = self.module_defines(module.id);
        let mut scanner = Scanner::new(self, module, &parsed.ast, &parsed.semantic, defines);
        let code = if module.kind == ModuleKind::Esm && scanner.bundler.registry { scanner.scan_registry(id) } else if module.kind == ModuleKind::Esm { scanner.scan_esm(id) } else { scanner.scan_wrapped(id) };
        self.code.insert(id, code);
        if let (Some(salt), Some((temp_count, temps, errors, aliases, outer))) = (key, before) {
            let journal = self.journal.take().unwrap_or_default();
            let made = std::mem::replace(&mut self.helpers, outer);
            self.helpers.or(&made);
            if (temp_count, temps, errors, aliases) == (self.temp_count, self.temps.len(), self.errors.len(), self.alias_values.len()) {
                self.scans_to_keep.push((id, salt, journal, made));
            }
        }
    }

    /// What a scan of `module` stands on besides its text: the build's settings, the module's imports (where each was found), what
    /// tree shaking left of it, and every module it can reach through its imports.
    fn scan_digest(&self, module: &Module) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.scan_salt.hash(&mut h);
        module.id.index().hash(&mut h);
        std::mem::discriminant(&module.kind).hash(&mut h);
        for edge in &module.edges {
            match edge {
                Edge::Module(id) => (0u8, id.index()).hash(&mut h),
                Edge::External(spec) => (1u8, spec, &self.graph.outside_files.out_dir, self.copied.get(spec).map(|copy| &copy.name)).hash(&mut h),
                Edge::Unresolved => 2u8.hash(&mut h),
                Edge::Unasked => 3u8.hash(&mut h),
            }
        }
        let shake = &self.shaken.modules[module.id.index()];
        (shake.included, shake.demand_known, &shake.live).hash(&mut h);
        let mut removed: Vec<u32> = shake.removed.iter().map(|n| n.index() as u32).collect();
        removed.sort_unstable();
        removed.hash(&mut h);
        let mut demanded: Vec<usize> = shake.demanded.iter().map(|s| s.index()).collect();
        demanded.sort_unstable();
        demanded.hash(&mut h);
        // What is written for this module as constants (parameters, trailing arguments, top-level constants): one number made for all modules.
        self.written_digest[module.id.index()].hash(&mut h);
        self.reach[module.id.index()].hash(&mut h);
        // Its own text (the number above holds what other modules can read of it, not the text).
        match module.stamp {
            Some(stamp) => stamp.hash(&mut h),
            None => (&module.source, &module.shown).hash(&mut h),
        }
        // And the properties of objects nothing writes that it reads as values.
        if self.shaken.frozen_folded {
            if let Some(table) = self.linked.frozen(self.graph).of(module.id) {
                let mut frozen: Vec<(usize, Vec<(&String, String)>)> = table.iter().map(|(s, props)| { let mut p: Vec<(&String, String)> = props.iter().map(|(k, v)| (k, format!("{v:?}"))).collect(); p.sort_unstable(); (s.index(), p) }).collect();
                frozen.sort_unstable();
                frozen.hash(&mut h);
            }
        }
        h.finish()
    }

    /// For every module, a number for what is written as constants in it, made with one pass over each table.
    fn compute_written_digest(&self) -> Vec<u64> {
        use std::hash::{Hash, Hasher};
        let mut per: Vec<Vec<(usize, String)>> = vec![Vec::new(); self.graph.modules.len()];
        // The parameters of a module that are written as the value they have.
        for ((m, s), c) in &self.param_consts.values {
            per[m.index()].push((s.index(), format!("{c:?}")));
        }
        // And the properties of the parameters that are objects (sorted: the tables are not).
        for ((m, s), f) in &self.param_consts.props {
            let mut props: Vec<String> = f.props.iter().map(|(k, v)| format!("{k}={v:?}")).chain(f.varies.iter().map(|k| format!("{k}~"))).collect();
            props.sort_unstable();
            per[m.index()].push((s.index() + (1 << 40), format!("{props:?}{}", f.nothing)));
        }
        // And the calls of a module that are written without their last arguments.
        for ((m, n), count) in &self.param_consts.trailing {
            per[m.index()].push((n.index() + (1 << 41), count.to_string()));
        }
        // And the constants it reads that are written as their values.
        for (m, d) in &self.top_consts.dropped {
            per[m.index()].push((d.index() + (1 << 43), String::new()));
        }
        for ((m, s), text) in &self.top_consts.values {
            per[m.index()].push((s.index() + (1 << 42), text.clone()));
        }
        for ((m, s), (at, symbol)) in &self.top_consts.aliases {
            per[m.index()].push((s.index() + (1 << 44), format!("{} {}", at.index(), symbol.index())));
        }
        per.into_iter()
            .map(|mut params| {
                params.sort_unstable();
                let mut h = std::collections::hash_map::DefaultHasher::new();
                params.hash(&mut h);
                h.finish()
            })
            .collect()
    }

    /// The build's definitions, with the properties of objects that nothing writes in `module` when the bundle folds them.
    fn module_defines(&self, module: ModuleId) -> crate::define::Defines {
        match self.shaken.frozen_folded.then(|| self.linked.frozen(self.graph).of(module)).flatten() {
            Some(table) => self.graph.defines.with_frozen(table),
            None => self.graph.defines.clone(),
        }
    }

    /// The settings of the build that every scan depends on.
    fn compute_scan_salt(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let graph = self.graph;
        (self.original_paths, self.browser, self.hot, self.registry, self.react_refresh, self.legacy).hash(&mut h);
        (self.preserve, self.preserve_entries, self.splitting, &self.scripts, self.mapping, self.tla_possible, self.nesting, self.only_living).hash(&mut h);
        format!("{:?}", (self.target, self.cjs_exports, self.format, (self.universal, self.unread_entries, self.marked_default, &self.global_name), &self.globals, &self.preserve_root, &self.out_extensions, &self.entry_names, &self.entry_bases)).hash(&mut h);
        format!("{:?}", (&graph.jsx, graph.decorator_metadata, graph.experimental_decorators, graph.assign_fields, self.interop, &graph.defines, &graph.pure_calls)).hash(&mut h);
        // (Which modules have a chunk of their own decides how `import()` of them is written.)
        let mut apart: Vec<&std::path::Path> = self.apart.iter().map(|&m| graph.module(m).path.as_path()).collect();
        apart.sort_unstable();
        apart.hash(&mut h);
        h.finish()
    }

    /// Whether a module of the output loads `root` with `import()`.
    fn loaded_later(&self, root: ModuleId) -> bool {
        self.graph.modules.iter().filter(|m| self.included(m.id)).any(|m| m.record.requests.iter().zip(&m.edges).any(|(request, edge)| request.kind == RequestKind::Dynamic && matches!(edge, Edge::Module(to) if *to == root)))
    }

    /// Something in the chunk `c` loads a file that has style sheets. (The page has those of its entries.)
    fn loads_sheets(&self, c: usize) -> bool {
        let sheets = |to: &ModuleId| self.plan.root_chunk.get(to).and_then(|&c| self.sheets_of.get(c)).is_some_and(|list| !list.is_empty());
        let loads = |id: &ModuleId| {
            let module = self.graph.module(*id);
            module.record.requests.iter().zip(&module.edges).any(|(request, edge)| request.kind == RequestKind::Dynamic && matches!(edge, Edge::Module(to) if sheets(to)))
        };
        !self.sheets_of.is_empty() && self.plan.chunks[c].modules.iter().any(loads)
    }

    /// What each root makes available to whoever loads it.
    fn root_exports(&mut self, roots: &[ModuleId]) -> Vec<(ModuleId, Vec<(String, Vec<Piece>)>)> {
        let graph = self.graph;
        let mut all = Vec::new();
        for &root in roots {
            if let Some(&(_, place)) = self.joined.members.get(&root) {
                all.push((root, self.joined_exports(root, place)));
                continue;
            }
            let module = graph.module(root);
            let mut out = Vec::new();
            match module.kind {
                // An iife with no global name has nobody to hand its exports to (and the shaker kept none of them).
                ModuleKind::Esm if self.format == Format::Iife && self.global_name.is_none() => {}
                ModuleKind::Esm if self.unread_entries && graph.entries.contains(&root) && !self.loaded_later(root) => {}
                ModuleKind::Esm => {
                    let linked = self.linked;
                    for (name, binding) in linked.exports(graph, root) {
                        out.push((name.clone(), self.binding_pieces(Some(root), binding)));
                    }
                    // An ES module passes on the names of a module outside the bundle with an `export *` of its own.
                    // The names of a CommonJS module have to be listed: those its source shows.
                    if self.format != Format::Esm {
                        self.note_open_stars(root);
                    } else {
                        for star in crate::link::open_stars(graph, root) {
                            let crate::link::OpenStar::CommonJs(from) = star else { continue };
                            for name in crate::cjs_exports::names_in_source(graph, from) {
                                if !out.iter().any(|(other, _)| *other == name) {
                                    let binding = Binding::CommonJs { module: from, name: ImportName::Named(name.clone()) };
                                    out.push((name, self.binding_pieces(Some(root), &binding)));
                                }
                            }
                        }
                    }
                }
                _ if self.apart.contains(&root) => {
                    let key = Key::Require(root);
                    self.register(key.clone(), Some(root));
                    out.push(("default".to_string(), vec![Piece::Name(key), Piece::Text("()".into())]));
                }
                _ => {
                    self.helpers.to_default = true;
                    let key = Key::Require(root);
                    self.register(key.clone(), Some(root));
                    out.push(("default".to_string(), vec![Piece::Text("__toDefault(".into()), Piece::Name(key), Piece::Text("(), 1)".into())]));
                }
            }
            // An export whose value is not a plain name needs one.
            for (name, pieces) in &mut out {
                if !matches!(pieces.as_slice(), [Piece::Name(_)]) {
                    let key = Key::Export(root, name.clone());
                    self.keys.push(key.clone());
                    self.key_refs.entry(key.clone()).or_default().push(Some(root));
                    let value = std::mem::replace(pieces, vec![Piece::Name(key.clone())]);
                    self.alias_values.push((root, key, value));
                }
            }
            all.push((root, out));
        }
        all
    }
}

// ---- the scanner: finds the edits a module needs -------------------------------------------

struct Scanner<'b, 'a> {
    bundler: &'b mut Bundler<'a>,
    /// What is written of conditions with a known value (see `Bundler::only_living`).
    living: crate::living::Folder,
    module: &'a Module,
    /// The module's lines, for the place of a JSX element (`--jsx-dev`), made when first needed.
    places: Option<crate::sourcemap::Positions<'a>>,
    /// The private names of the classes being rewritten for `--target`, the innermost last.
    private_scopes: Vec<lower_class::PrivateScope>,
    /// What each private member node of an optional chain names, for the chain's rewrite.
    private_refs: HashMap<NodeId, lower_class::Private>,
    /// Private member nodes already rewritten (or left to a chain), so no other rewrite touches them.
    chain_members: HashSet<NodeId>,
    /// The outermost link of each optional chain walked so far.
    chain_outer: HashSet<NodeId>,
    /// Identifiers called as functions, which a table module reads from an exports object without making it `this`.
    call_callees: HashSet<NodeId>,
    ast: &'a Ast,
    semantic: &'a Semantic,
    /// The build's definitions, and for this module the properties of objects that nothing writes.
    defines: crate::define::Defines,
    edits: Vec<Edit>,
    /// Where the expression statements begin that follow a statement without a `;` at its end (see `note_unended`).
    unended: HashSet<u32>,
    /// Identifiers written as `{ a }` in an object, which become `{ a: renamed }`.
    shorthand: HashSet<NodeId>,
    /// Identifiers already handled by the statement form.
    skip: HashSet<NodeId>,
    /// Constructors whose parameter properties are set along with the fields.
    assigned: HashSet<NodeId>,
    /// Constructors of es5 whose fields are set after the parameter properties, by the function of this name.
    late_fields: HashMap<NodeId, String>,
    /// Expressions that are assigned to, which a definition does not replace.
    written: HashSet<NodeId>,
    /// Names that are a whole argument of a call. Where such a parameter is `undefined` at every call, the name stays: it is shorter
    /// than `void 0`, and a parameter before one that is used is declared either way.
    passed: HashSet<NodeId>,
    /// How many functions the walk is inside.
    fn_depth: u32,
    /// For each function the walk is inside, how its `await`s are written once the target lacks async functions.
    async_ctx: Vec<lower::FnCtx>,
    /// How many of the temporaries for `super` writes each rewritten function has handed out.
    site_next: HashMap<u32, u32>,
    has_tla: bool,
    /// A CommonJS module mentions `require` other than as a direct call of a literal.
    needs_require: bool,
    /// The top-level statement being scanned, whose enum or namespace declares its variable
    /// separately (an inner one declares it inline).
    top_decl: Option<NodeId>,
    /// Scanning a CommonJS module's text, where top-level names are not renamed.
    in_wrapper: bool,
    /// What the `var` that a function in a block of a sloppy module is hoisted to is called: see `hoist_block_functions`.
    hoisted: std::sync::Arc<crate::fxhash::FastMap<SymbolId, String>>,
    /// Enums and namespaces of this module's top level that share their name with another one, found when first needed.
    shared_names: Option<HashSet<SymbolId>>,
    /// An anonymous class expression and the name its surroundings give it (`const X = class {}`).
    name_hint: Option<(NodeId, String)>,
    /// The state of the es5 rewrites (`lower_es5.rs`).
    es5: lower_es5::State,
}

impl<'b, 'a> Scanner<'b, 'a> {
    fn new(bundler: &'b mut Bundler<'a>, module: &'a Module, ast: &'a Ast, semantic: &'a Semantic, defines: crate::define::Defines) -> Scanner<'b, 'a> {
        Scanner { assigned: Default::default(), late_fields: Default::default(), hoisted: Default::default(), living: Default::default(), bundler, module, defines, places: None, private_scopes: Vec::new(), private_refs: HashMap::default(), chain_members: HashSet::default(), chain_outer: HashSet::default(), call_callees: HashSet::default(), passed: HashSet::default(), ast, semantic, edits: Vec::new(), unended: HashSet::default(), shorthand: HashSet::default(), skip: HashSet::default(), written: HashSet::default(), fn_depth: 0, async_ctx: Vec::new(), site_next: HashMap::default(), has_tla: false, needs_require: false, top_decl: None, in_wrapper: false, name_hint: None, shared_names: None, es5: Default::default() }
    }
}

impl<'a> Scanner<'_, 'a> {
    fn span(&self, node: NodeId) -> (u32, u32) {
        let s = self.ast[node].span;
        (s.start, s.end)
    }

    /// The target lacks syntax of es2015, which `lower_es5.rs` rewrites.
    fn legacy_syntax(&self) -> bool {
        self.bundler.legacy
    }

    /// Everything in an ES module that stays, one statement at a time.
    fn scan_esm(&mut self, id: ModuleId) -> Code {
        let ast = self.ast;
        let shake = &self.bundler.shaken.modules[id.index()];
        // One entry per statement that stays; for a declaration of several declarators, the ones that stay (a part each).
        let mut live: Vec<Live> = Vec::new();
        for (p, _) in shake.parts.iter().zip(&shake.live).filter(|(_, l)| **l) {
            // A constant written as its value where it is read is not written itself.
            if !self.bundler.top_consts.dropped.is_empty() {
                let only = match (p.declarator, ast[p.stmt].kind) {
                    (Some(d), _) => Some(d),
                    (None, NodeKind::VarDecl { decls, .. }) => Some(ast.list(decls)[0]).filter(|_| ast.list(decls).len() == 1),
                    (None, NodeKind::ExportNamed(export)) => ast.export(export).decl.and_then(|d| match ast[d].kind {
                        NodeKind::VarDecl { decls, .. } if ast.list(decls).len() == 1 => Some(ast.list(decls)[0]),
                        _ => None,
                    }),
                    _ => None,
                };
                if only.is_some_and(|d| self.bundler.top_consts.dropped.contains(&(id, d))) {
                    continue;
                }
            }
            match (p.declarator, live.last_mut()) {
                (Some(d), Some((stmt, declares, Some(kept)))) if *stmt == p.stmt => {
                    declares.extend(p.declares.iter().copied());
                    kept.push(d);
                }
                (Some(d), _) => live.push((p.stmt, p.declares.clone(), Some(vec![d]))),
                (None, _) => live.push((p.stmt, p.declares.clone(), None)),
            }
        }
        let declared: HashSet<SymbolId> = shake.parts.iter().flat_map(|p| p.declares.iter().copied()).collect();
        let root = self.semantic.root_scope();
        let hoistable = self.semantic.symbols().all(|(sid, sym)| sym.scope != root || sym.kind == SymbolKind::Import || declared.contains(&sid));
        let stmts = match self.statements_in_stretches(id, &live) {
            Some(stmts) => stmts,
            None => live.into_iter().filter_map(|live| self.esm_statement(id, live)).collect(),
        };
        Code::Esm(EsmCode { stmts, has_tla: self.has_tla, hoistable, written: Default::default() })
    }

    /// The statements of a large module, scanned side by side. `None`: nothing was done (see `walk_in_stretches`).
    fn statements_in_stretches(&mut self, id: ModuleId, live: &[Live]) -> Option<Vec<Stmt>> {
        let ast = self.ast;
        let size = |i: usize| (ast[live[i].0].span.end - ast[live[i].0].span.start) as usize;
        if (0..live.len()).map(size).sum::<usize>() < scan_split_bytes().unwrap_or(BIG_LIST) {
            return None;
        }
        self.in_stretches(live.len(), size, |scanner, range| live[range].iter().filter_map(|live| scanner.esm_statement(id, live.clone())).collect::<Vec<Stmt>>()).map(|parts| parts.into_iter().flatten().collect())
    }

    /// One statement of an ES module that stays; `None` when there is nothing to write for it.
    fn esm_statement(&mut self, id: ModuleId, (stmt, declares, kept): Live) -> Option<Stmt> {
        let ast = self.ast;
        let (decl, form_default) = match ast[stmt].kind {
            NodeKind::ExportNamed(export) => (ast.export(export).decl.unwrap_or(stmt), false),
            NodeKind::ExportDefault(value) => (value, true),
            _ => (stmt, false),
        };
        let named_class = match ast[decl].kind {
            NodeKind::Class { name: Some(n), .. } if !form_default || ast[decl].has(flags::DECL) => Some(n),
            _ => None,
        };
        let mut terminate = !matches!(ast[decl].kind, NodeKind::Function { .. } | NodeKind::Class { .. } | NodeKind::Block(_) | NodeKind::Try { .. } | NodeKind::Switch { .. } | NodeKind::TsEnum { .. } | NodeKind::TsNamespace { .. });
        let form = if let Some(name_node) = named_class {
            self.skip.insert(name_node);
            match self.semantic.symbol_of(name_node) {
                Some(sym) => {
                    let key = Key::Symbol(id, sym);
                    self.bundler.register(key.clone(), None);
                    let NodeKind::BindingIdent(atom) = ast[name_node].kind else { unreachable!() };
                    Form::Class { key, original: ast.atom(atom).to_string(), decorated: false }
                }
                None => Form::Plain,
            }
        } else if form_default {
            match ast[decl].kind {
                // `export default name;` of a binding that stands for itself: nothing to write.
                NodeKind::Ident(_) if matches!(self.bundler.graph.module(id).record.export("default").map(|e| &e.source), Some(crate::module::ExportSource::Local(_))) => return None,
                NodeKind::Function { name: Some(_), .. } => Form::Plain,
                NodeKind::Function { name: None, .. } if ast[decl].has(flags::DECL) => {
                    let key = Key::Default(id);
                    self.bundler.register(key.clone(), None);
                    Form::DefaultFunction(key)
                }
                _ => {
                    let key = Key::Default(id);
                    self.bundler.register(key.clone(), None);
                    terminate = true;
                    Form::DefaultValue(key)
                }
            }
        } else {
            if let NodeKind::ExprStmt(_) = ast[decl].kind {
                if ast[decl].has(flags::DIRECTIVE) {
                    return None;
                }
            }
            if matches!(ast[decl].kind, NodeKind::Empty) {
                return None;
            }
            Form::Plain
        };
        self.top_decl = Some(decl);
        let mut form = form;
        let mut trailer = Vec::new();
        let standard = !self.bundler.graph.experimental_decorators && matches!(ast[decl].kind, NodeKind::Class { .. }) && self.needs_standard_lowering(decl);
        if standard {
            let key = match &mut form {
                Form::Class { key, decorated, .. } => {
                    *decorated = true;
                    Some(key.clone())
                }
                Form::DefaultValue(key) => Some(key.clone()),
                _ => None,
            };
            if let Some(key) = key {
                self.standard_lowering(decl, &std_decorators::Binding::Key(key), None);
            }
        } else if let Form::Class { key, decorated, .. } = &mut form {
            if self.class_is_decorated(decl) {
                *decorated = true;
                let key = key.clone();
                trailer = self.decorator_trailer(decl, &Piece::Name(key), true);
            }
        }
        let shape = match ast[decl].kind {
            NodeKind::TsEnum { name, .. } | NodeKind::TsNamespace { name, .. } => match self.semantic.symbol_of(name) {
                Some(symbol) => {
                    let instantiated = !matches!(ast[decl].kind, NodeKind::TsNamespace { .. }) || self.namespace_has_values(decl);
                    // An enum with the name to itself is written `var E = ((E) => {...})({})`, which names it once.
                    let alone = matches!(ast[decl].kind, NodeKind::TsEnum { .. }) && self.enum_stands_alone(decl);
                    let needs_var = instantiated && !alone && self.semantic.symbol(symbol).kind == SymbolKind::Var;
                    if needs_var {
                        self.bundler.register(Key::Symbol(id, symbol), Some(id));
                    }
                    Shape::Declared { symbol, needs_var, alone }
                }
                None => Shape::Other,
            },
            NodeKind::Function { .. } => Shape::Function,
            NodeKind::VarDecl { decls, .. } => Shape::Vars(
                ast.list(decls)
                    .iter()
                    .filter(|d| kept.as_ref().is_none_or(|k| k.contains(d)))
                    .filter_map(|&d| {
                        let NodeKind::VarDeclarator { target, init } = ast[d].kind else { return None };
                        Some(Declarator { target: self.span(target), init: init.map(|i| self.span(i)), object_pattern: matches!(ast[target].kind, NodeKind::ObjectPattern(_)) })
                    })
                    .collect(),
            ),
            _ => Shape::Other,
        };
        match (&kept, ast[decl].kind) {
            // Declarators nothing uses are cut out, and only the ones that stay are looked at.
            (Some(kept), NodeKind::VarDecl { decls, .. }) => {
                // (The word it starts with is not part of what is looked at below.)
                self.lower_block_scoped(decl);
                let all = ast.list(decls);
                for &d in all.iter().filter(|d| kept.contains(d)) {
                    self.walk(d, false);
                }
                let last_kept = all.iter().rposition(|d| kept.contains(d));
                for (i, &d) in all.iter().enumerate() {
                    if kept.contains(&d) {
                        continue;
                    }
                    // Before the last one that stays: up to the start of the next declarator. After it: from the end of the one that stays, once.
                    let (from, to) = match last_kept {
                        Some(k) if i < k => (ast[d].span.start, ast[all[i + 1]].span.start),
                        Some(k) if i == k + 1 => (ast[all[k]].span.end, ast[*all.last().unwrap_or(&d)].span.end),
                        Some(_) => continue,
                        None => continue,
                    };
                    self.edits.push(Edit { start: from, end: to, pieces: Vec::new(), shorthand: None, transparent: false });
                }
            }
            _ => self.walk(decl, false),
        }
        let (start, end) = self.span(decl);
        self.add_erasures(start, end);
        let edits = std::mem::take(&mut self.edits);
        let drop_binding = self.unused_binding(id, decl, &form, &shape);
        let expression = matches!(ast[decl].kind, NodeKind::ExprStmt(_));
        let constant = match ast[decl].kind {
            NodeKind::VarDecl { kind: crate::ast::VarKind::Const | crate::ast::VarKind::Let, decls } if ast.list(decls).len() == 1 => {
                matches!(ast[ast.list(decls)[0]].kind, NodeKind::VarDeclarator { target, init: Some(init) } if matches!(ast[target].kind, NodeKind::BindingIdent(_)) && crate::minify::relocate::plain(ast, init))
            }
            NodeKind::Class { .. } => crate::minify::relocate::plain_class(ast, decl),
            _ => false,
        };
        Some(Stmt { start, end, edits, form, shape, declares, trailer, terminate, drop_binding, expression, constant })
    }

    /// A top-level `const x = init;` whose statement stays for what `init` does and whose name nothing uses:
    /// the span of `init` and whether it must be parenthesized to begin a statement.
    fn unused_binding(&self, id: ModuleId, decl: NodeId, form: &Form, shape: &Shape) -> Option<((u32, u32), bool)> {
        let ast = self.ast;
        let (Form::Plain, Shape::Vars(declarators)) = (form, shape) else { return None };
        let NodeKind::VarDecl { decls, .. } = ast[decl].kind else { return None };
        let [only] = ast.list(decls) else { return None };
        let NodeKind::VarDeclarator { target, init: Some(init) } = ast[*only].kind else { return None };
        let [_] = declarators.as_slice() else { return None };
        let NodeKind::BindingIdent(_) = ast[target].kind else { return None };
        let sym = self.semantic.symbol_of(target)?;
        let symbol = self.semantic.symbol(sym);
        if symbol.scope != self.semantic.root_scope() || self.semantic.scope(symbol.scope).flags & crate::semantic::scope_flags::HAS_EVAL != 0 || symbol.flags & crate::semantic::symbol_flags::DYNAMIC != 0 {
            return None;
        }
        let shake = &self.bundler.shaken.modules[id.index()];
        if !shake.demand_known || shake.demanded.contains(&sym) {
            return None;
        }
        let (start, end) = self.span(init);
        // As a statement, text that starts like a function, class or block would read as one (`function () {}()`).
        let head = self.module.source[start as usize..].trim_start();
        let wrap = ["function", "class", "{", "async"].iter().any(|word| head.starts_with(word));
        Some(((start, end), wrap))
    }

    /// A CommonJS module: its whole text goes inside a function.
    fn scan_wrapped(&mut self, id: ModuleId) -> Code {
        self.bundler.register(Key::Require(id), None);
        self.in_wrapper = true;
        self.hoist_block_functions();
        self.walk(self.ast.root, true);
        self.add_erasures(0, self.module.source.len() as u32);
        let require_cases = if self.needs_require {
            let module = self.module;
            let mut cases = Vec::new();
            for request in &module.record.requests {
                if request.kind == RequestKind::Require {
                    if let Some(pieces) = self.load_pieces(&request.specifier, RequestKind::Require) {
                        cases.push((request.specifier.clone(), pieces));
                    }
                }
            }
            Some(cases)
        } else {
            None
        };
        Code::Wrapped { edits: std::mem::take(&mut self.edits), json: false, require_cases }
    }

    /// In sloppy code a function in a block is also a `var` of the function around it, set where the declaration stands. A bundle is strict code
    /// more often than not, and there it is not. So where that `var` is read, it is written out: `{ function f() {} } f()` as
    /// `{ function f() {}var f_hoisted = f; } f_hoisted()`. And `if (a) function f() {}` is no strict code at all without braces.
    fn hoist_block_functions(&mut self) {
        use crate::semantic::{scope_flags, symbol_flags};
        let (ast, semantic) = (self.ast, self.semantic);
        // For es5 a function in a block is a `var` with a function already.
        if self.bundler.legacy || semantic.scope(semantic.root_scope()).flags & scope_flags::BLOCK_FUNCTIONS == 0 {
            return;
        }
        let mut names: crate::fxhash::FastMap<SymbolId, String> = Default::default();
        for (_, symbol) in semantic.symbols() {
            let Some(var) = symbol.alias else { continue };
            let known = semantic.symbol(var);
            // `catch (f) { var f = 1 }` sets the parameter: the two keep one name.
            let caught = || semantic.symbols().any(|(_, s)| s.kind == SymbolKind::CatchParam && s.name == known.name);
            if known.reads == 0 || caught() || known.kind == SymbolKind::Arguments || known.flags & symbol_flags::DYNAMIC != 0 || semantic.scope(known.scope).flags & scope_flags::HAS_EVAL != 0 || names.contains_key(&var) {
                continue;
            }
            let base = format!("{}_hoisted", ast.atom(known.name));
            let name = std::iter::once(base.clone()).chain((2..).map(|i| format!("{base}{i}"))).find(|name| ast.find_atom(name).is_none()).expect("one is free");
            names.insert(var, name);
        }
        let tree = crate::compress::walk(ast);
        for &n in &tree.order {
            let NodeKind::Function { name: Some(name), .. } = ast[n].kind else { continue };
            if !ast[n].has(flags::DECL) {
                continue;
            }
            let var = semantic.symbol_of(name).and_then(|s| semantic.symbol(s).alias).and_then(|var| names.get(&var));
            let (start, end) = self.span(n);
            // The block of such a branch is as long as the function: it has no braces.
            let bare = tree.parent[n.index()].is_some_and(|p| matches!(ast[p].kind, NodeKind::Block(_)) && self.span(p).0 == start);
            if var.is_none() && !bare {
                continue;
            }
            if bare {
                self.edits.push(Edit { start, end: start, pieces: vec![Piece::Text("{ ".into())], shorthand: None, transparent: false });
            }
            let mut after = String::new();
            if let (Some(var), NodeKind::BindingIdent(own)) = (var, ast[name].kind) {
                after = format!(" var {var} = {};", ast.atom(own));
            }
            if bare {
                after.push_str(" }");
            }
            self.edits.push(Edit { start: end, end, pieces: vec![Piece::Text(after)], shorthand: None, transparent: false });
        }
        self.hoisted = std::sync::Arc::new(names);
    }

    fn hoisted_ident(&mut self, node: NodeId, sym: SymbolId) {
        if let Some(name) = self.hoisted.get(&sym) {
            let pieces = vec![Piece::Text(name.clone())];
            self.push_ident_edit(node, pieces);
        }
    }

    /// TypeScript-only text in `start..end` is deleted.
    fn add_erasures(&mut self, start: u32, end: u32) {
        for span in self.ast.erased_within(start, end) {
            let bytes = self.module.source.as_bytes();
            // `(private a, public b)`: of the white space on both sides of what goes, one is left (minifying takes care of it itself).
            let mut to = span.end;
            if self.bundler.only_living && span.start > 0 && matches!(bytes[span.start as usize - 1], b' ' | b'(') {
                to += bytes[to as usize..].iter().take_while(|b| **b == b' ').count() as u32;
            }
            self.edits.push(Edit { start: span.start, end: to, pieces: Vec::new(), shorthand: None, transparent: false });
        }
        for (span, text) in self.ast.rewrites_within(start, end) {
            self.edits.push(Edit { start: span.start, end: span.end, pieces: vec![Piece::Text((*text).to_string())], shorthand: None, transparent: false });
        }
    }

    fn push(&mut self, node: NodeId, mut pieces: Vec<Piece>) {
        let (start, end) = self.span(node);
        self.guard_line_start(start, &mut pieces);
        self.edits.push(Edit { start, end, pieces, shorthand: None, transparent: false });
    }

    /// Code written without semicolons: a line that begins with a name the bundle now writes as `(0, x.y)` or `(x)` would be read as a call
    /// of what the line before it ends with. When no `;` ends the statement before, the new text starts with the one the author left out.
    /// Notes which statements of a list, those of `range`, begin on a later line than the statement before them, which has no `;` at its end.
    /// (The statements are asked, not the text: a comment may stand between them. An empty one may be what is left of a type.)
    fn note_unended(&mut self, list: &[NodeId], range: std::ops::Range<usize>) {
        let ast = self.ast;
        let bytes = self.module.source.as_bytes();
        for i in range {
            let start = ast[list[i]].span.start;
            if !matches!(ast[list[i]].kind, NodeKind::ExprStmt(_)) {
                continue;
            }
            let Some(before) = list[..i].iter().rev().find(|&&n| !matches!(ast[n].kind, NodeKind::Empty)) else { continue };
            let end = ast[*before].span.end;
            if end <= start && bytes[end as usize - 1] != b';' && bytes[end as usize..start as usize].contains(&b'\n') {
                self.unended.insert(start);
            }
        }
    }

    fn guard_line_start(&self, start: u32, pieces: &mut Vec<Piece>) {
        let opens = match pieces.first() {
            Some(Piece::Text(text)) => text.starts_with('(') || text.starts_with('['),
            _ => false,
        };
        if !opens {
            return;
        }
        if self.unended.contains(&start) {
            pieces.insert(0, Piece::Text(";".into()));
        }
    }

    fn ident(&mut self, node: NodeId) {
        let Some(sym_id) = self.semantic.symbol_of(node) else { return };
        let sym = self.semantic.symbol(sym_id);
        if self.skip.contains(&node) {
            return;
        }
        if let Some(pieces) = self.enum_member_reference(node, sym_id) {
            self.push_ident_edit(node, pieces);
            return;
        }
        if self.bundler.registry && sym.kind == SymbolKind::Import {
            self.registry_reference(node, sym_id);
            return;
        }
        if sym.scope != self.semantic.root_scope() || self.in_wrapper {
            return;
        }
        let Some(pieces) = self.symbol_pieces(sym_id) else { return };
        self.push_ident_edit(node, pieces);
    }

    /// The output's spelling of a module-level symbol referenced from this module.
    fn symbol_pieces(&mut self, sym_id: SymbolId) -> Option<Vec<Piece>> {
        let id = self.module.id;
        // A second name is written as the first (see `topconst`).
        if let Some(&(module, symbol)) = self.bundler.top_consts.aliases.get(&(id, sym_id)) {
            return Some(self.bundler.binding_pieces(Some(id), &Binding::Symbol { module, symbol }));
        }
        Some(match self.bundler.linked.binding(id, sym_id) {
            Some(binding) => {
                let binding = binding.clone();
                self.bundler.binding_pieces(Some(id), &binding)
            }
            None if self.semantic.symbol(sym_id).kind == SymbolKind::Import => return None,
            None => {
                let key = Key::Symbol(id, sym_id);
                self.bundler.register(key.clone(), Some(id));
                vec![Piece::Name(key)]
            }
        })
    }

    /// Whether some scope of the module declares a name `undefined`, which then is not the global one.
    fn module_declares_undefined(&self) -> bool {
        self.semantic.symbols().any(|(_, symbol)| self.ast.atom(symbol.name) == "undefined")
    }

    /// `{ a: a }`, which output that is not minified has as `{ a }`. (`{ __proto__: __proto__ }` sets the prototype, and `{ __proto__ }` does not.)
    fn says_its_name_twice(&self, node: NodeId, key: NodeId, value: NodeId) -> bool {
        use crate::target::Feature;
        let ast = self.ast;
        let (NodeKind::PropName(name), NodeKind::Ident(used) | NodeKind::BindingIdent(used)) = (&ast[key].kind, &ast[value].kind) else { return false };
        self.bundler.only_living
            && ast.atom(*name) == ast.atom(*used)
            && ast.atom(*name) != "__proto__"
            && !matches!(ast[node].kind, NodeKind::Property { kind, .. } if kind != crate::ast::PropKind::Init)
            && !ast[node].has(flags::COMPUTED)
            && !ast[value].has(flags::PARENTHESIZED)
            // Only as `a: a` to the letter: not with a comment or an escape in it.
            && self.module.source[ast[key].span.start as usize..ast[value].span.end as usize].split(':').map(str::trim).eq([ast.atom(*name); 2])
            && ![Feature::ObjectLiteral, Feature::Destructuring, Feature::ObjectSpread, Feature::ObjectRest].into_iter().any(|f| self.lowers(f))
    }

    fn push_ident_edit(&mut self, node: NodeId, pieces: Vec<Piece>) {
        let (start, end) = self.span(node);
        let shorthand = self.shorthand.contains(&node).then(|| self.module.source[start as usize..end as usize].to_string());
        let mut pieces = pieces;
        if shorthand.is_none() {
            self.guard_line_start(start, &mut pieces);
        }
        self.edits.push(Edit { start, end, pieces, shorthand, transparent: false });
    }

    /// The text of an enum member's value, for `Enum.Member` and `Enum["Member"]`.
    fn inlined_enum_member(&self, node: NodeId, object: NodeId, prop: NodeId) -> Option<String> {
        let ast = self.ast;
        let name = match ast[prop].kind {
            NodeKind::PropName(a) if !ast[node].has(flags::COMPUTED) => a,
            NodeKind::Str(a) if ast[node].has(flags::COMPUTED) => a,
            _ => return None,
        };
        let symbol = self.semantic.symbol_of(object)?;
        if self.semantic.symbol(symbol).scope != self.semantic.root_scope() {
            return None;
        }
        let value = self.bundler.shaken.enums.member(self.bundler.linked, self.module.id, symbol, ast.atom(name))?;
        Some(match value {
            EnumValue::Str(text) => json_string(&text),
            EnumValue::Num(n) => {
                let text = number_text(n);
                // `-1.x` and `1.x` read differently from `(-1).x` and `(1).x`.
                let member_access = self.module.source[ast[node].span.end as usize..].trim_start().starts_with('.');
                if text.starts_with('-') || n.is_nan() || n.is_infinite() || member_access { format!("({text})") } else { text }
            }
        })
    }

    /// A bare member name inside an enum body means `Enum.Member`.
    fn enum_member_reference(&mut self, node: NodeId, sym_id: SymbolId) -> Option<Vec<Piece>> {
        let sym = self.semantic.symbol(sym_id);
        if sym.kind != SymbolKind::Const || sym.decl == Some(node) {
            return None;
        }
        let scope = self.semantic.scope(sym.scope);
        if scope.kind != ScopeKind::Block {
            return None;
        }
        let NodeKind::TsEnum { name, .. } = self.ast[scope.node?].kind else { return None };
        let member = self.ast.atom(sym.name).to_string();
        let mut pieces = self.decl_name(name);
        pieces.push(Piece::Text(format!(".{member}")));
        Some(pieces)
    }

    /// The name of an enum or namespace as the output spells it: the bundle-level name at module
    /// scope (unless inside a CommonJS wrapper, which keeps its own), otherwise as written.
    fn decl_name(&mut self, name_node: NodeId) -> Vec<Piece> {
        let NodeKind::BindingIdent(atom) = self.ast[name_node].kind else { return Vec::new() };
        let text = self.ast.atom(atom).to_string();
        match self.semantic.symbol_of(name_node) {
            Some(sym) if !self.in_wrapper && self.semantic.symbol(sym).scope == self.semantic.root_scope() => {
                let key = Key::Symbol(self.module.id, sym);
                self.bundler.register(key.clone(), Some(self.module.id));
                vec![Piece::Name(key)]
            }
            _ => vec![Piece::Text(text)],
        }
    }

    /// `import("app/Button")` of a remote, or `import("react")` of a shared package: the runtime is asked when it runs.
    fn federated_import(&mut self, specifier: &str) -> Option<Vec<Piece>> {
        let federation = self.bundler.federation.clone()?;
        let export = match federation.dynamic_target(specifier)? {
            crate::federation::DynamicKind::Remote => "loadRemoteNamespace",
            crate::federation::DynamicKind::Shared => "loadSharedNamespace",
        };
        let graph = self.bundler.graph;
        let core = graph.modules.iter().find(|m| m.path == federation.core_path())?;
        let binding = resolve_export(graph, core.id, export)?;
        let mut pieces = self.bundler.binding_pieces(Some(self.module.id), &binding);
        pieces.push(Piece::Text(format!("({})", json_string(specifier))));
        Some(pieces)
    }

    /// The replacement for a `require("x")` or `import("x")` of a bundled module.
    fn load_pieces(&mut self, specifier: &str, kind: RequestKind) -> Option<Vec<Piece>> {
        let module = self.module;
        let index = module.record.request_index(specifier, kind)?;
        if self.bundler.runner && kind == RequestKind::Dynamic {
            return Some(vec![Piece::Text(self.bundler.runner_dynamic(module, index)?)]);
        }
        let Edge::Module(target) = module.edges[index] else { return None };
        let from = Some(module.id);
        let target_kind = self.bundler.graph.module(target).kind;
        if self.bundler.registry {
            let id = json_string(&self.bundler.graph.module(target).path.to_string_lossy());
            return Some(vec![Piece::Text(match kind {
                RequestKind::Dynamic => format!("__r.d({id})"),
                RequestKind::Require => format!("__r.r({id})"),
                _ => format!("__r.{}({id})", if target_kind == ModuleKind::Esm { "i" } else { "c" }),
            })]);
        }
        if self.bundler.splitting && kind == RequestKind::Dynamic && target_kind == ModuleKind::Esm {
            return Some(vec![Piece::DynamicChunk(target)]);
        }
        if self.bundler.splitting && self.bundler.starts_chunk(kind, target) {
            // The chunk has what the module exports as its `default`; `import()` always follows Node's rules for CommonJS.
            self.bundler.helpers.to_ns = true;
            let made = if self.bundler.legacy { ".then(function (m) { return __toNs(m.default, 1); })" } else { ".then((m) => __toNs(m.default, 1))" };
            return Some(vec![Piece::DynamicChunk(target), Piece::Text(made.into())]);
        }
        let value = if target_kind == ModuleKind::Esm {
            // A lazily initialized module has to run before anything is read from it.
            let key = Key::Namespace(target);
            self.bundler.register(key.clone(), from);
            self.bundler.register(Key::Init(target), from);
            vec![Piece::Text("(".into()), Piece::Init(target), Piece::Name(key), Piece::Text(")".into())]
        } else if kind == RequestKind::Require {
            let key = Key::Require(target);
            self.bundler.register(key.clone(), from);
            vec![Piece::Name(key), Piece::Text("()".into())]
        } else {
            self.bundler.helpers.to_ns = true;
            let key = Key::Require(target);
            self.bundler.register(key.clone(), from);
            // `import()` always follows Node's rules for CommonJS.
            vec![Piece::Text("__toNs(".into()), Piece::Name(key), Piece::Text("(), 1)".into())]
        };
        if kind == RequestKind::Dynamic {
            let legacy = self.bundler.legacy;
            let mut pieces = vec![Piece::Text(if legacy { "Promise.resolve().then(function () { return " } else { "Promise.resolve().then(() => " }.into())];
            pieces.extend(value);
            pieces.push(Piece::Text(if legacy { "; })" } else { ")" }.into()));
            Some(pieces)
        } else {
            Some(value)
        }
    }

    /// `wrapped`: the node is in a CommonJS module, where only loads are rewritten.
    fn walk(&mut self, node: NodeId, wrapped: bool) {
        self.walk_in(node, wrapped, false)
    }

    /// Walks the statements of a long list side by side, as `scan_in_parallel` does with modules: stretches of them are walked by scanners of their
    /// own, and what each asked of the bundler and changed in the text is put together in order. `false`: nothing was done, and the list is to be
    /// walked as any other. That is so where a rewrite could need to know of what stands before (an older target, JSX, TypeScript), and when a
    /// stretch used what the bundle numbers in order.
    fn walk_in_stretches(&mut self, list: &[NodeId], wrapped: bool, this_bound: bool) -> bool {
        let ast = self.ast;
        let size = |i: usize| (ast[list[i]].span.end - ast[list[i]].span.start) as usize;
        let walk = |scanner: &mut Scanner<'_, '_>, range: std::ops::Range<usize>| {
            scanner.note_unended(list, range.clone());
            let statements = &list[range];
            for &statement in statements {
                scanner.walk_in(statement, wrapped, this_bound);
            }
            std::mem::take(&mut scanner.edits)
        };
        let Some(edits) = self.in_stretches(list.len(), size, walk) else { return false };
        self.edits.extend(edits.into_iter().flatten());
        true
    }

    /// Runs `scan` on stretches of `count` statements (of `size` bytes each), each with a scanner of its own, and puts what they asked of the bundler
    /// together in order. `None`: nothing was done.
    fn in_stretches<T: Send>(&mut self, count: usize, size: impl Fn(usize) -> usize, scan: impl Fn(&mut Scanner<'_, '_>, std::ops::Range<usize>) -> T + Sync) -> Option<Vec<T>> {
        let plain = self.bundler.target.is_esnext() && !self.bundler.registry && !self.bundler.hot && !self.bundler.legacy && !self.ast.uses_jsx && !self.module.parsed.as_ref().is_some_and(|p| p.is_ts);
        if !plain || crate::par::workers() < 2 || !self.private_scopes.is_empty() {
            return None;
        }
        let (ast, semantic, module) = (self.ast, self.semantic, self.module);
        let most = scan_split_bytes().unwrap_or(BIG_LIST) / 4;
        let mut stretches: Vec<(std::ops::Range<usize>, usize)> = Vec::new();
        for i in 0..count {
            match stretches.last_mut() {
                Some((range, bytes)) if *bytes + size(i) <= most => {
                    range.end = i + 1;
                    *bytes += size(i);
                }
                _ => stretches.push((i..i + 1, size(i))),
            }
        }
        if stretches.len() < 2 {
            return None;
        }
        let (bundler, defines, skip) = (&*self.bundler, &self.defines, &self.skip);
        let (fn_depth, in_wrapper, top_decl) = (self.fn_depth, self.in_wrapper, self.top_decl);
        let hoisted = self.hoisted.clone();
        let scanned = crate::par::map_big_first(stretches.len(), |i| stretches[i].1, |i| {
            let mut fork = bundler.scan_fork();
            fork.journal = Some(Vec::new());
            let mut scanner = Scanner::new(&mut fork, module, ast, semantic, defines.clone());
            (scanner.fn_depth, scanner.in_wrapper, scanner.top_decl) = (fn_depth, in_wrapper, top_decl);
            scanner.hoisted = hoisted.clone();
            scanner.skip = skip.clone();
            let found = scan(&mut scanner, stretches[i].0.clone());
            let (has_tla, needs_require) = (scanner.has_tla, scanner.needs_require);
            let clean = fork.errors.is_empty() && fork.temp_count == 0 && fork.temps.is_empty() && fork.alias_values.is_empty();
            clean.then(|| (found, has_tla, needs_require, fork.journal.take().unwrap_or_default(), std::mem::take(&mut fork.helpers)))
        });
        let mut all = Vec::with_capacity(scanned.len());
        for (found, has_tla, needs_require, journal, helpers) in scanned.into_iter().collect::<Option<Vec<_>>>()? {
            all.push(found);
            self.has_tla |= has_tla;
            self.needs_require |= needs_require;
            for (key, from) in journal {
                self.bundler.register(key, from);
            }
            self.bundler.helpers.or(&helpers);
        }
        Some(all)
    }

    /// `this_bound`: an enclosing function or class member gives `this` a value, so the
    /// module's own `this` (undefined) is not what it means here.
    fn walk_in(&mut self, node: NodeId, wrapped: bool, this_bound: bool) {
        let ast = self.ast;
        self.note_name_hint(node);
        if let NodeKind::Program(list) | NodeKind::Block(list) | NodeKind::StaticBlock(list) | NodeKind::Case { body: list, .. } = ast[node].kind {
            self.note_unended(ast.list(list), 0..ast.list(list).len());
            let span = ast[node].span;
            // These hold nothing but the list (a `case` has a test as well).
            if (span.end - span.start) as usize >= scan_split_bytes().unwrap_or(BIG_LIST) && matches!(ast[node].kind, NodeKind::Program(_) | NodeKind::Block(_)) && self.walk_in_stretches(ast.list(list), wrapped, this_bound) {
                return;
            }
        }
        if self.bundler.registry {
            if let NodeKind::Call { callee, .. } | NodeKind::TaggedTemplate { tag: callee, .. } = ast[node].kind {
                if matches!(ast[callee].kind, NodeKind::Ident(_)) {
                    self.call_callees.insert(callee);
                }
            }
        }
        if matches!(ast[node].kind, NodeKind::Class { .. }) && !self.bundler.graph.experimental_decorators && !self.skip.contains(&node) && self.needs_standard_lowering(node) {
            self.lower_nested_class(node);
        }
        // A class that is not at the top level of an ES module: in a function, a namespace or a file without `import` and `export`.
        if self.bundler.graph.experimental_decorators && self.top_decl != Some(node) && self.class_is_decorated(node) {
            if let NodeKind::Class { name: Some(name), .. } = ast[node].kind {
                let (start, end) = self.span(name);
                let name = Piece::Text(self.source_between(start, end).to_string());
                let trailer = self.decorator_trailer(node, &name, false);
                let end = self.span(node).1;
                self.edits.push(Edit { start: end, end, pieces: trailer, shorthand: None, transparent: false });
            }
        }
        // `X.p = value;` in a function, where nothing that stays reads `X`: the write cannot be seen.
        if matches!(ast[node].kind, NodeKind::ExprStmt(_)) && self.bundler.shaken.modules[self.module.id.index()].removed.contains(&node) {
            self.push(node, vec![Piece::Text(";".to_string())]);
            return;
        }
        match ast[node].kind {
            NodeKind::Assign { target, .. } => {
                self.written.insert(target);
            }
            NodeKind::Update { arg, .. } | NodeKind::Unary { op: crate::ast::UnaryOp::Delete, arg } => {
                self.written.insert(arg);
            }
            NodeKind::Call { args, .. } | NodeKind::New { args, .. } if !self.bundler.param_consts.values.is_empty() => {
                self.passed.extend(self.ast.list(args).iter().copied().filter(|&a| matches!(self.ast[a].kind, NodeKind::Ident(_))));
            }
            _ => {}
        }
        if !self.bundler.param_consts.is_empty() && matches!(ast[node].kind, NodeKind::Ident(_)) && !self.written.contains(&node) && !ast[node].has(crate::ast::flags::ASSIGNED) {
            if let Some(value) = self.semantic.symbol_of(node).and_then(|s| self.bundler.param_consts.values.get(&(self.module.id, s))) {
                let text = match value {
                    crate::define::Const::Undefined => (!self.passed.contains(&node)).then_some("undefined"),
                    crate::define::Const::Null => Some("null"),
                    crate::define::Const::Bool(true) => Some("true"),
                    crate::define::Const::Bool(false) => Some("false"),
                    _ => None,
                };
                // `undefined` is a name that code can declare: only where nothing here does.
                if let Some(text) = text.filter(|t| *t != "undefined" || !self.module_declares_undefined()) {
                    self.push_ident_edit(node, vec![Piece::Text(text.to_string())]);
                    return;
                }
            }
        }
        // A constant made by joining strings of constants: the one string it makes (see `topconst`).
        if !self.bundler.top_consts.joined.is_empty() && matches!(ast[node].kind, NodeKind::Binary { .. }) && !self.written.contains(&node) {
            if let Some(text) = self.bundler.top_consts.joined.get(&(self.module.id, node)) {
                self.push_ident_edit(node, vec![Piece::Text(text.clone())]);
                return;
            }
        }
        // A top-level constant read: its value is written there (see `topconst`).
        if !self.bundler.top_consts.is_empty() && matches!(ast[node].kind, NodeKind::Ident(_)) && !self.written.contains(&node) && !ast[node].has(crate::ast::flags::ASSIGNED) {
            if let Some(text) = self.semantic.symbol_of(node).and_then(|s| self.bundler.top_consts.values.get(&(self.module.id, s))) {
                // `5.x` is not a member of 5.
                let member = text.starts_with(|c: char| c.is_ascii_digit() || c == '.') && self.module.source[ast[node].span.end as usize..].trim_start().starts_with('.');
                self.push_ident_edit(node, vec![Piece::Text(if member { format!("({text})") } else { text.clone() })]);
                return;
            }
        }
        if let NodeKind::Chain(inner) = ast[node].kind {
            self.chain_outer.insert(inner);
        }
        // `options.format` or `options?.format` where `options` is an object at every call, with that property the same in every one.
        if !self.bundler.param_consts.props.is_empty() && matches!(ast[node].kind, NodeKind::Member { .. }) && !self.written.contains(&node) {
            if let NodeKind::Member { object, .. } = ast[node].kind {
                let facts = matches!(ast[object].kind, NodeKind::Ident(_)).then(|| self.semantic.symbol_of(object)).flatten().and_then(|s| self.bundler.param_consts.props.get(&(self.module.id, s)));
                let value = facts.zip(crate::frozen::member_name_any(ast, node)).and_then(|(f, name)| {
                    // Where some call passes nothing, `options?.a.b` ends at `options?.a` (the rest is not evaluated): the value stands in for the
                    // whole chain only when this link is the last one.
                    let ends_chain = !ast[node].has(crate::ast::flags::OPTIONAL) || self.chain_outer.contains(&node);
                    if f.nothing && !ends_chain { None } else { f.read(name, ast[node].has(crate::ast::flags::OPTIONAL)) }
                });
                let text = match value {
                    Some(crate::define::Const::Undefined) => Some(if self.module_declares_undefined() { "(void 0)".to_string() } else { "undefined".to_string() }),
                    Some(crate::define::Const::Null) => Some("null".to_string()),
                    Some(crate::define::Const::Bool(b)) => Some(b.to_string()),
                    Some(crate::define::Const::Str(text)) => Some(json_string(&text)),
                    Some(crate::define::Const::Num(n)) => Some(format!("({n})")),
                    None => None,
                };
                if let Some(text) = text {
                    self.push_ident_edit(node, vec![Piece::Text(text)]);
                    return;
                }
            }
        }
        // `f(a, undefined)` of a function that is only ever called: the arguments that are `undefined` at the end are not written.
        if let (false, NodeKind::Call { args, .. }) = (self.bundler.param_consts.trailing.is_empty(), ast[node].kind) {
            if let Some(&count) = self.bundler.param_consts.trailing.get(&(self.module.id, node)) {
                let list = ast.list(args);
                let kept = list.len() - count;
                let start = if kept > 0 { self.span(list[kept - 1]).1 } else { self.span(list[0]).0 };
                let end = self.span(list[list.len() - 1]).1;
                self.edits.push(Edit { start, end, pieces: Vec::new(), shorthand: None, transparent: false });
                let mut children = Vec::new();
                ast.for_each_child(node, |c| children.push(c));
                for child in children.into_iter().filter(|c| !list[kept..].contains(c)) {
                    self.walk_in(child, wrapped, this_bound);
                }
                return;
            }
        }
        if !self.defines.is_empty() {
            // `config.debug` where nothing writes `config` is the value that property has.
            if matches!(ast[node].kind, NodeKind::Member { .. }) && !self.written.contains(&node) {
                let text = match self.defines.frozen_value(ast, self.semantic, node) {
                    Some(crate::define::Const::Null) => Some("null"),
                    Some(crate::define::Const::Bool(true)) => Some("true"),
                    Some(crate::define::Const::Bool(false)) => Some("false"),
                    // `undefined` is a name that code can declare, and `void 0.x` is not `(void 0).x`.
                    Some(crate::define::Const::Undefined) => Some("(void 0)"),
                    _ => None,
                };
                if let Some(text) = text {
                    self.push_ident_edit(node, vec![Piece::Text(text.to_string())]);
                    return;
                }
            }
            if let NodeKind::VarDeclarator { target: pattern, init: Some(from) } | NodeKind::Assign { target: pattern, value: from, .. } = ast[node].kind {
                if let Some(object) = self.defines.object_read_by(ast, self.semantic, pattern, from) {
                    self.walk_in(pattern, wrapped, this_bound);
                    self.push_ident_edit(from, vec![Piece::Text(object)]);
                    return;
                }
            }
            if matches!(ast[node].kind, NodeKind::Ident(_) | NodeKind::Member { .. } | NodeKind::ImportMeta) && !self.written.contains(&node) {
                if let Some(define) = self.defines.lookup(ast, self.semantic, node) {
                    let text = define.replacement();
                    self.push_ident_edit(node, vec![Piece::Text(text)]);
                    return;
                }
            }
            // What comes after a statement that always leaves goes, with the space between them.
            if let Some(rest) = self.defines.dead_rest(ast, self.semantic, node) {
                let mut children = Vec::new();
                ast.for_each_child(node, |c| children.push(c));
                let from = ast[rest[0]].span.start;
                let (stays, _) = children.split_at(children.partition_point(|&c| ast[c].span.start < from));
                let end = ast[rest[rest.len() - 1]].span.end;
                self.edits.push(Edit { start: stays.last().map_or(from, |&s| ast[s].span.end), end, pieces: Vec::new(), shorthand: None, transparent: false });
                for &child in stays {
                    self.walk_in(child, wrapped, this_bound);
                }
                return;
            }
            if self.bundler.only_living {
                if let Some(living) = self.living.fold(&self.module.source, ast, self.semantic, &self.defines, node) {
                    for (start, end, text) in living.cuts.into_iter().filter(|c| c.0 < c.1) {
                        let pieces = if text.is_empty() { Vec::new() } else { vec![Piece::Text(text)] };
                        self.edits.push(Edit { start, end, pieces, shorthand: None, transparent: false });
                    }
                    if let Some(stays) = living.stays {
                        self.walk_in(stays, wrapped, this_bound);
                    }
                    return;
                }
            }
            if let Some(dead) = self.defines.dead_branch(ast, self.semantic, node) {
                self.push(dead.node, vec![Piece::Text(dead.replacement.to_string())]);
                let mut children = Vec::new();
                ast.for_each_child(node, |c| children.push(c));
                for child in children.into_iter().filter(|&c| c != dead.node) {
                    self.walk_in(child, wrapped, this_bound);
                }
                return;
            }
        }
        // (Fields that are assigned are rewritten for every target.)
        if !self.bundler.target.is_esnext() || matches!(ast[node].kind, NodeKind::Class { .. }) && self.assigns_fields() {
            self.lower(node);
        }
        match ast[node].kind {
            NodeKind::Ident(name) => {
                if wrapped {
                    if let Some(sym) = self.semantic.symbol_of(node) {
                        if let Some(pieces) = self.enum_member_reference(node, sym) {
                            self.push_ident_edit(node, pieces);
                        } else {
                            self.hoisted_ident(node, sym);
                        }
                    } else {
                        match ast.atom(name) {
                            "require" => {
                                self.needs_require = true;
                                self.bundler.helpers.require_shim = true;
                            }
                            "__dirname" | "__filename" if self.bundler.original_paths => {
                                let path = &self.module.path;
                                let text = if ast.atom(name) == "__filename" { path.parent().map(|_| path.as_path()) } else { path.parent() };
                                let text = json_string(&text.unwrap_or(path).to_string_lossy());
                                self.push(node, vec![Piece::Text(text)]);
                            }
                            "__dirname" | "__filename" => self.bundler.helpers.path_shim = true,
                            _ => {}
                        }
                    }
                } else {
                    // A free `__dirname` in a module written with `import` (a config the bundler reads) is also its own file's folder.
                    if self.bundler.original_paths && matches!(ast.atom(name), "__dirname" | "__filename") && self.semantic.symbol_of(node).is_none() {
                        let path = &self.module.path;
                        let text = if ast.atom(name) == "__filename" { path.parent().map(|_| path.as_path()) } else { path.parent() };
                        let text = json_string(&text.unwrap_or(path).to_string_lossy());
                        self.push(node, vec![Piece::Text(text)]);
                        return;
                    }
                    self.ident(node);
                }
                return;
            }
            NodeKind::BindingIdent(_) => {
                if !wrapped {
                    self.ident(node);
                } else if let Some(sym) = self.semantic.symbol_of(node) {
                    self.hoisted_ident(node, sym);
                }
                return;
            }
            // `new URL("./logo.png", import.meta.url)`: the string becomes the copied file's name.
            NodeKind::New { callee, args } if matches!(ast[callee].kind, NodeKind::Ident(n) if ast.atom(n) == "URL") => {
                if let [first, _] = ast.list(args) {
                    if let NodeKind::Str(spec) = ast[*first].kind {
                        let spec = ast.atom(spec).to_string();
                        // A script is only a copied file as a worker (a plain `new URL` of one stays as written), so the worker's edge is the one that has a file.
                        let edge = [RequestKind::WorkerUrl, RequestKind::AssetUrl].into_iter().filter_map(|k| self.module.record.request_index(&spec, k)).map(|i| &self.module.edges[i]).find(|e| matches!(e, Edge::Module(_)));
                        if let Some(Edge::Module(target)) = edge {
                            if self.bundler.graph.module(*target).asset.is_some() {
                                self.push(*first, vec![Piece::FileAddress(*target)]);
                            }
                        }
                    }
                }
            }
            NodeKind::This => {
                if !wrapped && !this_bound && !self.module.record.script {
                    self.push(node, vec![Piece::Text("(void 0)".into())]);
                }
                return;
            }
            // webpack gives ES modules a `module` with an `id` and `hot`; generated code (css-loader) reads them.
            NodeKind::Member { object, prop }
                if !wrapped
                    && !ast[node].has(flags::COMPUTED)
                    && self.module.kind == ModuleKind::Esm
                    && matches!(ast[object].kind, NodeKind::Ident(n) if ast.atom(n) == "module")
                    && self.semantic.symbol_of(object).is_none()
                    && matches!(ast[prop].kind, NodeKind::PropName(p) if matches!(ast.atom(p), "id" | "hot")) =>
            {
                let NodeKind::PropName(p) = ast[prop].kind else { unreachable!() };
                let text = if ast.atom(p) == "id" { json_string(&self.module.path.to_string_lossy()) } else { "(void 0)".to_string() };
                self.push(node, vec![Piece::Text(text)]);
                return;
            }
            // (As Vitest writes it: a test sets the values of its worker. What is assigned to stays, and the module is left to Vite.)
            NodeKind::Member { object, prop }
                if self.bundler.runner && !self.written.contains(&node) && !ast[node].has(flags::COMPUTED) && matches!(ast[object].kind, NodeKind::ImportMeta) && matches!(ast[prop].kind, NodeKind::PropName(p) if ast.atom(p) == "env") =>
            {
                self.push(node, vec![Piece::Text(runner::META_ENV.into())]);
                return;
            }
            NodeKind::ImportMeta if self.bundler.runner => {
                self.push(node, vec![Piece::Text("__vite_ssr_import_meta__".into())]);
                return;
            }
            // `import.meta.hot` in the dev server: the page's hot object for this module, or nothing before the client runs.
            NodeKind::Member { object, prop } if !wrapped && self.bundler.hot && !ast[node].has(flags::COMPUTED) && matches!(ast[object].kind, NodeKind::ImportMeta) && matches!(ast[prop].kind, NodeKind::PropName(p) if ast.atom(p) == "hot") => {
                let id = json_string(&self.module.path.to_string_lossy());
                let text = if self.bundler.registry { format!("__r.h({id})") } else { format!("(globalThis.__rathkit_hot && globalThis.__rathkit_hot({id}))") };
                self.push(node, vec![Piece::Text(text)]);
                return;
            }
            NodeKind::Member { object, prop }
                if !wrapped && (self.bundler.format == Format::Iife || self.bundler.scripts.is_some()) && !self.bundler.original_paths && !ast[node].has(flags::COMPUTED) && matches!(ast[object].kind, NodeKind::ImportMeta) && matches!(ast[prop].kind, NodeKind::PropName(p) if ast.atom(p) == "url") =>
            {
                if self.bundler.scripts.is_some() {
                    self.push(node, vec![Piece::Text("require.url".into())]);
                    return;
                }
                self.bundler.helpers.script_url = true;
                self.push(node, vec![Piece::Text("__scriptUrl".into())]);
                return;
            }
            NodeKind::Member { object, prop } if !wrapped && !ast[node].has(flags::COMPUTED) && self.bundler.original_paths && matches!(ast[object].kind, NodeKind::ImportMeta) => {
                if let NodeKind::PropName(name) = ast[prop].kind {
                    let path = &self.module.path;
                    let text = match ast.atom(name) {
                        "url" => Some(file_url(path)),
                        "filename" => Some(json_string(&path.to_string_lossy())),
                        "dirname" => path.parent().map(|d| json_string(&d.to_string_lossy())),
                        _ => None,
                    };
                    if let Some(text) = text {
                        self.push(node, vec![Piece::Text(text)]);
                        return;
                    }
                }
            }
            // `Enum.Member` with a value known at build time.
            NodeKind::Member { object, prop } if matches!(ast[object].kind, NodeKind::Ident(_)) && !self.written.contains(&node) && self.inlined_enum_member(node, object, prop).is_some() => {
                let text = self.inlined_enum_member(node, object, prop).unwrap();
                self.push(node, vec![Piece::Text(text)]);
                return;
            }
            // `"name" in ns`: known when the bundle is made.
            NodeKind::Binary { op: crate::ast::BinOp::In, .. } if !wrapped && !self.bundler.registry => {
                if let Some((sym, name)) = crate::shake::name_in(ast, self.semantic, node) {
                    if let Some(Binding::Namespace(target)) = self.bundler.linked.binding(self.module.id, sym) {
                        if let Some(has) = crate::link::has_export(self.bundler.graph, *target, &name) {
                            self.push(node, vec![Piece::Text(if has { "true" } else { "false" }.into())]);
                            return;
                        }
                    }
                }
            }
            NodeKind::Member { object, prop } if !wrapped && !self.bundler.registry && !ast[node].has(flags::COMPUTED) => {
                if let (NodeKind::Ident(_), NodeKind::PropName(name)) = (ast[object].kind, ast[prop].kind) {
                    if let Some(sym) = self.semantic.symbol_of(object) {
                        if let Some(Binding::Namespace(target)) = self.bundler.linked.binding(self.module.id, sym).cloned() {
                            let name = ast.atom(name).to_string();
                            let pieces = match resolve_export(self.bundler.graph, target, &name) {
                                Some(binding) => self.bundler.binding_pieces(Some(self.module.id), &binding),
                                None => vec![Piece::Text("(void 0)".into())],
                            };
                            self.push(node, pieces);
                            return;
                        }
                    }
                }
            // `ns.a.b`: `a` is a namespace that `ns` re-exports (`export * as a`), so `b` is named directly and no namespace object is built.
            if let NodeKind::Member { object, .. } = ast[node].kind {
            if matches!(ast[object].kind, NodeKind::Member { .. }) && !self.written.contains(&node) {
                if let Some((sym, names)) = crate::shake::member_path(ast, self.semantic, node) {
                    if let Some(Binding::Namespace(target)) = self.bundler.linked.binding(self.module.id, sym).cloned() {
                        if let Some((binding, used)) = crate::shake::follow_namespaces(self.bundler.graph, target, &names) {
                            if used == names.len() {
                                let pieces = self.bundler.binding_pieces(Some(self.module.id), &binding);
                                self.push(node, pieces);
                                return;
                            }
                        }
                    }
                }
            }
            }
            }
            NodeKind::Call { callee, args } => {
                // `require.resolve("x")` becomes the path it resolved to.
                if let NodeKind::Member { object, prop } = ast[callee].kind {
                    let list = ast.list(args);
                    if wrapped && matches!(ast[object].kind, NodeKind::Ident(_)) && self.semantic.symbol_of(object).is_none() && list.len() == 1 {
                        if let (NodeKind::Ident(o), NodeKind::PropName(p), NodeKind::Str(spec)) = (ast[object].kind, ast[prop].kind, ast[list[0]].kind) {
                            if ast.atom(o) == "require" && ast.atom(p) == "resolve" {
                                let spec = ast.atom(spec).to_string();
                                let edge = self.module.record.request_index(&spec, RequestKind::Resolve).map(|i| &self.module.edges[i]);
                                if let Some(Edge::External(path)) = edge {
                                    let text = json_string(path);
                                    self.push(node, vec![Piece::Text(text)]);
                                    return;
                                }
                            }
                        }
                    }
                }
                if let NodeKind::Ident(name) = ast[callee].kind {
                    let list = ast.list(args);
                    if ast.atom(name) == "require" && self.semantic.symbol_of(callee).is_none() && list.len() == 1 {
                        if let NodeKind::Str(spec) = ast[list[0]].kind {
                            let spec = ast.atom(spec).to_string();
                            if let Some(pieces) = self.load_pieces(&spec, RequestKind::Require) {
                                self.push(node, pieces);
                                return;
                            }
                            // A file left outside the bundle (a native addon) is loaded from where it is, and a package under the name that a plugin gave it.
                            let external = self.module.record.request_index(&spec, RequestKind::Require).map(|i| &self.module.edges[i]);
                            if let Some(Edge::External(path)) = external {
                                if *path != spec {
                                    self.bundler.helpers.require_shim = true;
                                    self.push(list[0], vec![Piece::Outside(path.clone())]);
                                    return;
                                }
                            }
                        }
                    }
                }
            }
            // (`{ with: { type: "json" } }` says what the file is, which the bundle knows.)
            NodeKind::ImportCall { source, options } if options.is_none_or(|o| matches!(ast[o].kind, NodeKind::Object(_))) => {
                if let NodeKind::Str(spec) = ast[source].kind {
                    if let Some(pieces) = self.federated_import(&ast.atom(spec).to_string()) {
                        self.push(node, pieces);
                        return;
                    }
                    if let Some(pieces) = self.load_pieces(&ast.atom(spec).to_string(), RequestKind::Dynamic) {
                        self.push(node, pieces);
                        return;
                    }
                    let at = self.module.record.request_index(ast.atom(spec), RequestKind::Dynamic);
                    if let Some(Edge::External(path)) = at.map(|i| &self.module.edges[i]).filter(|edge| matches!(edge, Edge::External(path) if path != ast.atom(spec) || self.bundler.copied.contains_key(path.as_str()))) {
                        self.push(source, vec![Piece::Outside(path.clone())]);
                    }
                }
            }
            NodeKind::Property { value, .. } | NodeKind::PatternProp { value, .. } if ast[node].has(flags::SHORTHAND) => {
                let target = match ast[value].kind {
                    NodeKind::AssignPattern { target, .. } | NodeKind::Assign { target, .. } => target,
                    _ => value,
                };
                // A shorthand that is rewritten as `a: a` has its name written as any other.
                let rewritten = match ast[node].kind {
                    NodeKind::Property { .. } => self.lowers(crate::target::Feature::ObjectLiteral),
                    _ => self.lowers(crate::target::Feature::Destructuring),
                };
                if !rewritten {
                    self.shorthand.insert(target);
                }
            }
            NodeKind::Property { key, value, .. } | NodeKind::PatternProp { key, value } if self.says_its_name_twice(node, key, value) => {
                let (start, end) = (self.span(key).0, self.span(value).0);
                self.edits.push(Edit { start, end, pieces: Vec::new(), shorthand: None, transparent: false });
                self.shorthand.insert(value);
            }
            NodeKind::JsxElement(_) | NodeKind::JsxFragment { .. } => self.jsx_edit(node),
            NodeKind::ImportMeta if !wrapped && self.bundler.format != Format::Esm => {
                let text = if self.bundler.scripts.is_some() { "({ url: require.url })" } else if self.bundler.format == Format::Cjs { "({ url: require(\"url\").pathToFileURL(__filename).href })" } else { "({})" };
                self.push(node, vec![Piece::Text(text.to_string())]);
                return;
            }
            NodeKind::TsEnum { .. } => self.ts_enum_edit(node),
            NodeKind::TsNamespace { .. } => self.ts_namespace_edit(node),
            NodeKind::ClassField { key, value } => {
                // The decorators of a field are code too (their names may be renamed in the output).
                let decorators: Vec<NodeId> = ast.decorators_of(node).iter().map(|d| d.expr).collect();
                for expr in decorators {
                    self.walk_in(expr, wrapped, this_bound);
                }
                self.walk_in(key, wrapped, this_bound);
                if let Some(value) = value {
                    if self.legacy_syntax() {
                        self.es5_enter_this_scope();
                    }
                    self.walk_in(value, wrapped, true);
                    if self.legacy_syntax() {
                        self.es5_exit();
                    }
                }
                return;
            }
            NodeKind::StaticBlock(_) => {
                let mut children = Vec::new();
                ast.for_each_child(node, |c| children.push(c));
                if self.legacy_syntax() {
                    self.es5_enter_this_scope();
                }
                for child in children {
                    self.walk_in(child, wrapped, true);
                }
                if self.legacy_syntax() {
                    self.es5_exit();
                }
                return;
            }
            _ => {}
        }
        let is_function = matches!(ast[node].kind, NodeKind::Function { .. });
        if self.fn_depth == 0 && (matches!(ast[node].kind, NodeKind::Await(_)) || matches!(ast[node].kind, NodeKind::ForOf { .. }) && ast[node].has(flags::AWAIT)) {
            self.has_tla = true;
        }
        let bound = this_bound || is_function && !ast[node].has(flags::ARROW);
        let mut children = Vec::new();
        ast.for_each_child(node, |c| children.push(c));
        self.fn_depth += is_function as u32;
        if is_function {
            let ctx = self.fn_ctx(node);
            self.async_ctx.push(ctx);
            if self.legacy_syntax() {
                self.es5_enter(node);
            }
        }
        for child in children {
            self.walk_in(child, wrapped, bound);
        }
        if is_function {
            self.async_ctx.pop();
            if self.legacy_syntax() {
                self.es5_exit();
            }
        }
        self.fn_depth -= is_function as u32;
        if is_function {
            self.parameter_properties(node);
        }
    }
}

// ---- naming ----------------------------------------------------------------------------------

const RESERVED: &[&str] = &[
    "await", "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete", "do", "else", "enum", "export", "extends", "false",
    "finally", "for", "function", "if", "implements", "import", "in", "instanceof", "interface", "let", "new", "null", "package", "private", "protected",
    "public", "return", "static", "super", "switch", "this", "throw", "true", "try", "typeof", "var", "void", "while", "with", "yield", "async", "of",
    "arguments", "eval", "undefined", "NaN", "Infinity", "require", "module", "exports", "__scriptUrl", "__withSheets", "__cjs", "__toDefault", "__toNs", "__ns", "__star", "__createRequire",
    "__filename", "__dirname", "__fileURLToPath", "__pathDirname", "__esm", "__req", "__decorate", "__param", "__metadata",
    "__esDecorate", "__runInitializers", "__setFunctionName", "__propKey",
    // Globals that the helpers written into a bundle use: a top-level name of a module (lodash has `var Symbol = root.Symbol`) must not hide them.
    "Object", "Reflect", "Symbol", "Promise", "WeakMap", "WeakSet", "Map", "Set", "TypeError", "Error", "Math", "Array", "JSON", "Proxy", "String", "Number", "Function", "Date", "RegExp",
];

impl Bundler<'_> {
    fn module_stem(&self, id: ModuleId) -> String {
        let path = &self.graph.module(id).path;
        let mut stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if stem == "index" {
            if let Some(parent) = path.parent().and_then(|p| p.file_name()) {
                stem = parent.to_string_lossy().into_owned();
            }
        }
        identifier_from(&stem)
    }

    fn base_name(&self, key: &Key) -> String {
        let name = self.plain_name(key);
        // In JSX a name that begins with a small letter is an element of the page, not a component.
        if self.graph.jsx.preserve && name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_' || c == '$') && self.jsx_tags.lock().unwrap().contains(key) {
            let name = name.trim_start_matches(['_', '$']);
            return match name.chars().next() {
                Some(first) if first.is_ascii_alphabetic() => format!("{}{}", first.to_ascii_uppercase(), &name[1..]),
                _ => format!("Component{name}"),
            };
        }
        name
    }

    fn plain_name(&self, key: &Key) -> String {
        match key {
            Key::Symbol(m, s) => {
                self.graph.module(*m).parsed.as_ref().unwrap().name_of(*s).to_string()
            }
            Key::Default(m) => format!("{}_default", self.module_stem(*m)),
            Key::Namespace(m) => format!("{}_exports", self.module_stem(*m)),
            Key::Require(m) => format!("require_{}", self.module_stem(*m)),
            Key::External(spec, ExtName::Named(n)) if is_identifier_name(n) => {
                let _ = spec;
                n.clone()
            }
            // (Of a file the name alone: where it is differs from one computer to the next.)
            Key::External(spec, _) => identifier_from(if std::path::Path::new(spec).is_absolute() { spec.rsplit(['/', '\\']).next().unwrap_or(spec) } else { spec }),
            Key::Export(_, name) => format!("export_{}", identifier_from(name)),
            Key::Init(m) => format!("init_{}", self.module_stem(*m)),
        }
    }

    /// Final names for everything that needs one.
    fn allocate_names(&self) -> std::sync::Arc<Names> {
        let graph = self.graph;
        let mut globals: crate::fxhash::FastSet<&str> = RESERVED.iter().copied().collect();
        // (A global that an iife reads an external module from is not to be hidden by a name of its own.)
        if self.format == Format::Iife {
            globals.extend(self.globals.iter().map(|(_, global)| global.split(['.', '[']).next().unwrap_or(global)));
        }
        let mut nested: crate::fxhash::FastMap<ModuleId, Nested> = Default::default();
        // What a module uses is worked out once for as long as the module is kept, in text of its own. A build that keeps nothing reads the names
        // where they are, in the trees.
        let mut worked_out: Vec<(ModuleId, std::sync::Arc<crate::graph::ModuleNames>)> = Vec::new();
        let mut borrowed: Vec<(Vec<&str>, crate::fxhash::FastSet<&str>)> = Vec::new();
        let read: Vec<(&Module, &crate::graph::Tree)> = graph.modules.iter().filter(|m| self.included(m.id)).filter_map(|m| Some((m, m.parsed.as_ref()?))).collect();
        if graph.keeps_modules {
            let used_by = |module: &Module, parsed: &crate::parser::Parsed| {
                let unresolved = unresolved_names(parsed).collect::<HashSet<&str>>().into_iter().map(str::to_string).collect();
                std::sync::Arc::new(crate::graph::ModuleNames { unresolved, nested: nested_names(module, parsed).map(str::to_string).collect() })
            };
            worked_out.extend(read.iter().map(|&(module, parsed)| (module.id, module.memo.names.get_or_init(|| used_by(module, parsed)).clone())));
        } else {
            let used_by = |i: usize| (unresolved_names(read[i].1).collect(), nested_names(read[i].0, read[i].1).collect());
            borrowed = if crate::par::worth_it(read.len(), read.iter().map(|(m, _)| m.source.len()).sum()) {
                crate::par::map_big_first(read.len(), |i| read[i].0.source.len(), used_by)
            } else {
                (0..read.len()).map(used_by).collect()
            };
        }
        let has_eval = |m: ModuleId| graph.module(m).parsed.as_ref().is_some_and(|p| p.evals);
        if graph.keeps_modules {
            if let Some(kept) = graph.kept_names.lock().unwrap().as_ref().and_then(|k| k.downcast_ref::<KeptNames>()) {
                if self.same_names(kept, &worked_out, &has_eval) {
                    REUSED_NAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return kept.names.clone();
                }
            }
        }
        for (id, used) in &worked_out {
            globals.extend(used.unresolved.iter().map(String::as_str));
            nested.insert(*id, Nested::Kept(&used.nested));
        }
        for ((module, _), (unresolved, inner)) in read.iter().zip(&borrowed) {
            globals.extend(unresolved);
            nested.insert(module.id, Nested::Read(inner));
        }
        let mut names: Names = Names::with_capacity_and_hasher(self.keys.len(), Default::default());
        let mut taken: crate::fxhash::FastSet<std::borrow::Cow<str>> = crate::fxhash::FastSet::with_capacity_and_hasher(self.keys.len(), Default::default());
        // Who gets a name two modules declare: first a module with a direct `eval` (its code may spell the name), then an entry.
        let rank = |k: &Key| match k {
            Key::Symbol(m, _) if has_eval(*m) => 0,
            Key::Symbol(m, _) if graph.entries.contains(m) => 1,
            _ => 2,
        };
        let bases: Vec<String> = self.keys.iter().map(|k| self.base_name(k)).collect();
        let mut order: Vec<(&Key, &String)> = self.keys.iter().zip(&bases).collect();
        order.sort_by_cached_key(|(k, _)| rank(k));
        for (key, base) in order {
            let refs = &self.key_refs[key];
            let mut n = 1;
            let name = loop {
                let candidate = if n == 1 { std::borrow::Cow::Borrowed(base.as_str()) } else { std::borrow::Cow::Owned(format!("{base}{n}")) };
                n += 1;
                if taken.contains(&candidate) || globals.contains(&*candidate) {
                    continue;
                }
                let captured = refs.iter().flatten().any(|r| {
                    let own = matches!(key, Key::Symbol(m, _) if m == r) && candidate == *base;
                    !own && nested.get(r).is_some_and(|set| set.contains(&candidate))
                });
                if !captured {
                    break candidate;
                }
            };
            names.insert(key.clone(), name.to_string());
            taken.insert(name);
        }
        let names = std::sync::Arc::new(names);
        if graph.keeps_modules {
            let evals = worked_out.iter().map(|(id, _)| *id).filter(|id| has_eval(*id)).collect();
            let kept = KeptNames { evals, entries: graph.entries.clone(), keys: self.keys.clone(), refs: self.key_refs.clone(), bases, names: names.clone(), used: worked_out };
            *graph.kept_names.lock().unwrap() = Some(Box::new(kept));
        }
        names
    }

    /// Whether naming would come to what it came to in the last build of the graph: everything it looks at is the same. Compared, not
    /// hashed: a wrong answer would be a wrong program.
    fn same_names(&self, kept: &KeptNames, used: &[(ModuleId, std::sync::Arc<crate::graph::ModuleNames>)], has_eval: &dyn Fn(ModuleId) -> bool) -> bool {
        if used.len() != kept.used.len() || self.graph.entries != kept.entries || self.keys != kept.keys {
            return false;
        }
        let mut read_again: Vec<ModuleId> = Vec::new();
        for ((id, now), (kept_id, before)) in used.iter().zip(&kept.used) {
            if id != kept_id {
                return false;
            }
            if std::sync::Arc::ptr_eq(now, before) {
                continue;
            }
            let set = |names: &[String]| names.iter().cloned().collect::<crate::fxhash::FastSet<String>>();
            if now.nested != before.nested || (now.unresolved != before.unresolved && set(&now.unresolved) != set(&before.unresolved)) || has_eval(*id) != kept.evals.contains(id) {
                return false;
            }
            read_again.push(*id);
        }
        // A symbol of a module that was read again is a number that may now stand for another name.
        let renamed = |(key, base): (&Key, &String)| matches!(key, Key::Symbol(m, _) if read_again.contains(m)) && self.base_name(key) != *base;
        !self.keys.iter().zip(&kept.bases).any(renamed) && self.key_refs == kept.refs
    }
}

/// The names that something in an inner scope of a module has.
enum Nested<'a> {
    Kept(&'a crate::fxhash::FastSet<String>),
    Read(&'a crate::fxhash::FastSet<&'a str>),
}

impl Nested<'_> {
    fn contains(&self, name: &str) -> bool {
        match self {
            Nested::Kept(names) => names.contains(name),
            Nested::Read(names) => names.contains(name),
        }
    }
}

/// The names a module uses and does not declare, as often as it uses them.
fn unresolved_names(parsed: &crate::parser::Parsed) -> impl Iterator<Item = &str> {
    parsed.semantic.unresolved().iter().filter_map(|&node| if let NodeKind::Ident(name) = parsed.ast[node].kind { Some(parsed.ast.atom(name)) } else { None })
}

/// What an inner scope declares, which can capture a reference to a bundle-level name.
fn nested_names<'a>(module: &Module, parsed: &'a crate::parser::Parsed) -> impl Iterator<Item = &'a str> {
    let root = parsed.semantic.root_scope();
    let wrapped = module.kind != ModuleKind::Esm;
    parsed.semantic.symbols().filter(move |(_, s)| wrapped || s.scope != root).map(|(_, s)| parsed.ast.atom(s.name))
}

/// `"file:///a/b%20c.js"` for an absolute path, as `import.meta.url` reads in Node.
fn file_url(path: &std::path::Path) -> String {
    // On Windows a path is `C:\a\b` or `\\?\C:\a\b`; its URL is `file:///C:/a/b`.
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.trim_start_matches("//?/");
    let mut url = String::from("file://");
    if !text.starts_with('/') {
        url.push('/');
    }
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'=' | b':' | b'@' => url.push(b as char),
            _ => {
                let _ = write!(url, "%{b:02X}");
            }
        }
    }
    json_string(&url)
}

fn identifier_from(text: &str) -> String {
    let mut out: String = text.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '$' { c } else { '_' }).collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

/// Anchors for text that is not rewritten: the start of every word and punctuation mark inside
/// copies of source, the start of every replacement, and the start of generated text between.
fn synthetic_anchors(text: &str, spans: &[Span]) -> Vec<crate::minify::Anchor> {
    use crate::minify::Anchor;
    let bytes = text.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80;
    let mut anchors = Vec::with_capacity(text.len() / 5);
    let mut covered = 0usize;
    let gap = |anchors: &mut Vec<Anchor>, at: usize| anchors.push(Anchor { out: at as u32, out_len: 0, inp: at as u32, in_len: 0 });
    for span in spans {
        let (start, end) = (span.start as usize, span.end as usize);
        if start > covered {
            gap(&mut anchors, covered);
        }
        if span.replacement {
            let mut j = start;
            while j < end && word(bytes[j]) {
                j += 1;
            }
            let len = if j > start { j - start } else { 1.min(end - start) };
            // A replacement that starts mid-character cannot happen: it starts where an edit began.
            anchors.push(Anchor { out: start as u32, out_len: len as u32, inp: start as u32, in_len: len as u32 });
        } else {
            let mut i = start;
            while i < end {
                let b = bytes[i];
                if b.is_ascii_whitespace() {
                    i += 1;
                    continue;
                }
                let mut j = i + 1;
                if word(b) {
                    while j < end && word(bytes[j]) {
                        j += 1;
                    }
                }
                anchors.push(Anchor { out: i as u32, out_len: (j - i) as u32, inp: i as u32, in_len: (j - i) as u32 });
                i = j;
            }
        }
        covered = end;
    }
    if covered < bytes.len() {
        gap(&mut anchors, covered);
    }
    anchors
}

fn base64(data: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(DIGITS[(n >> 18) as usize & 63] as char);
        out.push(DIGITS[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { DIGITS[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { DIGITS[n as usize & 63] as char } else { '=' });
    }
    out
}

/// How the line starts that tells Node the names of a CommonJS file.
const CJS_NAMES: &str = "0 && (module.exports = { ";

/// The files that the modules of the program import and the loader `copy` is for. (One that cannot be read is imported from where it is.)
fn copies_of(graph: &Graph, shaken: &Shaken) -> std::sync::Arc<std::collections::BTreeMap<String, Asset>> {
    let mut copied = std::collections::BTreeMap::new();
    if graph.copies.extensions.is_empty() {
        return copied.into();
    }
    for edge in graph.modules.iter().filter(|m| shaken.modules[m.id.index()].included).flat_map(|m| &m.edges) {
        let Edge::External(path) = edge else { continue };
        if copied.contains_key(path) || !graph.copies.has(path) {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else { continue };
        let file_name = std::path::Path::new(path).file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let name = crate::loader::asset_name(&graph.copies.names, &file_name, &bytes);
        let url = if graph.copies.public_path.is_empty() { format!("./{name}") } else { format!("{}{name}", graph.copies.public_path) };
        copied.insert(path.clone(), Asset { name, url, sheet_url: None, data: bytes.into(), original: path.clone(), inlined: None });
    }
    copied.into()
}

/// The way to write the import of the file `to` from the file `from`, both named from the output folder: `./b.js`, `../lib/c.js`.
/// The address of a copied file in the text of the output file `from`: from its folder when addresses are relative (no `--public-path`).
fn address_from(from: &str, url: &str, name: &str) -> String {
    match url.strip_suffix(name) {
        Some("" | "./") if from.contains('/') => relative_specifier(from, name),
        _ => url.to_string(),
    }
}

fn relative_specifier(from: &str, to: &str) -> String {
    let from_dirs: Vec<&str> = from.split('/').collect::<Vec<_>>().split_last().map_or(Vec::new(), |(_, d)| d.to_vec());
    let to_parts: Vec<&str> = to.split('/').collect();
    let to_dirs = &to_parts[..to_parts.len() - 1];
    let common = from_dirs.iter().zip(to_dirs).take_while(|(a, b)| a == b).count();
    let mut out = "../".repeat(from_dirs.len() - common);
    if out.is_empty() {
        out.push_str("./");
    }
    out.push_str(&to_parts[common..].join("/"));
    out
}

/// Imports what is taken of an outside module, in as few statements as there can be; the module alone if nothing is (it runs all the same).
fn import_statements(from: &str, taken: &[(&ExtName, &str)], out: &mut String) {
    let mut default = taken.iter().filter(|(ext, _)| matches!(ext, ExtName::Default { .. })).map(|(_, name)| *name);
    let mut namespaces = taken.iter().filter(|(ext, _)| matches!(ext, ExtName::Namespace { .. })).map(|(_, name)| *name);
    let named: Vec<String> = taken
        .iter()
        .filter_map(|(ext, name)| match ext {
            ExtName::Named(n) if n == name => Some(n.clone()),
            ExtName::Named(n) => Some(format!("{} as {name}", if is_identifier_name(n) { n.clone() } else { json_string(n) })),
            _ => None,
        })
        .collect();
    let first = default.next();
    let mut clauses: Vec<String> = first.map(str::to_string).into_iter().collect();
    if !named.is_empty() {
        clauses.push(format!("{{ {} }}", named.join(", ")));
    } else if let Some(name) = namespaces.next() {
        // A default can stand with names or with a namespace, not with both.
        clauses.push(format!("* as {name}"));
    }
    let _ = match clauses.is_empty() {
        true => writeln!(out, "import {from};"),
        false => writeln!(out, "import {} from {from};", clauses.join(", ")),
    };
    for name in default {
        let _ = writeln!(out, "import {name} from {from};");
    }
    for name in namespaces {
        let _ = writeln!(out, "import * as {name} from {from};");
    }
}

pub fn is_identifier_name(text: &str) -> bool {
    let part = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$');
    text.as_bytes().first().is_some_and(|b| part(b) && !b.is_ascii_digit()) && text.as_bytes().iter().all(part)
}

/// `code` with a banner before it and a footer after it, each on lines of their own.
fn wrap_text(code: String, banner: Option<&str>, footer: Option<&str>) -> String {
    if banner.is_none() && footer.is_none() {
        return code;
    }
    let mut out = String::with_capacity(code.len() + banner.map_or(0, str::len) + footer.map_or(0, str::len) + 2);
    if let Some(banner) = banner {
        out.push_str(banner);
        out.push('\n');
    }
    out.push_str(&code);
    if let Some(footer) = footer {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(footer);
        out.push('\n');
    }
    out
}

/// A source map whose generated lines start `lines` lower: an empty line of mappings for each.
fn shift_map_lines(map: &str, lines: usize) -> String {
    let Ok(Json::Object(mut fields)) = Json::parse(map) else { return map.to_string() };
    for (key, value) in &mut fields {
        if key == "mappings" {
            if let Json::String(text) = value {
                *text = format!("{}{}", ";".repeat(lines), text);
            }
        }
    }
    Json::Object(fields).to_string()
}

/// Records the words of generated text that the minifier may rename (`classify` says for which scope, and whether the word declares
/// a name of it; `None` leaves a word alone). `at` is where the text will stand.
fn mark_names(text: &str, at: usize, names: &mut Vec<(std::ops::Range<usize>, usize, bool)>, classify: impl Fn(&str) -> Option<(usize, bool)>) {
    for span in crate::minify::word_spans(text) {
        if let Some((scope, declares)) = classify(&text[span.clone()]) {
            names.push((at + span.start..at + span.end, scope, declares));
        }
    }
}

/// Whether a text is only white space and comments.
fn blank(text: &str) -> bool {
    crate::minify::skip_blank(text) == text.len()
}

/// The names of a CSS module as JSON: of each its name in the page and what it takes along with `composes`.
fn css_parts(path: &str, scopes: &[crate::css::Scope]) -> String {
    let composed = |c: &crate::css::Composed| match c {
        crate::css::Composed::Own(name) | crate::css::Composed::Local(name) => format!("{{\"type\":\"local\",\"name\":{}}}", json_string(name)),
        crate::css::Composed::Global(name) => format!("{{\"type\":\"global\",\"name\":{}}}", json_string(name)),
        crate::css::Composed::File(name, file) => format!("{{\"type\":\"dependency\",\"name\":{},\"specifier\":{}}}", json_string(name), json_string(file)),
    };
    let names: Vec<String> = scopes.iter().map(|s| format!("[{},{},[{}]]", json_string(&s.raw), json_string(&s.name), s.composes.iter().map(composed).collect::<Vec<_>>().join(","))).collect();
    format!("{{\"file\":{},\"names\":[{}]}}", json_string(path), names.join(","))
}

pub(crate) fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// ---- output ----------------------------------------------------------------------------------

/// Whether the text of a file starts with the directive `"use strict"`: after white space, comments and a `#!` line, a string that says so, ended by
/// `;`, a line break, `}` or the end of the file.
fn starts_with_strict_directive(text: &str) -> bool {
    let mut rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    if rest.starts_with("#!") {
        rest = rest.find('\n').map_or("", |i| &rest[i..]);
    }
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("//") {
            rest = after.find('\n').map_or("", |i| &after[i..]);
        } else if let Some(after) = rest.strip_prefix("/*") {
            match after.find("*/") {
                Some(i) => rest = &after[i + 2..],
                None => return false,
            }
        } else {
            break;
        }
    }
    for quote in ['"', '\''] {
        let Some(after) = rest.strip_prefix(quote).and_then(|r| r.strip_prefix("use strict")).and_then(|r| r.strip_prefix(quote)) else { continue };
        let after = after.trim_start_matches([' ', '\t']);
        return after.is_empty() || after.starts_with([';', '\n', '\r', '}']);
    }
    false
}

const HELPER_CJS: &str = "var __cjs = (fn, req) => { var m; return () => m ? m.exports : (m = { exports: {} }, fn.call(m.exports, m.exports, m, req), m.exports); };\n";
const HELPER_ASYNC: &str = "var __async = (__this, __arguments, generator) => new Promise((resolve, reject) => { var fulfilled = (value) => { try { step(generator.next(value)); } catch (e) { reject(e); } }; var rejected = (value) => { try { step(generator.throw(value)); } catch (e) { reject(e); } }; var step = (x) => x.done ? resolve(x.value) : Promise.resolve(x.value).then(fulfilled, rejected); step((generator = generator.apply(__this, __arguments)).next()); });\n";
const HELPER_FOR_AWAIT: &str = "var __forAwait = (obj) => { var method = obj[Symbol.asyncIterator]; if (method != null) return method.call(obj); var it = obj[Symbol.iterator](); var wrap = (k) => (v) => { var r = it[k](v); return Promise.resolve(r.value).then((value) => ({ value, done: r.done })); }; return { next: wrap('next'), return: it.return && wrap('return') }; };\n";
const HELPER_ASYNC_GEN: &str = "var __await = function (v, close) { this.v = v; this.close = close; };\nvar __asyncGenerator = (__this, __arguments, fn) => { var gen = fn.apply(__this, __arguments), queue = [], busy = false, it = {}; var next = () => { if (busy || !queue.length) return; busy = true; var job = queue.shift(); step(job.k, job.v, job); }; var settle = (job, ok, v) => { busy = false; ok ? job.yes(v) : job.no(v); next(); }; var step = (k, v, job) => { var r; try { r = gen[k](v); } catch (e) { return settle(job, false, e); } var value = r.value; if (!r.done && value instanceof __await) Promise.resolve(value.v).then((x) => value.close && k === 'return' ? step('return', v, job) : step('next', x, job), (e) => step('throw', e, job)); else Promise.resolve(value).then((x) => settle(job, true, { value: x, done: r.done }), (e) => r.done ? settle(job, false, e) : step('throw', e, job)); }; var method = (k) => it[k] = (v) => new Promise((yes, no) => { queue.push({ k, v, yes, no }); next(); }); method('next'); method('throw'); method('return'); it[Symbol.asyncIterator] = () => it; it[Symbol.toStringTag] = 'AsyncGenerator'; return it; };\nvar __yieldStar = function* (value) { var it = __forAwait(value), k = 'next', v, r, finished = false; try { for (;;) { try { r = yield new __await(it[k](v)); } catch (e) { finished = true; throw e; } if (r.done) { finished = true; return r.value; } try { v = yield r.value; k = 'next'; } catch (e) { if (!it.throw) throw e; k = 'throw'; v = e; } } } finally { if (!finished && it.return) yield new __await(it.return(), true); } };\n";
const HELPER_SPREAD: &str = "var __hasOwn = Object.prototype.hasOwnProperty;\nvar __propIsEnum = Object.prototype.propertyIsEnumerable;\nvar __defNormal = (obj, key, value) => key in obj ? Object.defineProperty(obj, key, { enumerable: true, configurable: true, writable: true, value }) : obj[key] = value;\nvar __spreadValues = (a, b) => { for (var prop in b || (b = {})) if (__hasOwn.call(b, prop)) __defNormal(a, prop, b[prop]); if (Object.getOwnPropertySymbols) for (var prop of Object.getOwnPropertySymbols(b)) { if (__propIsEnum.call(b, prop)) __defNormal(a, prop, b[prop]); } return a; };\nvar __spreadProps = (a, b) => { for (var key of Reflect.ownKeys(b)) Object.defineProperty(a, key, Object.getOwnPropertyDescriptor(b, key)); return a; };\nvar __objRest = (source, exclude) => { exclude = exclude.map((k) => typeof k === 'symbol' ? k : '' + k); var target = {}; for (var prop in source) if (__hasOwn.call(source, prop) && exclude.indexOf(prop) < 0) target[prop] = source[prop]; if (source != null && Object.getOwnPropertySymbols) for (var prop of Object.getOwnPropertySymbols(source)) { if (exclude.indexOf(prop) < 0 && __propIsEnum.call(source, prop)) target[prop] = source[prop]; } return target; };\n";
const HELPER_CLASS_PRIVATE: &str = "var __typeError = (msg) => { throw TypeError(msg); };\nvar __defNormalProp = (obj, key, value) => key in obj ? Object.defineProperty(obj, key, { enumerable: true, configurable: true, writable: true, value }) : obj[key] = value;\nvar __publicField = (obj, key, value) => __defNormalProp(obj, typeof key !== \"symbol\" ? key + \"\" : key, value);\nvar __accessCheck = (obj, member, msg) => member.has(obj) || __typeError(\"Cannot \" + msg);\nvar __privateGet = (obj, member, getter) => (__accessCheck(obj, member, \"read from private field\"), getter ? getter.call(obj) : member.get(obj));\nvar __privateAdd = (obj, member, value) => member.has(obj) ? __typeError(\"Cannot add the same private member more than once\") : member instanceof WeakSet ? member.add(obj) : member.set(obj, value);\nvar __privateSet = (obj, member, value, setter) => (__accessCheck(obj, member, \"write to private field\"), setter ? setter.call(obj, value) : member.set(obj, value), value);\nvar __privateMethod = (obj, member, method) => (__accessCheck(obj, member, \"access private method\"), method);\nvar __privateWrapper = (obj, member, setter, getter) => ({ set _(value) { __privateSet(obj, member, value, setter); }, get _() { return __privateGet(obj, member, getter); } });\nvar __privateIn = (member, obj) => Object(obj) !== obj ? __typeError('Cannot use the \"in\" operator on this value') : member.has(obj);\n";
const HELPER_TO_DEFAULT: &str = "var __toDefault = (e, node) => e && !node && e.__esModule ? e.default : e;\n";
/// Gives `t` the names of `n` that it has not (`export *`), but for `default`.
const HELPER_STAR: &str = "var __star = (t, n) => { for (let k in n) if (k != \"default\" && !Object.prototype.hasOwnProperty.call(t, k)) Object.defineProperty(t, k, { get: () => n[k], enumerable: true }); };\n";
const HELPER_TO_NS: &str = "var __toNs = (e, node) => { if (!node && e && e.__esModule) return e; var t = Object.create(null, { [Symbol.toStringTag]: { value: \"Module\" } }); if (e && (typeof e == \"object\" || typeof e == \"function\")) for (let k of new Set(e.__esModule ? [...Object.keys(e), \"__esModule\"] : Object.keys(e))) if (k != \"default\") Object.defineProperty(t, k, { get: () => e[k], enumerable: true }); return Object.defineProperty(t, \"default\", { value: e, enumerable: true }); };\n";
const HELPER_REQ: &str = "var __req = (f, url) => { var r; var load = () => r || (r = __createRequire(url)); return Object.assign((id) => f(id, load()), { cache: Object.create(null), extensions: Object.create(null), resolve: (...a) => load().resolve(...a), main: void 0 }); };\n";
const HELPER_STD_DECORATORS: &str = "var __esDecorate = function (ctor, descriptorIn, decorators, contextIn, initializers, extraInitializers) { function accept(f) { if (f !== void 0 && typeof f !== \"function\") throw new TypeError(\"Function expected\"); return f; } var kind = contextIn.kind, key = kind === \"getter\" ? \"get\" : kind === \"setter\" ? \"set\" : \"value\"; var target = !descriptorIn && ctor ? contextIn[\"static\"] ? ctor : ctor.prototype : null; var descriptor = descriptorIn || (target ? Object.getOwnPropertyDescriptor(target, contextIn.name) : {}); var _, done = false; for (var i = decorators.length - 1; i >= 0; i--) { var context = {}; for (var p in contextIn) context[p] = p === \"access\" ? {} : contextIn[p]; for (var p in contextIn.access) context.access[p] = contextIn.access[p]; context.addInitializer = function (f) { if (done) throw new TypeError(\"Cannot add initializers after decoration has completed\"); extraInitializers.push(accept(f || null)); }; var result = (0, decorators[i])(kind === \"accessor\" ? { get: descriptor.get, set: descriptor.set } : descriptor[key], context); if (kind === \"accessor\") { if (result === void 0) continue; if (result === null || typeof result !== \"object\") throw new TypeError(\"Object expected\"); if (_ = accept(result.get)) descriptor.get = _; if (_ = accept(result.set)) descriptor.set = _; if (_ = accept(result.init)) initializers.unshift(_); } else if (_ = accept(result)) { if (kind === \"field\") initializers.unshift(_); else descriptor[key] = _; } } if (target) Object.defineProperty(target, contextIn.name, descriptor); done = true; };\nvar __runInitializers = function (thisArg, initializers, value) { var useValue = arguments.length > 2; for (var i = 0; i < initializers.length; i++) { value = useValue ? initializers[i].call(thisArg, value) : initializers[i].call(thisArg); } return useValue ? value : void 0; };\nvar __setFunctionName = function (f, name, prefix) { if (typeof name === \"symbol\") name = name.description ? \"[\".concat(name.description, \"]\") : \"\"; return Object.defineProperty(f, \"name\", { configurable: true, value: prefix ? \"\".concat(prefix, \" \", name) : name }); };\nvar __propKey = function (x) { return typeof x === \"symbol\" ? x : \"\".concat(x); };\n";
const HELPER_DECORATE: &str = "var __decorate = function (decorators, target, key, desc) { var c = arguments.length, r = c < 3 ? target : desc === null ? desc = Object.getOwnPropertyDescriptor(target, key) : desc, d; if (typeof Reflect === \"object\" && typeof Reflect.decorate === \"function\") r = Reflect.decorate(decorators, target, key, desc); else for (var i = decorators.length - 1; i >= 0; i--) if (d = decorators[i]) r = (c < 3 ? d(r) : c > 3 ? d(target, key, r) : d(target, key)) || r; return c > 3 && r && Object.defineProperty(target, key, r), r; };\nvar __param = function (index, decorator) { return function (target, key) { decorator(target, key, index); }; };\n";
const HELPER_METADATA: &str = "var __metadata = function (k, v) { if (typeof Reflect === \"object\" && typeof Reflect.metadata === \"function\") return Reflect.metadata(k, v); };\n";
const HELPER_REQ_CJS: &str = "var __req = (f) => Object.assign((id) => f(id, require), { cache: Object.create(null), extensions: Object.create(null), resolve: (...a) => require.resolve(...a), main: void 0 });\n";
const HELPER_REQ_IIFE: &str = "var __require = typeof require == \"function\" ? require : (id) => { throw new Error('Dynamic require of \"' + id + '\" is not supported'); };\nvar __req = (f) => Object.assign((id) => f(id, __require), { cache: Object.create(null), extensions: Object.create(null), resolve: (...a) => __require.resolve(...a), main: void 0 });\n";
/// The address of the script (of the page, when the script is written in it), read while it runs: afterwards nothing says which script it was.
/// (An element of the page named `currentScript` is not taken for it.)
const HELPER_SCRIPT_URL: &str = "var __scriptUrl = typeof document == \"undefined\" ? typeof location == \"undefined\" ? void 0 : location.href : (function (script) { return script && script.tagName.toUpperCase() == \"SCRIPT\" && script.src || document.baseURI; })(document.currentScript);\n";
/// Loads the style sheets a chunk needs, and runs it when they are there. A sheet the page has is not loaded again.
const HELPER_SHEETS: &str = "var __withSheets = (script, sheets, base, load) => { if (typeof document == \"undefined\") return load(); var nonce = document.querySelector(\"meta[property=csp-nonce]\"); var add = (rel, href) => { var link = document.createElement(\"link\"); link.rel = rel; if (nonce) link.nonce = nonce.nonce || nonce.content; link.href = href; if (rel == \"stylesheet\") link.__loaded = new Promise((done, fail) => { link.onload = done; link.onerror = () => { link.remove(); fail(new Error(\"Unable to load the style sheet \" + href)); }; }); document.head.appendChild(link); return link.__loaded; }; var has = (rel, href) => [...document.querySelectorAll(\"link[rel=\" + rel + \"]\")].find((link) => link.href == href); var at = (name) => new URL(name, base).href; if (!has(\"modulepreload\", at(script))) add(\"modulepreload\", at(script)); return Promise.all(sheets.map((name) => { var href = at(name), link = has(\"stylesheet\", href); return link ? link.__loaded : add(\"stylesheet\", href); })).then(load); };\n";
const HELPER_EXPORT: &str = "var __export = (t, all) => { for (var k in all) Object.defineProperty(t, k, { get: all[k], enumerable: true }); return t; };\n";
const HELPER_ESM: &str = "var __esm = (fn) => { var done; return () => { done || (done = 1, fn()); }; };\n";
/// `__ns` for a file with a module that is also asked for with `require`.
const HELPER_MARKED_NS: &str = "var __ns = (all, marked) => { var t = Object.create(null, { [Symbol.toStringTag]: { value: \"Module\" } }); if (marked) Object.defineProperty(t, \"__esModule\", { value: true }); for (let k in all) Object.defineProperty(t, k, { get: all[k], enumerable: true }); return t; };\n";

fn required_modules(graph: &Graph) -> HashSet<ModuleId> {
    let edges = graph.modules.iter().flat_map(|m| m.record.requests.iter().zip(&m.edges));
    edges.filter_map(|(request, edge)| if let (RequestKind::Require, Edge::Module(target)) = (request.kind, edge) { Some(*target) } else { None }).filter(|&id| graph.module(id).kind == ModuleKind::Esm).collect()
}

const HELPER_NS: &str = "var __ns = (all) => { var t = Object.create(null, { [Symbol.toStringTag]: { value: \"Module\" } }); for (let k in all) Object.defineProperty(t, k, { get: all[k], enumerable: true }); return t; };\n";

impl Bundler<'_> {
    /// (A module may export the name itself.)
    fn is_marked(&self, id: ModuleId) -> bool {
        self.required.contains(&id) && !self.ns_entries.get(&id).is_some_and(|names| names.iter().any(|(name, _)| name == "__esModule"))
    }

    fn text_of(&self, pieces: &[Piece], names: &Names) -> String {
        let mut out = String::new();
        for piece in pieces {
            match piece {
                Piece::Text(t) => out.push_str(t),
                Piece::Name(k) => out.push_str(&names[k]),
                Piece::Init(id) => {
                    if self.wrapped.contains(id) {
                        out.push_str(&names[&Key::Init(*id)]);
                        out.push_str("(), ");
                    }
                }
                // Only `render` knows the edits to apply inside the range.
                Piece::Range(..) => unreachable!("a source range is rendered with its module's edits"),
                Piece::FileAddress(id) => {
                    if let Some(asset) = &self.graph.module(*id).asset {
                        let inlined = asset.inlined.clone().filter(|_| !self.opens_files);
                        out.push_str(&json_string(&inlined.unwrap_or_else(|| address_from(&self.plan.chunks[self.emitting].file, &asset.url, &asset.name))));
                    }
                }
                Piece::Outside(spec) => out.push_str(&self.outside(spec)),
                Piece::DynamicChunk(id) if self.joined.eager.contains(id) => out.push_str(&self.load_eager(*id, names)),
                Piece::DynamicChunk(id) => {
                    let file = self.plan.root_chunk.get(id).map(|&c| self.plan.chunks[c].file.as_str()).unwrap_or("");
                    let from = &self.plan.chunks[self.emitting].file;
                    let script = json_string(&if self.scripts.is_some() { file.to_string() } else { relative_specifier(from, file) });
                    // The other file is CommonJS as well, and is loaded as this one loads the files it shares.
                    let load = match self.format {
                        _ if self.scripts.is_some() => format!("require.load({script})"),
                        Format::Cjs if self.legacy => format!("Promise.resolve().then(function () {{ return require({script}); }})"),
                        Format::Cjs => format!("Promise.resolve().then(() => require({script}))"),
                        _ => format!("import({script})"),
                    };
                    match self.plan.root_chunk.get(id).and_then(|&c| self.sheets_of.get(c)).filter(|list| !list.is_empty()) {
                        Some(list) => {
                            let base = if self.scripts.is_some() { "require.url" } else { "import.meta.url" };
                            let call = if self.legacy { format!("function () {{ return {load}; }}") } else { format!("() => {load}") };
                            let list: Vec<String> = list.iter().map(|sheet| json_string(&relative_specifier(from, sheet))).collect();
                            out.push_str(&format!("__withSheets({script}, [{}], {base}, {call})", list.join(", ")));
                        }
                        None => out.push_str(&load),
                    }
                    if let Some(&(_, place)) = self.joined.members.get(id) {
                        out.push_str(&self.of_joined(*id, place));
                    }
                }
            }
        }
        out
    }

    /// The source between `start` and `end` with `edits` applied.
    fn render(&self, id: ModuleId, start: u32, end: u32, edits: &[Edit], names: &Names) -> String {
        self.render_skipping(id, start, end, edits, names, &[], None)
    }

    /// As `render`, leaving out the edits in `skip`: the ones whose replacement is being
    /// written, whose own text refers back into the range they replace.
    ///
    /// `owner` is the span of the replacement the text is read back for. An insertion that has no width and sits on the edge of such a range
    /// is not part of it: on the replacement's own edges the text around the replacement has it, and on the end of a range the next range
    /// (which has it as its start) or the text after it. Otherwise the range and its neighbors would both write it.
    fn render_skipping(&self, id: ModuleId, start: u32, end: u32, edits: &[Edit], names: &Names, skip: &[*const Edit], owner: Option<(u32, u32)>) -> String {
        // Inside a range read back from a replacement, the edits that cut text out of the
        // statement do not apply.
        let inside_range = !skip.is_empty();
        let mut sorted: Vec<&Edit> = edits.iter().filter(|e| !skip.contains(&(*e as *const Edit)) && !(inside_range && e.transparent)).collect();
        // Insertions first at a position, then the widest edit, so a replacement wins over
        // the smaller edits inside it.
        sorted.sort_by_key(|e| (e.start, e.start != e.end, std::cmp::Reverse(e.end)));
        let mut out = String::with_capacity((end - start) as usize);
        let mut at = start;
        for edit in sorted {
            if edit.start < at || edit.end > end {
                continue; // inside an edit already applied
            }
            if let Some((owner_start, owner_end)) = owner {
                if edit.start == edit.end && ((edit.start == start && start == owner_start) || (edit.start == end && end == owner_end)) {
                    continue;
                }
            }
            self.copy_after(&mut out, id, at, edit.start);
            let mut inner_skip: Vec<*const Edit> = skip.to_vec();
            inner_skip.push(edit as *const Edit);
            let mut text = String::new();
            for piece in &edit.pieces {
                match piece {
                    Piece::Range(from, to) => text.push_str(&self.render_skipping(id, *from, *to, edits, names, &inner_skip, Some((edit.start, edit.end)))),
                    other => text.push_str(&self.text_of(std::slice::from_ref(other), names)),
                }
            }
            if edit.shorthand.is_none() && self.tags.would_join(&out, &text) {
                out.push(' ');
            }
            let opened = self.open_replacement(&mut out, id, edit.start, edit.end);
            match &edit.shorthand {
                Some(written) if *written != self.tags.strip(&text) => {
                    out.push_str(crate::minify::shorthand_key(written));
                    out.push_str(": ");
                    out.push_str(&text);
                }
                _ => out.push_str(&text),
            }
            if opened {
                out.push(self.tags.char(TAG_CLOSE));
            }
            at = edit.end;
        }
        self.copy_after(&mut out, id, at, end);
        out
    }

    /// `copy`, with a space before it where its first word would be one with what stands there: that is the text of an edit, or the text before one.
    fn copy_after(&self, out: &mut String, id: ModuleId, from: u32, to: u32) {
        let length = out.len();
        self.copy(out, id, from, to);
        if length > 0 && length < out.len() && self.tags.would_join(&out[..length], &out[length..]) {
            out.insert(length, ' ');
        }
    }

    /// Appends the source text between `from` and `to`, tagged with where it came from when
    /// a source map is being built.
    /// The text of `from..to` of a module as the output has it. A watching build keeps a long one with the parsed module: working through
    /// the cuts of a large file takes several times as long as copying the result, and the result is the same until the file is read again.
    fn copy(&self, out: &mut String, id: ModuleId, from: u32, to: u32) {
        if to.saturating_sub(from) >= KEPT_TEXT_BYTES && self.keep_scans && !self.mapping && !self.hot && self.cuts.get(id.index()).is_some_and(|c| !c.is_empty()) {
            if let Some(parsed) = self.graph.module(id).parsed.as_ref() {
                // A module has few such stretches: the edits that divide it are the same from build to build.
                let mut kept = parsed.written_text.lock().expect("written text");
                if let Some((.., text)) = kept.iter().find(|(start, end, _)| (*start, *end) == (from, to)) {
                    crate::par::push_str(out, text);
                    return;
                }
                if kept.len() < KEPT_TEXTS {
                    let mut text = String::with_capacity((to - from) as usize);
                    self.copy_cut(&mut text, id, from, to);
                    out.push_str(&text);
                    kept.push((from, to, text));
                    return;
                }
            }
        }
        self.copy_cut(out, id, from, to);
    }

    /// `copy`, made anew.
    fn copy_cut(&self, out: &mut String, id: ModuleId, from: u32, to: u32) {
        if from >= to {
            return;
        }
        // The comments that are left out split the copy; what stands in their place is a line break or a space where one is needed.
        if let Some(cuts) = self.cuts.get(id.index()).filter(|c| !c.is_empty()) {
            let first = cuts.partition_point(|c| c.1 <= from);
            if cuts.get(first).is_some_and(|c| c.0 < to) {
                let mut at = from;
                for &(start, end, stand_in) in &cuts[first..] {
                    if start >= to {
                        break;
                    }
                    // A join that starts with a punctuator which was written some other way leaves what follows it as it was.
                    if start < from && !matches!(self.graph.module(id).source.as_bytes()[start as usize], b' ' | b'\t' | b'\r' | b'\n' | b'/') {
                        continue;
                    }
                    self.copy_whole(out, id, at, start.max(from));
                    if start >= from {
                        out.push_str(stand_in);
                    }
                    at = end.min(to);
                }
                self.copy_whole(out, id, at, to);
                return;
            }
        }
        self.copy_whole(out, id, from, to);
    }

    fn copy_whole(&self, out: &mut String, id: ModuleId, from: u32, to: u32) {
        if from >= to {
            return;
        }
        let text = &self.graph.module(id).source[from as usize..to as usize];
        if !self.mapping {
            out.push_str(text);
            return;
        }
        let number = self.add_mark(id, from, to);
        out.push(self.tags.char(TAG_COPY));
        let _ = write!(out, "{number}");
        out.push(self.tags.char(TAG_NUMBER_END));
        out.push_str(text);
        out.push(self.tags.char(TAG_CLOSE));
    }

    /// Inserts generated text into rendered text. Inside a tagged copy of source, the copy is
    /// split in two so that what follows the insertion still maps to the right place.
    fn insert_text(&self, text: &mut String, at: usize, insertion: &str) {
        if self.mapping {
            // Find the copy the position is inside of, if any.
            let bytes = text.as_bytes();
            let mut open: Option<(usize, usize)> = None; // (mark, where its text begins)
            let mut i = 0;
            while i + 2 < bytes.len() && i < at {
                if let Some(tag) = self.tags.at(bytes, i) {
                    match tag {
                        TAG_COPY | TAG_REPLACEMENT => {
                            let mut j = i + 3;
                            while bytes[j] != 0xEE {
                                j += 1;
                            }
                            let mark: usize = text[i + 3..j].parse().unwrap_or(0);
                            open = (tag == TAG_COPY).then_some((mark, j + 3));
                            i = j + 3;
                            continue;
                        }
                        TAG_CLOSE => open = None,
                        _ => {}
                    }
                    i += 3;
                } else {
                    i += 1;
                }
            }
            if let Some((mark, begins)) = open {
                let Mark { module, start, end } = self.marks.get(mark);
                let rest = self.add_mark(module, start + (at - begins) as u32, end);
                let [close, copy, number_end] = [TAG_CLOSE, TAG_COPY, TAG_NUMBER_END].map(|tag| self.tags.char(tag));
                let joined = format!("{close}{insertion}{copy}{rest}{number_end}");
                text.insert_str(at, &joined);
                return;
            }
        }
        text.insert_str(at, insertion);
    }

    /// Starts tagging a replacement for the source between `start` and `end`; the caller
    /// writes `TAG_CLOSE` after the text when this returns true.
    fn open_replacement(&self, out: &mut String, id: ModuleId, start: u32, end: u32) -> bool {
        if !self.mapping {
            return false;
        }
        let number = self.add_mark(id, start, end);
        out.push(self.tags.char(TAG_REPLACEMENT));
        let _ = write!(out, "{number}");
        out.push(self.tags.char(TAG_NUMBER_END));
        true
    }

    fn add_mark(&self, module: ModuleId, start: u32, end: u32) -> usize {
        self.marks.add(Mark { module, start, end })
    }

    /// One statement as it appears in the output, edits applied and the form written out.
    fn render_stmt(&self, id: ModuleId, stmt: &Stmt, names: &Names) -> String {
        if let Some(((start, end), wrap)) = stmt.drop_binding {
            let text = self.render(id, start, end, &stmt.edits, names);
            return if wrap { format!("({text});") } else { format!("{text};") };
        }
        let text = self.render_stmt_body(id, stmt, names);
        match &stmt.shape {
            Shape::Declared { symbol, needs_var: true, .. } => format!("var {};\n{text}", names[&Key::Symbol(id, *symbol)]),
            Shape::Declared { alone: true, .. } => format!("var {text}"),
            _ => text,
        }
    }

    /// As `render_stmt`, without the `var` an enum or namespace declares its name with.
    fn render_stmt_body(&self, id: ModuleId, stmt: &Stmt, names: &Names) -> String {
        let mut text = self.render(id, stmt.start, stmt.end, &stmt.edits, names);
        match &stmt.form {
            Form::Plain => {}
            Form::DefaultValue(key) => text = format!("var {} = {text}", names[key]),
            Form::DefaultFunction(key) => {
                if let Some(at) = text.find("function") {
                    let mut i = at + "function".len();
                    let bytes = text.as_bytes();
                    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t' || bytes[i] == b'\n' || bytes[i] == b'*') {
                        i += 1;
                    }
                    // Keep the `*` of a generator before the name. `function(` has no space to put the name after.
                    let glued = i == at + "function".len();
                    self.insert_text(&mut text, i, &format!("{}{} ", if glued { " " } else { "" }, names[key]));
                }
            }
            Form::Class { key, original, decorated } => {
                if !self.target.supports(crate::target::Feature::Class) {
                    // The class became an expression (a function), which this names.
                    text = format!("var {} = {text}", names[key]);
                } else if &names[key] != original || *decorated {
                    text = format!("let {} = {text}", names[key]);
                }
            }
        }
        let renamed_class = matches!(stmt.form, Form::Class { .. }) && (text.starts_with("let ") || text.starts_with("var "));
        if (stmt.terminate || renamed_class) && !self.tags.strip(&text).trim_end().ends_with(';') {
            text.push(';');
        }
        text.push_str(&self.render_trailer(id, stmt, names));
        text
    }

    /// What the scan knows of the statements of the modules `ran`, for the minifier, which moves functions between the pieces of the text by it
    /// (`crate::minify::relocate`). `None` when the text is not minified.
    fn tell(&self, ran: &[(ModuleId, usize)], held: &[BodyStatement], cuts: usize, names: &Names) -> Option<crate::minify::Told> {
        if !self.nesting || cuts == 0 || std::env::var_os("RATHKIT_TOLD").is_some_and(|v| v == "off") {
            return None;
        }
        const NONE: u32 = u32::MAX;
        let stmts = |id: &ModuleId| match self.code.get(id) {
            Some(Code::Esm(code)) => code.stmts.as_slice(),
            _ => &[],
        };
        let mut told = crate::minify::Told { names: Vec::new(), statements: vec![None; cuts] };
        // The number in `told.names` of each name that can be moved: by module and symbol, and of each module's anonymous default function.
        let mut symbols: Vec<Vec<u32>> = vec![Vec::new(); self.graph.modules.len()];
        let mut defaults: Vec<u32> = vec![NONE; self.graph.modules.len()];
        for (id, first) in ran {
            for (k, stmt) in stmts(id).iter().enumerate().filter(|(_, s)| s.drop_binding.is_none() && s.trailer.is_empty()) {
                let number = told.names.len() as u32;
                let key = match (&stmt.form, &stmt.shape, stmt.declares.as_slice()) {
                    (Form::DefaultFunction(key), ..) => {
                        defaults[id.index()] = number;
                        key.clone()
                    }
                    (Form::Plain | Form::Class { decorated: false, .. }, shape, &[symbol]) if matches!(shape, Shape::Function) || stmt.constant => {
                        let of_module = &mut symbols[id.index()];
                        if of_module.len() <= symbol.index() {
                            of_module.resize(symbol.index() + 1, NONE);
                        }
                        of_module[symbol.index()] = number;
                        Key::Symbol(*id, symbol)
                    }
                    _ => continue,
                };
                let Some(name) = names.get(&key) else { continue };
                told.names.push(name.clone());
                told.statements[first + k] = Some(crate::minify::ToldStatement { declares: Some(number), ..Default::default() });
            }
        }
        let number_of = |key: &Key| match key {
            Key::Symbol(id, symbol) => symbols[id.index()].get(symbol.index()).copied().filter(|&n| n != NONE),
            Key::Default(id) => Some(defaults[id.index()]).filter(|&n| n != NONE),
            _ => None,
        };
        // The statement that used each name last, and where it is in that statement's uses.
        let mut last: Vec<(usize, usize)> = vec![(usize::MAX, 0); told.names.len()];
        for (id, first) in ran {
            let module = self.graph.module(*id);
            let evals = module.parsed.as_ref().is_some_and(|p| p.evals);
            for (k, stmt) in stmts(id).iter().enumerate() {
                let at = first + k;
                let mut statement = told.statements[at].take().unwrap_or_default();
                statement.expression = stmt.expression;
                statement.evals = evals && module.source[stmt.start as usize..stmt.end as usize].contains("eval");
                let mut add = |key: &Key| {
                    let Some(n) = number_of(key) else { return };
                    let seen = &mut last[n as usize];
                    if seen.0 == at {
                        statement.uses[seen.1].1 += 1;
                    } else {
                        *seen = (at, statement.uses.len());
                        statement.uses.push((n, 1));
                    }
                };
                for edit in &stmt.edits {
                    for piece in &edit.pieces {
                        if let Piece::Name(key) = piece {
                            add(key);
                        }
                    }
                }
                for piece in &stmt.trailer {
                    if let Piece::Name(key) = piece {
                        add(key);
                    }
                }
                // The name in its own declaration, which an anonymous function has not.
                if let Some(n) = statement.declares.filter(|_| matches!(stmt.form, Form::Plain)) {
                    if let Some(own) = statement.uses.iter_mut().find(|u| u.0 == n) {
                        own.1 -= 1;
                    }
                    statement.uses.retain(|u| u.1 > 0);
                }
                told.statements[at] = Some(statement);
            }
        }
        for statements in held.chunk_by(|a, b| a.module == b.module) {
            self.tell_body(statements, &mut told);
        }
        Some(told)
    }

    /// Writes the statements of a cut body that lie between `at`, with a cut after each. Those that no edit touches are written together, which is
    /// one copy (and in a rebuild a text that is there already).
    /// A long body is written by several threads.
    #[allow(clippy::too_many_arguments)]
    fn render_statements(&self, module: &Module, at: &[u32], lone: &[bool], edits: &[Edit], names: &Names, out: &mut String, cuts: &mut Vec<usize>, held: &mut Vec<BodyStatement>) {
        let total = (at[lone.len()] - at[0]) as usize;
        let least = render_bytes();
        if self.keep_scans || total < 4 * least || lone.len() < 2 || crate::par::workers() < 2 {
            return self.render_these_statements(module, at, lone, edits, names, out, cuts, held);
        }
        let most = least.max(total / (4 * crate::par::workers())) as u32;
        let mut parts: Vec<std::ops::Range<usize>> = Vec::new();
        let mut from = 0;
        for i in 0..lone.len() {
            if at[i + 1] - at[from] >= most || i + 1 == lone.len() {
                parts.push(from..i + 1);
                from = i + 1;
            }
        }
        let made = crate::par::map(parts.len(), |k| {
            let part = parts[k].clone();
            let (mut text, mut ends, mut inside) = (String::with_capacity((at[part.end] - at[part.start]) as usize + 32 * part.len()), Vec::with_capacity(part.len()), Vec::new());
            self.render_these_statements(module, &at[part.start..=part.end], &lone[part], edits, names, &mut text, &mut ends, &mut inside);
            (text, ends, inside)
        });
        out.reserve(made.iter().map(|(text, ..)| text.len()).sum());
        for (text, ends, inside) in made {
            let (base, first) = (out.len(), cuts.len());
            out.push_str(&text);
            cuts.extend(ends.into_iter().map(|end| base + end));
            held.extend(inside.into_iter().map(|s| BodyStatement { cut: first + s.cut, ..s }));
        }
    }

    /// `render_statements` on the thread that calls it.
    #[allow(clippy::too_many_arguments)]
    fn render_these_statements(&self, module: &Module, at: &[u32], lone: &[bool], edits: &[Edit], names: &Names, out: &mut String, cuts: &mut Vec<usize>, held: &mut Vec<BodyStatement>) {
        // The parts that an edit touches, on their edges too.
        let mut touched = vec![self.mapping; lone.len()];
        for e in edits {
            let (first, last) = (at.partition_point(|&c| c < e.start).saturating_sub(1), at.partition_point(|&c| c <= e.end));
            touched[first.min(lone.len())..last.min(lone.len()).max(first.min(lone.len()))].fill(true);
        }
        let mut k = 0;
        while k < lone.len() {
            let mut end = k + 1;
            while !touched[k] && end < lone.len() && !touched[end] {
                end += 1;
            }
            let from = out.len();
            if touched[k] {
                out.push_str(&self.render(module.id, at[k], at[end], edits, names));
            } else {
                self.copy(out, module.id, at[k], at[end]);
            }
            let whole = out.len() - from == (at[end] - at[k]) as usize;
            if end - k > 1 && !whole {
                // Something else was left out of it: one at a time.
                out.truncate(from);
                touched[k..end].fill(true);
                continue;
            }
            for i in k..end {
                if lone[i] {
                    held.push(BodyStatement { cut: cuts.len(), module: module.id, from: at[i], to: at[i + 1] });
                }
                cuts.push(if i + 1 == end { out.len() } else { from + (at[i + 1] - at[k]) as usize });
            }
            k = end;
        }
    }

    /// The statements of the ES modules that run in `chunk`, written by several threads, when that is worth it. Not for a build that keeps the text
    /// of its modules for the next one.
    fn render_side_by_side(&self, chunk: usize, order: &[Item], names: &Names) -> Option<Rendered> {
        if self.keep_scans {
            return None;
        }
        let mut all: Vec<(ModuleId, &Stmt)> = Vec::new();
        for item in order {
            let Item::Run(id) = item else { continue };
            if let (true, Some(Code::Esm(code))) = (self.in_chunk(*id, chunk), self.code.get(id)) {
                all.extend(code.stmts.iter().map(|stmt| (*id, stmt)));
            }
        }
        let size = |i: usize| (all[i].1.end - all[i].1.start) as usize;
        let total: usize = (0..all.len()).map(size).sum();
        let least = render_bytes();
        if total < 4 * least || crate::par::workers() < 2 {
            return None;
        }
        // Parts of about one size, a few for each thread: statements differ in what they take.
        let most = least.max(total / (4 * crate::par::workers()));
        let mut parts: Vec<std::ops::Range<usize>> = Vec::new();
        let (mut from, mut held) = (0, 0);
        for i in 0..all.len() {
            held += size(i);
            if held >= most || i + 1 == all.len() {
                parts.push(from..i + 1);
                (from, held) = (i + 1, 0);
            }
        }
        let parts = crate::par::map(parts.len(), |k| {
            let list = &all[parts[k].clone()];
            let mut text = String::with_capacity(parts[k].clone().map(size).sum::<usize>() + 32 * list.len());
            let mut ends = Vec::with_capacity(list.len());
            for (id, stmt) in list {
                text.push_str(&self.render_stmt(*id, stmt, names));
                text.push('\n');
                ends.push(text.len());
            }
            (text, ends)
        });
        Some(Rendered { parts, part: 0, next: 0 })
    }

    /// What is known of the statements of one CommonJS module that is cut: the functions among them that are used once, and where. That is all that
    /// is moved there, so the uses of other names are not told.
    fn tell_body(&self, statements: &[BodyStatement], told: &mut crate::minify::Told) {
        let id = statements[0].module;
        let module = self.graph.module(id);
        let Some(found) = self.used_once.get(&id) else { return };
        for s in statements {
            told.statements[s.cut] = Some(Default::default());
        }
        // The statements stand in the text as in the source. The one that holds a place:
        let at = |pos: u32| Some(statements.partition_point(|s| s.to <= pos)).filter(|&k| k < statements.len() && statements[k].from <= pos);
        for f in found.iter() {
            // It is the statement, and not something in it.
            let own = at(f.start).filter(|&k| statements[k].to == f.end && blank(&module.source[statements[k].from as usize..f.start as usize]));
            let (Some(own), Some(user)) = (own, at(f.used)) else { continue };
            let number = told.names.len() as u32;
            told.names.push(f.name.clone());
            if let Some(s) = &mut told.statements[statements[own].cut] {
                s.declares = Some(number);
            }
            if let Some(s) = &mut told.statements[statements[user].cut] {
                s.uses.push((number, 1));
            }
        }
    }

    /// What follows a decorated class: its `__decorate` calls.
    fn render_trailer(&self, id: ModuleId, stmt: &Stmt, names: &Names) -> String {
        let mut out = String::new();
        // A non-empty skip list is what marks a range as read from inside a replacement.
        let sentinel = [std::ptr::null::<Edit>()];
        for piece in &stmt.trailer {
            match piece {
                Piece::Range(from, to) => out.push_str(&self.render_skipping(id, *from, *to, &stmt.edits, names, &sentinel, None)),
                other => out.push_str(&self.text_of(std::slice::from_ref(other), names)),
            }
        }
        out
    }

    /// Whether the file of `chunk` must have no `"use strict"` at its top: a CommonJS module in it has no directive of its own, and no ES
    /// module is in it (those are strict, and a file cannot be both). The text of the module is read, not its syntax tree, so the answer is the
    /// same for a build that reuses modules from the cache.
    fn is_sloppy_chunk(&self, graph: &Graph, chunk: usize) -> bool {
        let mut sloppy = false;
        for module in &graph.modules {
            if !self.included(module.id) || !self.in_chunk(module.id, chunk) {
                continue;
            }
            match module.kind {
                ModuleKind::Esm if module.record.script || module.record.plain => sloppy |= !starts_with_strict_directive(&module.source),
                ModuleKind::Esm => return false,
                ModuleKind::CommonJs => sloppy |= !starts_with_strict_directive(&module.source),
                _ => {}
            }
        }
        sloppy
    }

    fn emit_chunk(&mut self, chunk: usize, order: &[Item], exports: &[(String, Vec<Piece>)], names: &Names, links: &ChunkLinks) -> (String, crate::minify::Layout) {
        let graph = self.graph;
        let format = self.format;
        self.emitting = chunk;
        // A file written as CommonJS reads what it takes from the other files of a build through the object `require` gave, so a name is
        // read when it is used (the files may import one another in a circle), as an import of an ES module would.
        // A file that (through others) needs this one back is asked for each time it is used: while the circle is being loaded, it has
        // not given anything yet when this file starts to run.
        let in_circle = |dep: usize| {
            let mut seen = vec![false; links.deps.len()];
            let mut stack = vec![dep];
            while let Some(c) = stack.pop() {
                if c == chunk {
                    return true;
                }
                if !std::mem::replace(&mut seen[c], true) {
                    stack.extend(links.deps[c].iter().copied());
                }
            }
            false
        };
        let overridden;
        let names = if format == Format::Cjs && self.splitting {
            let mut local = names.clone();
            for (dep, keys) in &links.imports[chunk] {
                let call = if in_circle(*dep) { "()" } else { "" };
                for key in keys {
                    local.insert(key.clone(), format!("__d{dep}{call}.{}", names[key]));
                }
            }
            overridden = local;
            &overridden
        } else {
            names
        };
        let mut out = String::new();
        // A CommonJS entry written as CommonJS (or as an IIFE with a global) is its own `module.exports`, as
        // other bundlers write it, not an object with a `default` in it.
        let cjs_entry: Option<ModuleId> = match (format, self.plan.chunks[chunk].roots.as_slice()) {
            (Format::Cjs, [root]) | (Format::Iife, [root]) if graph.entries.contains(root) && (!self.preserve || (self.plan.chunks[chunk].is_entry && links.exports[chunk].is_empty())) && (format == Format::Cjs || self.global_name.is_some()) && matches!(self.code.get(root), Some(Code::Wrapped { .. })) => Some(*root),
            _ => None,
        };
        // Where a top-level statement has ended, so the minifier can work on the parts side by side.
        let mut cuts: Vec<usize> = Vec::new();
        // The ES modules written, each with the place in `cuts` of the end of its first statement.
        let mut ran: Vec<(ModuleId, usize)> = Vec::new();
        // Text kept as it is around the bodies of big CommonJS modules that are cut into pieces, and those bodies.
        let mut fixed: Vec<std::ops::Range<usize>> = Vec::new();
        let mut bodies: Vec<std::ops::Range<usize>> = Vec::new();
        // The statements in them.
        let mut held: Vec<BodyStatement> = Vec::new();
        let mut shared_names: Vec<(std::ops::Range<usize>, usize, bool)> = Vec::new();
        let mut head = 0;
        // Externals reach CommonJS and IIFE output through `require` or a global, with the
        // same interop the `import` forms have.
        if format != Format::Esm {
            for key in &links.externals[chunk] {
                if let Key::External(_, ext) = key {
                    match ext {
                        ExtName::Namespace { .. } => self.helpers.to_ns = true,
                        ExtName::Default { .. } => self.helpers.to_default = true,
                        ExtName::Named(_) => {}
                    }
                }
            }
        }
        // A CommonJS module that has no directive of its own runs in sloppy mode when it runs on its own (`with`, `arguments` tied to the
        // parameters, `this` the global object in a plain call), and `with` does not even parse in strict code. So a file that holds one has no
        // directive at the top; a module that has its own keeps it in its wrapper. The ES modules of such a file run sloppy too: the one
        // difference they can notice is a write to a name that was never declared, which makes a global instead of throwing.
        let sloppy_only = format != Format::Esm && self.is_sloppy_chunk(graph, chunk);
        let universal = self.universal.filter(|_| format == Format::Cjs).map(|kind| {
            // All that the file may require.
            let mut externals: Vec<String> = Vec::new();
            for module in graph.modules.iter().filter(|m| self.included(m.id) && self.in_chunk(m.id, chunk)) {
                for (request, edge) in module.record.requests.iter().zip(&module.edges) {
                    if let (Edge::External(spec), RequestKind::Static | RequestKind::Require) = (edge, request.kind) {
                        if !externals.iter().any(|other| *other == **spec) {
                            externals.push(spec.to_string());
                        }
                    }
                }
            }
            universal::around(kind, self.global_name.as_deref(), &self.globals, &externals)
        });
        if let Some((before, _)) = &universal {
            out.push_str(before);
            head = out.len();
        }
        match format {
            Format::Cjs if sloppy_only => {}
            Format::Cjs => out.push_str("\"use strict\";\n"),
            Format::Iife => {
                match &self.global_name {
                    Some(name) => {
                        // `a.b.c`: each object on the way is made when it is not there.
                        let mut declared = false;
                        for (at, _) in name.match_indices('.') {
                            let object = &name[..at];
                            let _ = writeln!(out, "{}{object} = {object} || {{}};", if declared { "" } else { "var " });
                            declared = true;
                        }
                        let _ = writeln!(out, "{}{name} = ({} {{", if declared { "" } else { "var " }, self.arrow_head());
                    }
                    None => {
                        out.push_str(&format!("({} {{\n", self.arrow_head()));
                    }
                }
                head = out.len();
                if !sloppy_only {
                    out.push_str("\"use strict\";\n");
                }
            }
            // (A script that is compiled by itself may be run as one.)
            Format::Esm if graph.modules.iter().any(|m| m.record.script && self.included(m.id) && self.in_chunk(m.id, chunk) && starts_with_strict_directive(&m.source)) => out.push_str("\"use strict\";\n"),
            Format::Esm => {}
        }
        // Imports from outside the bundle come first, as imports are hoisted anyway.
        let mut bare: Vec<&str> = Vec::new();
        for module in &graph.modules {
            if !self.included(module.id) || module.kind != ModuleKind::Esm || !self.in_chunk(module.id, chunk) {
                continue;
            }
            for (request, edge) in module.record.requests.iter().zip(&module.edges) {
                if let (Edge::External(spec), RequestKind::Static) = (edge, request.kind) {
                    if !bare.contains(&spec.as_str()) {
                        bare.push(spec);
                    }
                }
            }
        }
        if bare.len() > 1 {
            // In the order they run in: each where the first module that imports it comes to it, after the modules that one imports before.
            let mut order: Vec<&str> = Vec::with_capacity(bare.len());
            let mut seen: HashSet<ModuleId> = HashSet::default();
            let mut open: Vec<(ModuleId, usize)> = Vec::new();
            for &root in self.plan.chunks[chunk].roots.iter().chain(&self.plan.chunks[chunk].modules) {
                if self.in_chunk(root, chunk) && seen.insert(root) {
                    open.push((root, 0));
                }
                while let Some((id, at)) = open.last_mut() {
                    let module = &graph.modules[id.index()];
                    let Some((request, edge)) = module.record.requests.get(*at).zip(module.edges.get(*at)) else {
                        open.pop();
                        continue;
                    };
                    *at += 1;
                    match edge {
                        Edge::External(spec) if request.kind == RequestKind::Static && bare.contains(&spec.as_str()) && !order.contains(&spec.as_str()) => order.push(spec),
                        Edge::Module(next) if request.kind == RequestKind::Static && self.in_chunk(*next, chunk) && seen.insert(*next) => open.push((*next, 0)),
                        _ => {}
                    }
                }
            }
            bare.sort_by_key(|spec| order.iter().position(|o| o == spec).unwrap_or(usize::MAX));
        }
        if self.helpers.require_shim && format == Format::Esm && !self.browser {
            out.push_str("import { createRequire as __createRequire } from \"node:module\";\nvar require = __createRequire(import.meta.url);\n");
        }
        if self.helpers.path_shim && format == Format::Esm && !self.browser {
            out.push_str("import { fileURLToPath as __fileURLToPath } from \"node:url\";\nimport { dirname as __pathDirname } from \"node:path\";\nvar __filename = __fileURLToPath(import.meta.url);\nvar __dirname = __pathDirname(__filename);\n");
        }
        if format == Format::Esm {
            for spec in &bare {
                let taken: Vec<(&ExtName, &str)> = links.externals[chunk].iter().filter_map(|key| if let Key::External(from, ext) = key { (from == spec).then(|| (ext, names[key].as_str())) } else { None }).collect();
                import_statements(&self.outside(spec), &taken, &mut out);
            }
        }
        // Other chunks of this build, in the order they have to run, then outside modules.
        if format == Format::Esm {
            for &dep in &links.deps[chunk] {
                if let Some(sheets) = self.sheet_files.get(dep).and_then(|file| file.stands_for.as_ref()) {
                    self.sheet_lines(chunk, sheets, &mut out);
                    continue;
                }
                if self.sheet_files.get(dep).is_some_and(|file| file.dropped) {
                    continue;
                }
                let file = json_string(&relative_specifier(&self.plan.chunks[chunk].file, &self.plan.chunks[dep].file));
                match links.imports[chunk].get(&dep) {
                    Some(keys) => {
                        let list: Vec<String> = keys.iter().map(|k| links.short.get(k).filter(|&short| *short != names[k]).map_or_else(|| names[k].clone(), |short| format!("{short} as {}", names[k]))).collect();
                        let _ = writeln!(out, "import {{ {} }} from {file};", list.join(", "));
                    }
                    None => {
                        let _ = writeln!(out, "import {file};");
                    }
                }
            }
            self.sheet_lines(chunk, self.sheet_files.get(chunk).and_then(|file| file.own.as_ref()).map_or(&[], std::slice::from_ref), &mut out);
        }
        for key in &links.externals[chunk] {
            if format != Format::Esm {
                break;
            }
            // (Those of the modules that are imported above are there already.)
            if let Key::External(spec, ext) = key {
                if !bare.contains(&spec.as_str()) {
                    import_statements(spec, &[(ext, names[key].as_str())], &mut out);
                }
            }
        }
        let helper_start = out.len();
        let needs_cjs = self.code.values().any(|c| matches!(c, Code::Wrapped { .. }));
        if needs_cjs {
            out.push_str(if self.legacy { es5_helpers::CJS } else { HELPER_CJS });
        }
        if self.helpers.esm {
            out.push_str(if self.legacy { es5_helpers::ESM } else { HELPER_ESM });
        }
        if self.helpers.decorate {
            out.push_str(HELPER_DECORATE);
        }
        if self.helpers.script_url {
            out.push_str(HELPER_SCRIPT_URL);
        }
        if self.helpers.metadata {
            out.push_str(HELPER_METADATA);
        }
        if self.helpers.std_decorators {
            out.push_str(HELPER_STD_DECORATORS);
        }
        if self.helpers.spread {
            out.push_str(if self.legacy { es5_helpers::SPREAD } else { HELPER_SPREAD });
        }
        if self.helpers.class_private {
            out.push_str(if self.legacy { es5_helpers::CLASS_PRIVATE } else { HELPER_CLASS_PRIVATE });
        }
        if self.helpers.es5_object {
            out.push_str(es5_helpers::OBJECT);
        }
        if self.helpers.es5_template {
            out.push_str(es5_helpers::TEMPLATE);
        }
        if self.helpers.es5_array {
            out.push_str(es5_helpers::ARRAY);
        }
        if self.helpers.es5_iter || self.legacy && (self.helpers.for_await || self.helpers.async_gen) {
            out.push_str(es5_helpers::ITER);
        }
        if self.helpers.es5_class {
            out.push_str(es5_helpers::CLASS);
        }
        if self.helpers.async_fn {
            out.push_str(if self.legacy { es5_helpers::ASYNC } else { HELPER_ASYNC });
        }
        if self.helpers.es5_generator {
            out.push_str(es5_helpers::GENERATOR);
        }
        if self.helpers.for_await || self.helpers.async_gen {
            out.push_str(if self.legacy { es5_helpers::FOR_AWAIT } else { HELPER_FOR_AWAIT });
        }
        if self.helpers.async_gen {
            out.push_str(if self.legacy { es5_helpers::ASYNC_GEN } else { HELPER_ASYNC_GEN });
            if self.legacy && self.target.supports(crate::target::Feature::Generator) {
                out.push_str(es5_helpers::YIELD_STAR);
            }
        }
        if self.code.values().any(|c| matches!(c, Code::Wrapped { require_cases: Some(_), .. })) {
            out.push_str(match format {
                Format::Esm if self.legacy => es5_helpers::REQ,
                Format::Cjs if self.legacy => es5_helpers::REQ_CJS,
                Format::Iife if self.legacy => es5_helpers::REQ_IIFE,
                Format::Esm => HELPER_REQ,
                Format::Cjs => HELPER_REQ_CJS,
                Format::Iife => HELPER_REQ_IIFE,
            });
        }
        if self.helpers.to_default {
            out.push_str(if self.legacy { es5_helpers::TO_DEFAULT } else { HELPER_TO_DEFAULT });
        }
        if self.helpers.to_ns {
            out.push_str(if self.legacy { es5_helpers::TO_NS } else { HELPER_TO_NS });
        }
        let has_ns = self.keys.iter().any(|k| matches!(k, Key::Namespace(_)));
        let starred = self.open_stars.values().any(|stars| !stars.is_empty());
        if starred {
            out.push_str(if self.legacy { es5_helpers::STAR } else { HELPER_STAR });
        }
        if has_ns {
            let marked = self.keys.iter().any(|k| matches!(k, Key::Namespace(id) if self.in_chunk(*id, chunk) && self.is_marked(*id)));
            out.push_str(match (self.legacy, marked) {
                (true, true) => es5_helpers::MARKED_NS,
                (true, false) => es5_helpers::NS,
                (false, true) => HELPER_MARKED_NS,
                (false, false) => HELPER_NS,
            });
        }
        if self.loads_sheets(chunk) {
            if self.scripts.is_some() {
                // The file is no module, and `modulepreload` would get it as one.
                out.push_str(&HELPER_SHEETS.replace("if (!has(\"modulepreload\", at(script))) add(\"modulepreload\", at(script)); ", ""));
            } else {
                out.push_str(HELPER_SHEETS);
            }
        }
        let helper_end = out.len();
        // The temporaries of rewritten syntax (`--target`) that the modules of this chunk use.
        let temps: Vec<&str> = self.temps.iter().filter(|(m, _)| self.in_chunk(*m, chunk)).map(|(_, n)| n.as_str()).collect();
        if !temps.is_empty() {
            let _ = writeln!(out, "var {};", temps.join(", "));
        }
        let mut default_only = false;
        // The roots of this file that pass on names nobody knows yet.
        let star_roots: Vec<ModuleId> = if cjs_entry.is_some() || format == Format::Iife && self.global_name.is_none() { Vec::new() } else { self.plan.chunks[chunk].roots.iter().copied().filter(|r| graph.module(*r).kind == ModuleKind::Esm).collect() };
        let root_stars = format != Format::Esm && star_roots.iter().any(|r| self.open_stars.get(r).is_some_and(|s| !s.is_empty()));
        let mut default_value: Option<String> = None;
        if format != Format::Esm {
            if format == Format::Cjs {
                // One that something is taken from is required for that below.
                let read: HashSet<&str> = links.externals[chunk].iter().filter_map(|key| if let Key::External(spec, _) = key { Some(spec.as_str()) } else { None }).collect();
                let last_alone = bare.iter().rposition(|spec| !read.contains(spec)).map_or(0, |at| at + 1);
                for spec in &bare[..last_alone] {
                    let _ = writeln!(out, "require({});", self.outside(spec));
                }
            }
            let mut taken: Vec<&Key> = links.externals[chunk].iter().collect();
            taken.sort_by_key(|key| if let Key::External(spec, _) = key { bare.iter().position(|b| b == spec).unwrap_or(usize::MAX) } else { usize::MAX });
            for key in taken {
                let Key::External(spec, ext) = key else { continue };
                let name = &names[key];
                let source = match format {
                    Format::Cjs => format!("require({})", self.outside(spec)),
                    _ => self.globals.iter().find(|(s, _)| s == spec).map(|(_, g)| g.clone()).unwrap_or_else(|| "undefined".to_string()),
                };
                let _ = match ext {
                    ExtName::Namespace { marked } => writeln!(out, "var {name} = __toNs({source}{});", if *marked { "" } else { ", 1" }),
                    ExtName::Default { marked } => writeln!(out, "var {name} = __toDefault({source}{});", if *marked { "" } else { ", 1" }),
                    ExtName::Named(n) if is_identifier_name(n) => writeln!(out, "var {name} = {source}.{n};"),
                    ExtName::Named(n) => writeln!(out, "var {name} = {source}[{}];", json_string(n)),
                };
            }
            // The entry's exports, as getters so they can be defined before the modules run.
            let target = if format == Format::Cjs { "exports" } else { "__exports" };
            // An iife with no global name has nobody to hand its exports to.
            // `Auto`: an entry that only has a default export is the value itself, assigned when the modules have run.
            default_only = (format == Format::Cjs || format == Format::Iife && self.global_name.is_some()) && self.cjs_exports == CjsExports::Auto && cjs_entry.is_none() && links.exports[chunk].is_empty() && !root_stars && matches!(exports, [(name, _)] if name == "default");
            if default_only {
                default_value = Some(self.text_of(&exports[0].1, names));
            }
            if (!exports.is_empty() || root_stars || !links.exports[chunk].is_empty()) && cjs_entry.is_none() && !default_only && (format != Format::Iife || self.global_name.is_some()) {
                // (A file that the table of the scripts runs is given the function with its `require`.)
                let given = self.scripts.is_some() && !self.plan.chunks[chunk].is_entry;
                if !given {
                    out.push_str(if self.legacy { es5_helpers::EXPORT } else { HELPER_EXPORT });
                }
                if format == Format::Iife {
                    out.push_str("var __exports = {};\n");
                }
                let mut fields: Vec<String> = exports
                    .iter()
                    .map(|(name, pieces)| {
                        let label = if is_identifier_name(name) { name.clone() } else { json_string(name) };
                        self.arrow_expr(&format!("{label}: "), "", &self.text_of(pieces, names))
                    })
                    .collect();
                // What other files of the build read from this one (`--preserve-modules`) goes by the names it has in the build.
                if format == Format::Cjs {
                    for key in &links.exports[chunk] {
                        let name = &names[key];
                        if !exports.iter().any(|(public, _)| public == name) {
                            fields.push(format!("{name}: () => {name}"));
                        }
                    }
                }
                let _ = writeln!(out, "{}({target}, {{ {} }});", if given { "require.give" } else { "__export" }, fields.join(", "));
                if format == Format::Cjs && !given {
                    out.push_str("Object.defineProperty(exports, \"__esModule\", { value: true });\n");
                }
            }
        }
        // Top-level await for a target that lacks it: everything that runs is the body of an async function (the imports stay outside,
        // as they must), or of a generator that `__async` runs when the target has no async functions either.
        if self.tla_wrap {
            out.push_str(if self.lowers_async_functions() { "__async(void 0, null, function* () {\n" } else { "(async () => {\n" });
        }
        cuts.push(out.len());
        // CommonJS and JSON modules, each a lazy function.
        for module in &graph.modules {
            if !self.in_chunk(module.id, chunk) {
                continue;
            }
            let Some(Code::Wrapped { edits, json, require_cases }) = self.code.get(&module.id) else { continue };
            // The exports that nothing reads are cut with the other edits.
            let with_cuts: Vec<Edit>;
            let edits: &Vec<Edit> = match self.cjs_cuts.get(&module.id) {
                Some(spans) if !*json => {
                    with_cuts = edits.iter().cloned().chain(spans.iter().map(|&(start, end)| Edit { start, end, pieces: Vec::new(), shorthand: None, transparent: false })).collect();
                    &with_cuts
                }
                _ => edits,
            };
            let name = &names[&Key::Require(module.id)];
            let nest = if *json { None } else { self.nest_plan(module, edits) };
            let body = if nest.is_some() {
                String::new()
            } else if *json && crate::json_names::may_name_the_prototype(&module.source) {
                format!("module.exports = JSON.parse({});", json_string(module.source.trim()))
            } else if *json {
                let trimmed = module.source.trim();
                let from = (trimmed.as_ptr() as usize - module.source.as_ptr() as usize) as u32;
                let mut body = String::from("module.exports = ");
                self.copy(&mut body, module.id, from, from + trimmed.len() as u32);
                body.push(';');
                body
            } else {
                // A hashbang line is only valid at the start of a file.
                let start = if module.source.starts_with("#!") { module.source.find('\n').unwrap_or(module.source.len()) as u32 } else { 0 };
                self.render(module.id, start, module.source.len() as u32, edits, names)
            };
            if let Some(nest) = &nest {
                // The module's body is cut into pieces the minifier takes side by side: what comes before and after it stays as text,
                // with its names marked so the minifier writes them as it names them elsewhere.
                let scope = bodies.len() + 1;
                let open = match require_cases {
                    None => format!("var {name} = __cjs(function (exports, module) {{\n"),
                    Some(_) => format!("var {name} = __cjs(function (exports, module, require) {{\n"),
                };
                let close = match require_cases {
                    None => "\n});\n".to_string(),
                    Some(cases) => {
                        // The arrow's two parameters are names of the module's scope, so they are shortened with the rest.
                        let mut table = format!("__req({} {{ switch (__i) {{ ", self.arrow_head_with("__i, __r"));
                        let list: Vec<String> = cases.iter().map(|(spec, pieces)| format!("case {}: return {}", json_string(spec), self.text_of(pieces, names))).collect();
                        table.push_str(&list.join("; "));
                        let url = if format != Format::Esm { "0".to_string() } else if self.original_paths { file_url(&module.path) } else { "import.meta.url".to_string() };
                        let _ = write!(table, " }} return __r(__i) }}, {url})");
                        format!("\n}}, {table});\n")
                    }
                };
                let at = out.len();
                mark_names(&open, at, &mut shared_names, |word| match word {
                    "var" | "function" => None,
                    w if w == name.as_str() => Some((0, true)),
                    "exports" | "module" | "require" => Some((scope, true)),
                    _ => Some((0, false)),
                });
                out.push_str(&open);
                out.push_str(&self.render(module.id, nest.prefix.0, nest.prefix.1, edits, names));
                fixed.push(at..out.len());
                cuts.push(out.len());
                let body = bodies.len();
                bodies.push(out.len()..out.len());
                let mut inner = nest.inner.iter().peekable();
                let mut k = 0;
                while k + 1 < nest.cuts.len() {
                    let Some(function) = inner.next_if(|f| f.prefix.0 == nest.cuts[k]) else {
                        // Up to the next function that is cut itself.
                        let end = inner.peek().map_or(nest.cuts.len() - 1, |f| nest.cuts.partition_point(|&c| c < f.prefix.0));
                        self.render_statements(module, &nest.cuts[k..=end], &nest.lone[k..end], edits, names, &mut out, &mut cuts, &mut held);
                        k = end;
                        continue;
                    };
                    k += 1;
                    // The words of the opening are `function`, the function's name and its parameters. (With a source map the text starts and ends
                    // with tags, which count as words or as part of the first one.)
                    let at = out.len();
                    let open = self.render(module.id, function.prefix.0, function.prefix.1, edits, names);
                    let own = crate::minify::word_spans(&open).into_iter().skip(1).take(1 + function.params);
                    shared_names.extend(own.enumerate().map(|(k, w)| (at + w.start..at + w.end, if k == 0 { scope } else { bodies.len() + 1 }, true)));
                    out.push_str(&open);
                    fixed.push(at..out.len());
                    cuts.push(out.len());
                    let from = out.len();
                    self.render_statements(module, &function.cuts, &function.lone, edits, names, &mut out, &mut cuts, &mut held);
                    bodies.push(from..out.len());
                    let at = out.len();
                    out.push_str(&self.render(module.id, function.suffix.0, function.suffix.1, edits, names));
                    fixed.push(at..out.len());
                    cuts.push(out.len());
                }
                bodies[body].end = out.len();
                let at = out.len();
                out.push_str(&self.render(module.id, nest.suffix.0, nest.suffix.1, edits, names));
                let close_at = out.len();
                mark_names(&close, close_at, &mut shared_names, |word| if matches!(word, "__i" | "__r") { Some((0, true)) } else { Some((0, false)) });
                out.push_str(&close);
                fixed.push(at..out.len());
                cuts.push(out.len());
                continue;
            }
            match require_cases {
                None => {
                    out.push_str(&format!("var {name} = __cjs(function (exports, module) {{\n"));
                    crate::par::push_str(&mut out, &body);
                    out.push_str("\n});\n");
                }
                Some(cases) => {
                    let mut table = format!("__req({} {{ switch (id) {{ ", self.arrow_head_with("id, r"));
                    for (spec, pieces) in cases {
                        let _ = write!(table, "case {}: return {}; ", json_string(spec), self.text_of(pieces, names));
                    }
                    // Anything else is looked up like Node would from the module's own place.
                    let url = if format != Format::Esm { "0".to_string() } else if self.original_paths { file_url(&module.path) } else { "import.meta.url".to_string() };
                    let _ = write!(table, "}} return r(id); }}, {url})");
                    out.push_str(&format!("var {name} = __cjs(function (exports, module, require) {{\n"));
                    crate::par::push_str(&mut out, &body);
                    let _ = write!(out, "\n}}, {table});\n");
                }
            }
            cuts.push(out.len());
        }
        // Namespace objects of ES modules: getters, so they can be built before the modules run.
        for key in &self.keys {
            let Key::Namespace(id) = key else { continue };
            if graph.module(*id).kind != ModuleKind::Esm || !self.in_chunk(*id, chunk) {
                continue;
            }
            let mut fields = Vec::new();
            for (name, pieces) in self.ns_entries.get(id).map(|v| v.as_slice()).unwrap_or(&[]) {
                let label = if is_identifier_name(name) { name.clone() } else { json_string(name) };
                fields.push(self.arrow_expr(&format!("{label}: "), "", &self.text_of(pieces, names)));
            }
            let _ = writeln!(out, "var {} = __ns({{ {} }}{});", names[key], fields.join(", "), if self.is_marked(*id) { ", 1" } else { "" });
            cuts.push(out.len());
        }
        // The names only the running program knows are copied when the module that has them has run: at once for one outside the bundle or in
        // another file, and after its own turn for a CommonJS module (for a namespace of a module that starts lazily, when that starts).
        let (mut stars_after, mut lazy_stars): (HashMap<ModuleId, Vec<String>>, HashMap<ModuleId, Vec<String>>) = Default::default();
        let own_turn: HashSet<ModuleId> = order.iter().filter_map(|item| if let Item::RunCommonJs(m) = item { Some(*m) } else { None }).filter(|m| self.in_chunk(*m, chunk)).collect();
        let targets = self.keys.iter().filter_map(|key| if let Key::Namespace(id) = key { Some((*id, names[key].clone())) } else { None }).filter(|(id, _)| graph.module(*id).kind == ModuleKind::Esm && self.in_chunk(*id, chunk));
        let exported = star_roots.iter().filter(|_| root_stars).map(|r| (*r, if format == Format::Cjs { "exports".to_string() } else { "__exports".to_string() }));
        for (id, target) in targets.chain(exported) {
            for (star, pieces) in self.open_stars.get(&id).map(|v| v.as_slice()).unwrap_or(&[]) {
                let line = format!("__star({target}, {});\n", self.text_of(pieces, names));
                match star {
                    crate::link::OpenStar::CommonJs(_) if self.wrapped.contains(&id) => lazy_stars.entry(id).or_default().push(line),
                    crate::link::OpenStar::CommonJs(m) if own_turn.contains(m) => stars_after.entry(*m).or_default().push(line),
                    _ => {
                        out.push_str(&line);
                        cuts.push(out.len());
                    }
                }
            }
        }
        // ES modules that start lazily: hoisted declarations, hoisted functions, an init function.
        for module in &graph.modules {
            if !self.wrapped.contains(&module.id) || !self.in_chunk(module.id, chunk) {
                continue;
            }
            let Some(Code::Esm(code)) = self.code.get(&module.id) else { continue };
            let mut hoisted: Vec<String> = Vec::new();
            let mut functions = String::new();
            let mut body = String::new();
            for first in self.lazy_first(module.id) {
                let key = match first {
                    Item::RunLazy(m) if self.wrapped.contains(&m) => Key::Init(m),
                    Item::RunCommonJs(m) => Key::Require(m),
                    _ => continue,
                };
                let _ = writeln!(body, "{}();", names[&key]);
            }
            for line in lazy_stars.remove(&module.id).unwrap_or_default() {
                body.push_str(&line);
            }
            for stmt in &code.stmts {
                let text = self.render_stmt_body(module.id, stmt, names);
                match (&stmt.shape, &stmt.form) {
                    (Shape::Declared { symbol, needs_var, alone }, _) => {
                        if *needs_var || *alone {
                            let name = names[&Key::Symbol(module.id, *symbol)].clone();
                            if !hoisted.contains(&name) {
                                hoisted.push(name);
                            }
                        }
                        body.push_str(&text);
                        body.push('\n');
                        continue;
                    }
                    (Shape::Function, _) => {
                        functions.push_str(&text);
                        functions.push('\n');
                        continue;
                    }
                    (Shape::Vars(decls), _) => {
                        for &sym in &stmt.declares {
                            let name = names[&Key::Symbol(module.id, sym)].clone();
                            if !hoisted.contains(&name) {
                                hoisted.push(name);
                            }
                        }
                        let parts: Vec<String> = decls
                            .iter()
                            .filter_map(|d| {
                                let init = d.init?;
                                let target = self.render(module.id, d.target.0, d.target.1, &stmt.edits, names);
                                let value = self.render(module.id, init.0, init.1, &stmt.edits, names);
                                Some(if d.object_pattern { format!("({target} = {value})") } else { format!("{target} = {value}") })
                            })
                            .collect();
                        if !parts.is_empty() {
                            body.push_str(&parts.join(", "));
                            body.push_str(";\n");
                        }
                        continue;
                    }
                    _ => {}
                }
                let converted = match &stmt.form {
                    Form::DefaultValue(key) => {
                        let name = names[key].clone();
                        if !hoisted.contains(&name) {
                            hoisted.push(name);
                        }
                        // `render_stmt` wrote `var name = value;`: keep only the assignment.
                        text.strip_prefix("var ").unwrap_or(&text).to_string()
                    }
                    Form::Class { key, .. } => {
                        let name = names[key].clone();
                        if !hoisted.contains(&name) {
                            hoisted.push(name.clone());
                        }
                        // Always an assignment, whether or not the name changed.
                        let raw = self.render(module.id, stmt.start, stmt.end, &stmt.edits, names);
                        let _ = &text;
                        format!("{name} = {raw};{}", self.render_trailer(module.id, stmt, names))
                    }
                    _ => text,
                };
                body.push_str(&converted);
                body.push('\n');
            }
            if !hoisted.is_empty() {
                let _ = writeln!(out, "var {};", hoisted.join(", "));
            }
            out.push_str(&functions);
            let _ = write!(out, "var {} = __esm({} {{\n{body}}});\n", names[&Key::Init(module.id)], self.arrow_head());
            cuts.push(out.len());
        }
        // Files of this build that this one reads from (`--preserve-modules`), in the order they have to run. They come after the functions
        // that stand for the CommonJS modules of this file are defined and before anything runs, so files that need one another in a circle
        // find what they ask of each other.
        if format == Format::Cjs {
            for &dep in &links.deps[chunk] {
                if let Some(sheets) = self.sheet_files.get(dep).and_then(|file| file.stands_for.as_ref()) {
                    self.sheet_lines(chunk, sheets, &mut out);
                    continue;
                }
                if self.sheet_files.get(dep).is_some_and(|file| file.dropped) {
                    continue;
                }
                let to = &self.plan.chunks[dep].file;
                let file = json_string(&if self.scripts.is_some() { to.clone() } else { relative_specifier(&self.plan.chunks[chunk].file, to) });
                match links.imports[chunk].get(&dep) {
                    Some(_) if in_circle(dep) => {
                        let _ = writeln!(out, "var __d{dep} = () => require({file});");
                    }
                    Some(_) => {
                        let _ = writeln!(out, "var __d{dep} = require({file});");
                    }
                    None => {
                        let _ = writeln!(out, "require({file});");
                    }
                }
                cuts.push(out.len());
            }
            self.sheet_lines(chunk, self.sheet_files.get(chunk).and_then(|file| file.own.as_ref()).map_or(&[], std::slice::from_ref), &mut out);
            cuts.push(out.len());
        }
        if let Some(pieces) = self.ready_calls.get(&chunk) {
            let _ = writeln!(out, "await {}();", self.text_of(pieces, names));
            cuts.push(out.len());
        }
        let mut made = self.render_side_by_side(chunk, order, names);
        if let Some(made) = &made {
            out.reserve(made.parts.iter().map(|(text, _)| text.len()).sum::<usize>() + 4096);
        }
        for item in order {
            let (Item::Run(m) | Item::RunLazy(m) | Item::RunCommonJs(m)) = item;
            if !self.in_chunk(*m, chunk) {
                continue;
            }
            match item {
                Item::RunCommonJs(id) => {
                    let prefix = match (cjs_entry == Some(*id), format) {
                        (true, Format::Cjs) => "module.exports = ",
                        (true, _) => "return ",
                        _ => "",
                    };
                    let _ = writeln!(out, "{prefix}{}();", names[&Key::Require(*id)]);
                    cuts.push(out.len());
                    for line in stars_after.remove(id).unwrap_or_default() {
                        out.push_str(&line);
                        cuts.push(out.len());
                    }
                }
                Item::RunLazy(id) => {
                    let _ = writeln!(out, "{}();", names[&Key::Init(*id)]);
                    cuts.push(out.len());
                }
                Item::Run(id) => {
                    let Some(Code::Esm(code)) = self.code.get(id) else { continue };
                    // Without a source map (whose marks are numbered through the bundle) the text of a module is the same from build to
                    // build while its scan stands and the names in it are given again.
                    let keep = self.keep_scans && !self.mapping && !self.hot && graph.module(*id).source.len() <= KEPT_MODULE_BYTES;
                    let (base, first) = (out.len(), cuts.len());
                    ran.push((*id, first));
                    if keep {
                        let kept = code.written.lock().expect("written module");
                        if let Some(kept) = kept.as_ref().filter(|w| w.minified == self.nesting && w.names.iter().all(|(key, name)| names.get(key) == Some(name))) {
                            out.push_str(&kept.text);
                            cuts.extend(kept.ends.iter().map(|&end| base + end as usize));
                            REUSED_TEXTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            continue;
                        }
                    }
                    if let Some(made) = &mut made {
                        made.write(code.stmts.len(), &mut out, &mut cuts);
                        continue;
                    }
                    for stmt in &code.stmts {
                        out.push_str(&self.render_stmt(*id, stmt, names));
                        out.push('\n');
                        cuts.push(out.len());
                    }
                    if keep {
                        *code.written.lock().expect("written module") = names_written(*id, &code.stmts).map(|used| WrittenModule {
                            text: out[base..].to_string(),
                            ends: cuts[first..].iter().map(|&end| (end - base) as u32).collect(),
                            names: used.into_iter().map(|key| { let name = names[&key].clone(); (key, name) }).collect(),
                            minified: self.nesting,
                        });
                    }
                }
            }
        }
        for (root, key, pieces) in &self.alias_values {
            if self.plan.root_chunk.get(root) != Some(&chunk) || cjs_entry == Some(*root) {
                continue;
            }
            let _ = writeln!(out, "var {} = {};", names[key], self.text_of(pieces, names));
            cuts.push(out.len());
        }
        if let Some(value) = default_value.filter(|_| default_only) {
            let _ = writeln!(out, "{} {value};", if format == Format::Iife { "return" } else { "module.exports =" });
            cuts.push(out.len());
        }
        // Node finds the names of a CommonJS file by reading it, not by running it; this says them (as other bundlers write it), so
        // `import { name } from "./file.cjs"` works.
        let of_node = self.cjs_exports == CjsExports::Auto || !self.browser && self.scripts.is_none() && self.plan.chunks[chunk].is_entry;
        if format == Format::Cjs && of_node && cjs_entry.is_none() && !default_only {
            let mut listed: Vec<String> = exports.iter().map(|(name, _)| name.clone()).chain(links.exports[chunk].iter().map(|k| names[k].clone())).filter(|n| is_identifier_name(n) && n != "default").collect();
            listed.sort();
            listed.dedup();
            // (`...require("x")` is how Node is told of the names of another module.)
            for star in star_roots.iter().flat_map(|r| self.open_stars.get(r)).flatten() {
                if let (crate::link::OpenStar::External(spec), _) = star {
                    listed.push(format!("...require({})", self.outside(spec)));
                }
            }
            if !listed.is_empty() {
                let _ = writeln!(out, "{CJS_NAMES}{} }});", listed.join(", "));
                cuts.push(out.len());
            }
        }
        if self.tla_wrap {
            out.push_str(if self.lowers_async_functions() { "});\n" } else { "})();\n" });
            // The pieces the minifier would take side by side cannot be cut inside the wrapper.
            cuts.clear();
            fixed.clear();
            bodies.clear();
            held.clear();
            shared_names.clear();
        }
        let mut tail = None;
        if format == Format::Iife {
            if self.global_name.is_some() && (!exports.is_empty() || root_stars) && cjs_entry.is_none() && !default_only {
                out.push_str("return __exports;\n");
            }
            tail = Some(out.len());
            out.push_str("})();\n");
        }
        if let Some((_, after)) = universal {
            tail = Some(out.len());
            out.push_str(after);
        }
        if format == Format::Esm && (!exports.is_empty() || !links.exports[chunk].is_empty()) {
            // The root's own exports, then the names other chunks take from this one.
            let mut list: Vec<String> = exports
                .iter()
                .map(|(name, pieces)| {
                    let local = self.text_of(pieces, names);
                    let exported = if is_identifier_name(name) || name == "default" { name.clone() } else { json_string(name) };
                    if &local == name { local } else { format!("{local} as {exported}") }
                })
                .collect();
            for key in &links.exports[chunk] {
                let entry = links.short.get(key).filter(|&short| *short != names[key]).map_or_else(|| names[key].clone(), |short| format!("{} as {short}", names[key]));
                if !list.contains(&entry) {
                    list.push(entry);
                }
            }
            let _ = writeln!(out, "export {{ {} }};", list.join(", "));
        }
        if format == Format::Esm {
            let mut passed: Vec<String> = Vec::new();
            for star in star_roots.iter().flat_map(|r| crate::link::open_stars(graph, *r)) {
                if let crate::link::OpenStar::External(spec) = star {
                    if !passed.contains(&spec) {
                        let _ = writeln!(out, "export * from {};", json_string(&spec));
                        passed.push(spec);
                    }
                }
            }
        }
        // Of several files, each keeps only the helpers it uses (they are written for all, at first).
        if (self.preserve || self.plan.chunks.len() > 1) && helper_end > helper_start {
            let region = out[helper_start..helper_end].to_string();
            let rest_before = &out[..helper_start];
            let rest_after = &out[helper_end..];
            let lines: Vec<&str> = region.split_inclusive('\n').collect();
            let name_of = |line: &str| line.strip_prefix("var ").and_then(|l| l.split([' ', '=']).next()).map(str::to_string);
            let mut keep = vec![false; lines.len()];
            loop {
                let mut changed = false;
                for (i, line) in lines.iter().enumerate() {
                    if keep[i] {
                        continue;
                    }
                    let Some(name) = name_of(line) else { keep[i] = true; changed = true; continue };
                    let used = rest_before.contains(&name) || rest_after.contains(&name) || lines.iter().enumerate().any(|(j, other)| j != i && keep[j] && other.contains(&name));
                    if used {
                        keep[i] = true;
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }
            let kept: String = lines.iter().zip(&keep).filter(|(_, k)| **k).map(|(l, _)| *l).collect();
            if kept.len() != region.len() {
                let removed = region.len() - kept.len();
                out.replace_range(helper_start..helper_end, &kept);
                let shift = |n: &mut usize| if *n >= helper_end { *n -= removed };
                cuts.iter_mut().for_each(shift);
                fixed.iter_mut().for_each(|r| { shift(&mut r.start); shift(&mut r.end); });
                bodies.iter_mut().for_each(|r| { shift(&mut r.start); shift(&mut r.end); });
                shared_names.iter_mut().for_each(|(r, _, _)| { shift(&mut r.start); shift(&mut r.end); });
                if let Some(t) = tail.as_mut() { shift(t); }
                shift(&mut head);
            }
        }
        // The functions of modules that start lazily stand together in the text, with no cut between them.
        let lazy = graph.modules.iter().any(|m| m.kind == ModuleKind::Esm && self.wrapped.contains(&m.id) && self.in_chunk(m.id, chunk));
        let told = if !lazy { self.tell(&ran, &held, cuts.len(), names).map(std::sync::Arc::new) } else { None };
        let layout = crate::minify::Layout { head, tail: tail.unwrap_or(out.len()), reserved: if format == Format::Iife { self.global_name.iter().map(|name| name.split('.').next().unwrap_or(name).to_string()).collect() } else { Vec::new() }, told, cuts, fixed, names: shared_names, bodies };
        (out, layout)
    }
}

// ---- TypeScript that becomes JavaScript ---------------------------------------------------------

impl Scanner<'_, '_> {
    fn eval_enum(&self, id: NodeId, enum_node: NodeId, values: &HashMap<crate::ast::Atom, EnumValue>) -> Option<EnumValue> {
        crate::enums::eval(self.ast, self.semantic, id, enum_node, values)
    }

    /// Whether the top-level enum `node` is the only enum or namespace of its name, so nothing adds to it.
    fn enum_stands_alone(&mut self, node: NodeId) -> bool {
        let NodeKind::TsEnum { name, .. } = self.ast[node].kind else { return false };
        if self.in_wrapper || self.top_decl != Some(node) {
            return false;
        }
        let Some(symbol) = self.semantic.symbol_of(name) else { return false };
        if self.semantic.symbol(symbol).kind != SymbolKind::Var {
            return false;
        }
        if self.shared_names.is_none() {
            let ast = self.ast;
            let mut seen = HashSet::default();
            let mut shared = HashSet::default();
            if let NodeKind::Program(body) = ast[ast.root].kind {
                for &stmt in ast.list(body) {
                    let decl = match ast[stmt].kind {
                        NodeKind::ExportNamed(export) => ast.export(export).decl.unwrap_or(stmt),
                        _ => stmt,
                    };
                    if let NodeKind::TsEnum { name, .. } | NodeKind::TsNamespace { name, .. } = ast[decl].kind {
                        if let Some(symbol) = self.semantic.symbol_of(name) {
                            if !seen.insert(symbol) {
                                shared.insert(symbol);
                            }
                        }
                    }
                }
            }
            self.shared_names = Some(shared);
        }
        !self.shared_names.as_ref().unwrap().contains(&symbol)
    }

    /// `enum E { A = 1, B }` as `((E) => { E[E["A"] = 1] = "A"; ... })(E || (E = {}));`
    fn ts_enum_edit(&mut self, node: NodeId) {
        let NodeKind::TsEnum { name, members } = self.ast[node].kind else { return };
        let alone = self.enum_stands_alone(node);
        let inline_var = self.top_decl != Some(node);
        let target = self.decl_name(name);
        let mut pieces: Vec<Piece> = Vec::new();
        let text = |s: &str| Piece::Text(s.to_string());
        if alone {
            // The statement's `var` is written around this (see `render_stmt`).
            pieces.extend(target.iter().cloned());
            pieces.push(text(" = "));
        } else if inline_var {
            pieces.push(text("var "));
            pieces.extend(target.iter().cloned());
            pieces.push(text(";\n"));
        }
        pieces.push(text(if self.bundler.legacy { "(function (" } else { "((" }));
        pieces.extend(target.iter().cloned());
        pieces.push(text(if self.bundler.legacy { ") {\n" } else { ") => {\n" }));
        let mut values: HashMap<crate::ast::Atom, EnumValue> = HashMap::default();
        let mut auto: Option<f64> = Some(0.0);
        let mut previous: Option<String> = None;
        for &member in self.ast.list(members) {
            let NodeKind::TsEnumMember { name: member_name, init } = self.ast[member].kind else { continue };
            let (member_text, atom) = match self.ast[member_name].kind {
                NodeKind::BindingIdent(a) => (self.ast.atom(a).to_string(), Some(a)),
                NodeKind::Str(a) => (self.ast.atom(a).to_string(), None),
                _ => continue,
            };
            let known = match init {
                Some(e) => self.eval_enum(e, node, &values),
                None => auto.map(EnumValue::Num),
            };
            let (value, numeric) = match (&known, init) {
                (Some(EnumValue::Num(n)), _) => (vec![Piece::Text(number_text(*n))], true),
                (Some(EnumValue::Str(t)), _) => (vec![Piece::Text(json_string(t))], false),
                (None, Some(e)) => {
                    let s = self.ast[e].span;
                    (vec![Piece::Range(s.start, s.end)], true)
                }
                (None, None) => {
                    // A member after one whose value is only known at run time.
                    let mut after = target.clone();
                    after.push(Piece::Text(format!("[{}] + 1", json_string(previous.as_deref().unwrap_or("")))));
                    (after, true)
                }
            };
            auto = match &known {
                Some(EnumValue::Num(n)) => Some(n + 1.0),
                _ => None,
            };
            if let (Some(a), Some(v)) = (atom, known) {
                values.insert(a, v);
            }
            let key = json_string(&member_text);
            pieces.push(text("\t"));
            pieces.extend(target.iter().cloned());
            if numeric {
                pieces.push(text("["));
                pieces.extend(target.iter().cloned());
                pieces.push(text(&format!("[{key}] = ")));
                pieces.extend(value);
                pieces.push(text(&format!("] = {key};\n")));
            } else {
                pieces.push(text(&format!("[{key}] = ")));
                pieces.extend(value);
                pieces.push(text(";\n"));
            }
            previous = Some(member_text);
        }
        if alone {
            pieces.push(text("\treturn "));
            pieces.extend(target.iter().cloned());
            pieces.push(text(";\n})({});"));
        } else {
            pieces.push(text("})("));
            pieces.extend(target.iter().cloned());
            pieces.push(text(" || ("));
            pieces.extend(target.iter().cloned());
            pieces.push(text(" = {}));"));
        }
        self.push(node, pieces);
    }

    fn namespace_has_values(&self, node: NodeId) -> bool {
        self.ast.ts_namespace_has_values(node)
    }

    /// `namespace N { export const a = 1; }` as an immediately called function that fills in
    /// `N`, with `N.a = a` after each exported declaration.
    fn ts_namespace_edit(&mut self, node: NodeId) {
        let NodeKind::TsNamespace { name, body } = self.ast[node].kind else { return };
        if !self.namespace_has_values(node) {
            self.push(node, Vec::new());
            return;
        }
        let inline_var = self.top_decl != Some(node);
        let target = self.decl_name(name);
        let text = |s: &str| Piece::Text(s.to_string());
        let mut pieces: Vec<Piece> = Vec::new();
        let declares_var = self.semantic.symbol_of(name).is_none_or(|s| self.semantic.symbol(s).kind == SymbolKind::Var);
        if inline_var && declares_var {
            pieces.push(text("var "));
            pieces.extend(target.iter().cloned());
            pieces.push(text(";\n"));
        }
        pieces.push(text("(function ("));
        pieces.extend(target.iter().cloned());
        pieces.push(text(") {\n"));
        for &item in self.ast.list(body) {
            match self.ast[item].kind {
                NodeKind::TsExport(decl) => {
                    let span = self.ast[decl].span;
                    if matches!(self.ast[decl].kind, NodeKind::TsNamespace { .. }) && !self.namespace_has_values(decl) {
                        continue;
                    }
                    pieces.push(Piece::Range(span.start, span.end));
                    for exported in self.exported_names(decl) {
                        pieces.push(text(";\n"));
                        pieces.extend(target.iter().cloned());
                        pieces.push(text(&format!(".{exported} = {exported};")));
                    }
                    pieces.push(text("\n"));
                }
                NodeKind::Empty => {}
                _ => {
                    let span = self.ast[item].span;
                    pieces.push(Piece::Range(span.start, span.end));
                    pieces.push(text("\n"));
                }
            }
        }
        pieces.push(text("})("));
        pieces.extend(target.iter().cloned());
        pieces.push(text(" || ("));
        pieces.extend(target.iter().cloned());
        pieces.push(text(" = {}));"));
        self.push(node, pieces);
    }

    /// The names a declaration inside a namespace body introduces.
    fn exported_names(&self, decl: NodeId) -> Vec<String> {
        let ast = self.ast;
        let mut idents = Vec::new();
        match ast[decl].kind {
            NodeKind::VarDecl { decls, .. } => {
                for &d in ast.list(decls) {
                    if let NodeKind::VarDeclarator { target, .. } = ast[d].kind {
                        crate::semantic::binding_idents(ast, target, &mut idents);
                    }
                }
            }
            NodeKind::Function { name: Some(n), .. } | NodeKind::Class { name: Some(n), .. } | NodeKind::TsEnum { name: n, .. } | NodeKind::TsNamespace { name: n, .. } => idents.push(n),
            _ => {}
        }
        idents
            .into_iter()
            .filter_map(|i| match ast[i].kind {
                NodeKind::BindingIdent(a) => Some(ast.atom(a).to_string()),
                _ => None,
            })
            .collect()
    }

    /// `constructor(private x)` assigns `this.x = x` before the rest of the body, after
    /// `super(...)` if there is one.
    fn parameter_properties(&mut self, function: NodeId) {
        let props = self.ast.param_props_of(function);
        if props.is_empty() || self.assigned.contains(&function) {
            return;
        }
        let NodeKind::Function { body, .. } = self.ast[function].kind else { return };
        let NodeKind::Block(statements) = self.ast[body].kind else { return };
        let super_call = self.ast.list(statements).iter().find(|&&s| match self.ast[s].kind {
            NodeKind::ExprStmt(e) => matches!(self.ast[e].kind, NodeKind::Call { callee, .. } if matches!(self.ast[callee].kind, NodeKind::Super)),
            _ => false,
        });
        let at = match super_call {
            Some(&s) => self.ast[s].span.end,
            None => self.ast[body].span.start + 1,
        };
        // (An object of an es5 class is what `super` gave, not the `this` that `new` made.)
        let this = if super_call.is_some() && self.legacy_syntax() { "_$this" } else { "this" };
        let mut text = String::new();
        for &prop in props {
            if let NodeKind::BindingIdent(a) = self.ast[prop].kind {
                let name = self.ast.atom(a);
                text.push_str(&format!("\n{this}.{name} = {name};"));
            }
        }
        if let Some(init) = self.late_fields.get(&function) {
            text.push_str(&format!(" {init}.call({this});"));
        }
        self.edits.push(Edit { start: at, end: at, pieces: vec![Piece::Text(text)], shorthand: None, transparent: false });
    }
}

// ---- JSX --------------------------------------------------------------------------------------

impl Scanner<'_, '_> {
    /// A dotted name such as `React.createElement`, its first part resolved like any
    /// reference to a module-level name in this file.
    fn dotted_pieces(&mut self, path: &str) -> Vec<Piece> {
        let mut parts = path.split('.');
        let root = parts.next().unwrap_or("");
        let symbol = self.ast.find_atom(root).and_then(|atom| self.semantic.lookup_local(self.semantic.root_scope(), atom));
        let mut pieces = match symbol.and_then(|sym| if self.in_wrapper { None } else { self.symbol_pieces(sym) }) {
            Some(pieces) => pieces,
            None => vec![Piece::Text(root.to_string())],
        };
        for part in parts {
            pieces.push(Piece::Text(format!(".{part}")));
        }
        pieces
    }

    /// The line and column (from 0) at which an element starts in the module's text.
    fn element_place(&mut self, offset: u32) -> (u32, u32) {
        let source = &self.module.source;
        let positions = self.places.get_or_insert_with(|| crate::sourcemap::Positions::new(source));
        positions.at(offset)
    }

    /// One of the automatic runtime's exports (`jsx`, `jsxs`, `jsxDEV`, `Fragment`), as a callable.
    fn jsx_runtime_pieces(&mut self, name: &str) -> Vec<Piece> {
        let module = self.module;
        let graph = self.bundler.graph;
        if let Some(index) = module.record.jsx_runtime {
            if self.bundler.registry && !matches!(module.edges[index], Edge::Unresolved) {
                return vec![Piece::Text(format!("{}{index}{}.{name}", self.bundler.import_name().0, self.bundler.import_name().1))];
            }
            match &module.edges[index] {
                Edge::Module(target) => {
                    if let Some(binding) = resolve_export(graph, *target, name) {
                        return self.bundler.binding_pieces(Some(module.id), &binding);
                    }
                }
                Edge::External(specifier) => {
                    let binding = Binding::External { specifier: specifier.clone(), name: ImportName::Named(name.to_string()) };
                    return self.bundler.binding_pieces(Some(module.id), &binding);
                }
                Edge::Unresolved | Edge::Unasked => {}
            }
        }
        vec![Piece::Text(name.to_string())]
    }

    fn attr_name(&self, name: crate::ast::Atom) -> String {
        let text = self.ast.atom(name);
        if is_identifier_name(text) { text.to_string() } else { json_string(text) }
    }

    /// An attribute's value as the pieces of an expression.
    fn attr_value(&self, value: Option<NodeId>) -> Vec<Piece> {
        match value {
            None => vec![Piece::Text("true".into())],
            Some(v) => match self.ast[v].kind {
                NodeKind::Str(a) => vec![Piece::Text(json_string(self.ast.atom(a)))],
                _ => {
                    let span = self.ast[v].span;
                    vec![Piece::Range(span.start, span.end)]
                }
            },
        }
    }

    /// An attribute as a property: `name: value`, or `{ name }` for `name={name}` in output that is not minified.
    fn attr_pieces(&mut self, name: crate::ast::Atom, value: Option<NodeId>) -> Vec<Piece> {
        let ast = self.ast;
        let same = value.filter(|&v| {
            matches!(ast[v].kind, NodeKind::Ident(used) if ast.atom(used) == ast.atom(name) && self.module.source[ast[v].span.start as usize..ast[v].span.end as usize] == *ast.atom(name))
                && self.bundler.only_living
                && ast.atom(name) != "__proto__"
                && !self.lowers(crate::target::Feature::ObjectLiteral)
        });
        if let Some(value) = same {
            self.shorthand.insert(value);
            return self.attr_value(Some(value));
        }
        let mut pieces = vec![Piece::Text(format!("{}: ", self.attr_name(name)))];
        pieces.extend(self.attr_value(value));
        pieces
    }

    fn child_pieces(&self, child: NodeId) -> Vec<Piece> {
        match self.ast[child].kind {
            NodeKind::JsxText(a) => vec![Piece::Text(json_string(self.ast.atom(a)))],
            NodeKind::Spread(inner) => {
                let span = self.ast[inner].span;
                vec![Piece::Text("...".into()), Piece::Range(span.start, span.end)]
            }
            _ => {
                let span = self.ast[child].span;
                vec![Piece::Range(span.start, span.end)]
            }
        }
    }

    /// An element that stays as it is written: its names are the output's, also the one in its closing tag, which no node stands for.
    fn kept_jsx(&mut self, node: NodeId) {
        let ast = self.ast;
        let NodeKind::JsxElement(data) = ast[node].kind else { return };
        let tag = ast.jsx(data).tag;
        if matches!(ast[tag].kind, NodeKind::Str(_)) {
            return;
        }
        let module = self.module.id;
        let binding = match ast[tag].kind {
            NodeKind::Ident(_) => self.semantic.symbol_of(tag).map(|sym| self.bundler.linked.binding(module, sym).cloned().unwrap_or(Binding::Symbol { module, symbol: sym })),
            NodeKind::Member { object, prop } => match (ast[object].kind, ast[prop].kind) {
                (NodeKind::Ident(_), NodeKind::PropName(name)) => match self.semantic.symbol_of(object).and_then(|sym| self.bundler.linked.binding(module, sym)) {
                    Some(Binding::Namespace(target)) => resolve_export(self.bundler.graph, *target, ast.atom(name)),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        };
        let key = match binding {
            Some(Binding::Symbol { module, symbol }) => Some(Key::Symbol(module, symbol)),
            Some(Binding::DefaultValue { module, .. }) => Some(Key::Default(module)),
            Some(Binding::External { specifier, name: ImportName::Named(name) }) if name != "default" => Some(Key::External(specifier, ExtName::Named(name))),
            Some(Binding::External { specifier, name: ImportName::Default | ImportName::Named(_) }) => Some(Key::External(specifier, ExtName::Default { marked: self.bundler.marks_external(Some(self.module.id)) })),
            _ => None,
        };
        if let Some(key) = key {
            self.bundler.jsx_tags.lock().unwrap().insert(key);
        }
        let (start, end) = (ast[node].span.start as usize, ast[node].span.end as usize);
        let text = &self.module.source[start..end];
        let own = ast[tag].span;
        if let Some(at) = text.rfind("</").filter(|_| !text.ends_with("/>")) {
            let from = start + at + 2;
            self.edits.push(Edit { start: from as u32, end: end as u32 - 1, pieces: vec![Piece::Range(own.start, own.end)], shorthand: None, transparent: false });
        }
    }

    /// An element or fragment as a call: `_jsx(tag, { props, children })` with the automatic
    /// runtime, `React.createElement(tag, props, ...children)` with the classic one.
    fn jsx_edit(&mut self, node: NodeId) {
        let ast = self.ast;
        let jsx = self.bundler.graph.jsx_of(self.module).clone();
        if jsx.preserve {
            return self.kept_jsx(node);
        }
        let (tag, attrs, children) = match ast[node].kind {
            NodeKind::JsxElement(data) => {
                let data = *ast.jsx(data);
                (Some(data.tag), data.attrs, data.children)
            }
            NodeKind::JsxFragment { children } => (None, List::default(), children),
            _ => return,
        };
        let text = |s: &str| Piece::Text(s.to_string());
        let mut tag_pieces: Vec<Piece> = match tag {
            Some(t) => match ast[t].kind {
                NodeKind::Str(a) => vec![Piece::Text(json_string(ast.atom(a)))],
                _ => {
                    let span = ast[t].span;
                    vec![Piece::Range(span.start, span.end)]
                }
            },
            None if jsx.automatic => self.jsx_runtime_pieces("Fragment"),
            None => self.dotted_pieces(&jsx.fragment),
        };
        let child_ids: Vec<NodeId> = ast.list(children).to_vec();
        let attr_ids: Vec<NodeId> = ast.list(attrs).to_vec();
        let mut pieces: Vec<Piece> = Vec::new();
        if jsx.automatic {
            // `key` is passed on its own; everything else, and the children, is `props`.
            let mut key: Option<Vec<Piece>> = None;
            let mut entries: Vec<Vec<Piece>> = Vec::new();
            let mut after_spread = false;
            for &a in &attr_ids {
                match ast[a].kind {
                    NodeKind::JsxAttr { name, value } => {
                        if ast.atom(name) == "key" && !after_spread && value.is_some() {
                            key = Some(self.attr_value(value));
                            continue;
                        }
                        entries.push(self.attr_pieces(name, value));
                    }
                    NodeKind::JsxSpreadAttr(expr) => {
                        after_spread = true;
                        let span = ast[expr].span;
                        entries.push(vec![Piece::Text("...".into()), Piece::Range(span.start, span.end)]);
                    }
                    _ => {}
                }
            }
            // `{...list}` as a child spreads into the children, so they are an array even when it is the only one (as TypeScript writes it).
            let spread_child = child_ids.iter().any(|&c| matches!(ast[c].kind, NodeKind::Spread(_)));
            let function = match child_ids.len() {
                _ if jsx.dev => "jsxDEV",
                0 | 1 if !spread_child => "jsx",
                _ => "jsxs",
            };
            match child_ids.len() {
                0 => {}
                1 if !spread_child => {
                    let mut entry = vec![text("children: ")];
                    entry.extend(self.child_pieces(child_ids[0]));
                    entries.push(entry);
                }
                _ => {
                    let mut entry = vec![text("children: [")];
                    for (i, &c) in child_ids.iter().enumerate() {
                        if i > 0 {
                            entry.push(text(", "));
                        }
                        entry.extend(self.child_pieces(c));
                    }
                    entry.push(text("]"));
                    entries.push(entry);
                }
            }
            pieces.extend(self.jsx_runtime_pieces(function));
            pieces.push(text("("));
            pieces.append(&mut tag_pieces);
            pieces.push(text(", "));
            if entries.is_empty() {
                pieces.push(text("{}"));
            } else {
                pieces.push(text("{ "));
                for (i, entry) in entries.into_iter().enumerate() {
                    if i > 0 {
                        pieces.push(text(", "));
                    }
                    pieces.extend(entry);
                }
                pieces.push(text(" }"));
            }
            if jsx.dev {
                // jsxDEV(type, props, key, isStaticChildren, { fileName, lineNumber, columnNumber }, this): where the element is written.
                let (line, column) = self.element_place(ast[node].span.start);
                pieces.push(text(", "));
                match key {
                    Some(key) => pieces.extend(key),
                    None => pieces.push(text("void 0")),
                }
                let file = json_string(&self.module.path.to_string_lossy());
                pieces.push(text(&format!(", {}, {{ fileName: {file}, lineNumber: {}, columnNumber: {} }}, this", child_ids.len() > 1 || spread_child, line + 1, column + 1)));
            } else if let Some(key) = key {
                pieces.push(text(", "));
                pieces.extend(key);
            }
            pieces.push(text(")"));
        } else {
            pieces.extend(self.dotted_pieces(&jsx.factory));
            pieces.push(text("("));
            pieces.append(&mut tag_pieces);
            pieces.push(text(", "));
            if attr_ids.is_empty() {
                pieces.push(text("null"));
            } else {
                pieces.push(text("{ "));
                for (i, &a) in attr_ids.iter().enumerate() {
                    if i > 0 {
                        pieces.push(text(", "));
                    }
                    match ast[a].kind {
                        NodeKind::JsxAttr { name, value } => {
                            pieces.extend(self.attr_pieces(name, value));
                        }
                        NodeKind::JsxSpreadAttr(expr) => {
                            let span = ast[expr].span;
                            pieces.push(text("..."));
                            pieces.push(Piece::Range(span.start, span.end));
                        }
                        _ => {}
                    }
                }
                pieces.push(text(" }"));
            }
            for &c in &child_ids {
                pieces.push(text(", "));
                pieces.extend(self.child_pieces(c));
            }
            pieces.push(text(")"));
        }
        self.push(node, pieces);
    }
}

// ---- decorators ---------------------------------------------------------------------------------

impl Scanner<'_, '_> {
    fn class_is_decorated(&self, class: NodeId) -> bool {
        let ast = self.ast;
        if !ast.decorators_of(class).is_empty() {
            return true;
        }
        let NodeKind::Class { members, .. } = ast[class].kind else { return false };
        ast.list(members).iter().any(|&m| {
            if !ast.decorators_of(m).is_empty() {
                return true;
            }
            match ast[m].kind {
                NodeKind::ClassMethod { value, .. } => match ast[value].kind {
                    NodeKind::Function { params, .. } => ast.list(params).iter().any(|&p| !ast.decorators_of(p).is_empty()),
                    _ => false,
                },
                _ => false,
            }
        })
    }

    /// Decorators are cut out of the class and applied after it, as TypeScript's
    /// `experimentalDecorators` does: member decorators first, then the class's own.
    /// `class_name` is what the class is called from behind it; `moved` says that the text of the class is not read where it stands.
    fn decorator_trailer(&mut self, class: NodeId, class_name: &Piece, moved: bool) -> Vec<Piece> {
        let ast = self.ast;
        let text = |s: &str| Piece::Text(s.to_string());
        self.bundler.helpers.decorate = true;
        let NodeKind::Class { members, .. } = ast[class].kind else { return Vec::new() };
        // Instance members are decorated before static ones, each in source order.
        let mut pieces: Vec<Piece> = Vec::new();
        let mut static_pieces: Vec<Piece> = Vec::new();
        let mut class_entries: Vec<Vec<Piece>> = Vec::new();
        for d in ast.decorators_of(class) {
            let span = ast[d.expr].span;
            class_entries.push(vec![Piece::Range(span.start, span.end)]);
        }
        // `__param(index, decorator)` for each decorated parameter, in parameter order.
        let params_of = |this: &Self, function: NodeId| -> Vec<Vec<Piece>> {
            let mut entries = Vec::new();
            if let NodeKind::Function { params, .. } = this.ast[function].kind {
                for (index, &p) in this.ast.list(params).iter().enumerate() {
                    for d in this.ast.decorators_of(p) {
                        let span = this.ast[d.expr].span;
                        entries.push(vec![Piece::Text(format!("__param({index}, ")), Piece::Range(span.start, span.end), Piece::Text(")".to_string())]);
                    }
                }
            }
            entries
        };
        // The decorators are cut from the class text wherever they stand inside it.
        let mut removals: Vec<crate::ast::Span> = ast.decorators_of(class).iter().map(|d| d.span).collect();
        for &m in ast.list(members) {
            let mut entries: Vec<Vec<Piece>> = Vec::new();
            for d in ast.decorators_of(m) {
                let span = ast[d.expr].span;
                entries.push(vec![Piece::Range(span.start, span.end)]);
                removals.push(d.span);
            }
            let (key_node, value, is_ctor) = match ast[m].kind {
                NodeKind::ClassMethod { key, value, kind } => (key, Some(value), kind == crate::ast::MethodKind::Constructor),
                NodeKind::ClassField { key, .. } => (key, None, false),
                _ => continue,
            };
            if let Some(function) = value {
                if let NodeKind::Function { params, .. } = ast[function].kind {
                    for &p in ast.list(params) {
                        for d in ast.decorators_of(p) {
                            removals.push(d.span);
                        }
                    }
                }
                let params = params_of(self, function);
                if is_ctor {
                    class_entries.extend(params);
                    continue;
                }
                entries.extend(params);
            }
            if entries.is_empty() {
                continue;
            }
            if self.bundler.graph.decorator_metadata {
                entries.extend(self.member_metadata(members, m));
            }
            let computed = ast[m].has(flags::COMPUTED);
            let key_text = match ast[key_node].kind {
                NodeKind::PropName(a) | NodeKind::Str(a) if !computed => json_string(ast.atom(a)),
                NodeKind::Num(n) if !computed => json_string(&number_text(n.get())),
                _ => {
                    self.bundler.errors.push(Diagnostic {
                        severity: crate::graph::Severity::Error,
                        message: "Decorators on computed or private members are not supported yet".to_string(),
                        file: Some(self.module.path.clone()),
                        pos: Some(ast[m].span.start),
                    });
                    continue;
                }
            };
            let is_static = ast[m].has(flags::STATIC);
            let descriptor = if matches!(ast[m].kind, NodeKind::ClassField { .. }) { "void 0" } else { "null" };
            let target = if is_static { &mut static_pieces } else { &mut pieces };
            target.push(text("\n__decorate(["));
            for (i, entry) in entries.into_iter().enumerate() {
                if i > 0 {
                    target.push(text(", "));
                }
                target.extend(entry);
            }
            target.push(text("], "));
            target.push(class_name.clone());
            target.push(text(&format!("{}, {key_text}, {descriptor});", if is_static { "" } else { ".prototype" })));
        }
        pieces.extend(static_pieces);
        if !class_entries.is_empty() && self.bundler.graph.decorator_metadata {
            // The constructor's parameter types, for a class that is decorated at all.
            let ctor = ast.list(members).iter().find_map(|&m| match ast[m].kind {
                NodeKind::ClassMethod { value, kind: crate::ast::MethodKind::Constructor, .. } => Some(value),
                _ => None,
            });
            if let Some(function) = ctor {
                let list = self.param_types_list(function);
                class_entries.push(self.metadata_entry("design:paramtypes", list));
            }
        }
        if !class_entries.is_empty() {
            pieces.push(text("\n"));
            pieces.push(class_name.clone());
            pieces.push(text(" = __decorate(["));
            for (i, entry) in class_entries.into_iter().enumerate() {
                if i > 0 {
                    pieces.push(text(", "));
                }
                pieces.extend(entry);
            }
            pieces.push(text("], "));
            pieces.push(class_name.clone());
            pieces.push(text(");"));
        }
        for span in removals {
            self.edits.push(Edit { start: span.start, end: span.end, pieces: Vec::new(), shorthand: None, transparent: moved });
        }
        // A decorator's expression may stand outside the class's own text, and still holds
        // TypeScript syntax of its own (`(config: Config) => ...`).
        let ranges: Vec<(u32, u32)> = pieces.iter().filter_map(|p| if let Piece::Range(a, b) = p { Some((*a, *b)) } else { None }).collect();
        for (from, to) in ranges {
            self.add_erasures(from, to);
        }
        pieces
    }
}

// ---- decorator metadata -----------------------------------------------------------------------

impl Scanner<'_, '_> {
    /// A name from a type annotation, as a reference in the output.
    fn reference_pieces(&mut self, node: NodeId) -> Vec<Piece> {
        let ast = self.ast;
        match ast[node].kind {
            NodeKind::Ident(a) => {
                let name = ast.atom(a).to_string();
                match self.semantic.symbol_of(node) {
                    Some(sym) if self.semantic.symbol(sym).scope == self.semantic.root_scope() && !self.in_wrapper => {
                        self.symbol_pieces(sym).unwrap_or_else(|| vec![Piece::Text(name)])
                    }
                    _ => vec![Piece::Text(name)],
                }
            }
            NodeKind::Member { object, prop } => {
                let mut pieces = self.reference_pieces(object);
                if let NodeKind::PropName(a) = ast[prop].kind {
                    pieces.push(Piece::Text(format!(".{}", ast.atom(a))));
                }
                pieces
            }
            _ => vec![Piece::Text("Object".to_string())],
        }
    }

    /// How a type is serialized: `String`, `Array`, or the class itself when it exists.
    fn type_meta_pieces(&mut self, meta: crate::ast::TypeMeta) -> Vec<Piece> {
        use crate::ast::TypeMeta;
        let text = |s: &str| vec![Piece::Text(s.to_string())];
        match meta {
            TypeMeta::Object => text("Object"),
            TypeMeta::Function => text("Function"),
            TypeMeta::Array => text("Array"),
            TypeMeta::String => text("String"),
            TypeMeta::Number => text("Number"),
            TypeMeta::Boolean => text("Boolean"),
            TypeMeta::Symbol => text("Symbol"),
            TypeMeta::BigInt => text("BigInt"),
            TypeMeta::Void => text("void 0"),
            TypeMeta::Ref(node) => {
                // The name may not exist at run time (an interface), then it is `Object`.
                let reference = self.reference_pieces(node);
                let mut pieces = text("typeof ");
                pieces.extend(reference.iter().cloned());
                pieces.push(Piece::Text(" === \"function\" ? ".to_string()));
                pieces.extend(reference);
                pieces.push(Piece::Text(" : Object".to_string()));
                pieces
            }
        }
    }

    fn metadata_entry(&mut self, key: &str, value: Vec<Piece>) -> Vec<Piece> {
        self.bundler.helpers.metadata = true;
        let mut pieces = vec![Piece::Text(format!("__metadata(\"{key}\", "))];
        pieces.extend(value);
        pieces.push(Piece::Text(")".to_string()));
        pieces
    }

    /// `[String, Foo, Object]` for the parameters of `function`.
    fn param_types_list(&mut self, function: NodeId) -> Vec<Piece> {
        let ast = self.ast;
        let NodeKind::Function { params, .. } = ast[function].kind else { return vec![Piece::Text("[]".to_string())] };
        let mut pieces = vec![Piece::Text("[".to_string())];
        for (i, &p) in ast.list(params).iter().enumerate() {
            if i > 0 {
                pieces.push(Piece::Text(", ".to_string()));
            }
            let target = match ast[p].kind {
                NodeKind::AssignPattern { target, .. } => target,
                NodeKind::Rest(target) => target,
                _ => p,
            };
            let meta = ast.type_meta_of(target).unwrap_or(crate::ast::TypeMeta::Object);
            pieces.extend(self.type_meta_pieces(meta));
        }
        pieces.push(Piece::Text("]".to_string()));
        pieces
    }

    /// The `design:*` entries TypeScript adds to a decorated member.
    fn member_metadata(&mut self, members: crate::ast::List, member: NodeId) -> Vec<Vec<Piece>> {
        use crate::ast::{MethodKind, TypeMeta};
        let ast = self.ast;
        let mut entries = Vec::new();
        match ast[member].kind {
            NodeKind::ClassField { .. } => {
                let meta = ast.type_meta_of(member).unwrap_or(TypeMeta::Object);
                let value = self.type_meta_pieces(meta);
                entries.push(self.metadata_entry("design:type", value));
            }
            NodeKind::ClassMethod { key, value: function, kind } => match kind {
                MethodKind::Method => {
                    entries.push(self.metadata_entry("design:type", vec![Piece::Text("Function".to_string())]));
                    let list = self.param_types_list(function);
                    entries.push(self.metadata_entry("design:paramtypes", list));
                    let returns = match ast.type_meta_of(function) {
                        Some(meta) => self.type_meta_pieces(meta),
                        // An async method without a return type returns a promise.
                        None if ast[function].has(flags::ASYNC) => {
                            let promise = Piece::Text("Promise".to_string());
                            vec![Piece::Text("typeof ".to_string()), promise.clone(), Piece::Text(" === \"function\" ? ".to_string()), promise, Piece::Text(" : Object".to_string())]
                        }
                        None => vec![Piece::Text("void 0".to_string())],
                    };
                    entries.push(self.metadata_entry("design:returntype", returns));
                }
                MethodKind::Get | MethodKind::Set => {
                    // A getter and a setter are one property: the setter's parameter gives its type.
                    let setter = if kind == MethodKind::Set {
                        Some(function)
                    } else {
                        let name = match ast[key].kind {
                            NodeKind::PropName(a) | NodeKind::Str(a) => Some(a),
                            _ => None,
                        };
                        ast.list(members).iter().find_map(|&other| match ast[other].kind {
                            NodeKind::ClassMethod { key: k2, value, kind: MethodKind::Set } if matches!(ast[k2].kind, NodeKind::PropName(a) | NodeKind::Str(a) if Some(a) == name) => Some(value),
                            _ => None,
                        })
                    };
                    let type_meta = match (kind, setter) {
                        (MethodKind::Get, _) => ast.type_meta_of(function),
                        (_, Some(f)) => match ast[f].kind {
                            NodeKind::Function { params, .. } => ast.list(params).first().and_then(|&p| {
                                let target = match ast[p].kind {
                                    NodeKind::AssignPattern { target, .. } => target,
                                    _ => p,
                                };
                                ast.type_meta_of(target)
                            }),
                            _ => None,
                        },
                        _ => None,
                    };
                    let value = self.type_meta_pieces(type_meta.unwrap_or(TypeMeta::Object));
                    entries.push(self.metadata_entry("design:type", value));
                    if let Some(f) = setter {
                        let list = self.param_types_list(f);
                        entries.push(self.metadata_entry("design:paramtypes", list));
                    }
                }
                MethodKind::Constructor => {}
            },
            _ => {}
        }
        entries
    }
}

#[cfg(test)]
mod file_url_tests {
    use super::file_url;
    use std::path::Path;

    #[test]
    fn a_path_is_a_file_url_on_unix_and_on_windows() {
        assert_eq!(file_url(Path::new("/a/b c.js")), "\"file:///a/b%20c.js\"");
        assert_eq!(file_url(Path::new(r"D:\a\b c.js")), "\"file:///D:/a/b%20c.js\"");
        assert_eq!(file_url(Path::new(r"\\?\D:\a\b.js")), "\"file:///D:/a/b.js\"");
    }
}


/// The text to cut out for each comment in `comments` (in order), from the whole line when the comment stands alone on it, from the white
/// space before it when it ends a line, and otherwise only the comment, with a space or a line break in its place when taking it out would
/// join two words or remove the line break a `return` or a `++` depends on.
type Cuts = Vec<(u32, u32, &'static str)>;

/// From this length on a watching build keeps the text `copy` made (see there).
const KEPT_TEXT_BYTES: u32 = 256 * 1024;
const KEPT_TEXTS: usize = 8;
/// The largest module (its source) whose written statements a watching build keeps; the long stretches of larger ones are kept by `copy`.
const KEPT_MODULE_BYTES: usize = 64 * 1024;

/// What each module's text leaves out or changes when it is written as it was read: its comments and, with `layout`, its indentation. The
/// lists are worked out on all cores and kept with the parsed module, so a rebuild makes them only for what changed.
fn written_cuts(graph: &Graph, layout: bool, target: crate::target::Target, written: &[bool]) -> Vec<std::sync::Arc<Cuts>> {
    // Where functions are written another way, so may be what follows their last statement.
    let whole = [crate::target::Feature::AsyncFunction, crate::target::Feature::Generator].into_iter().all(|f| target.supports(f));
    let made = |i: usize| {
        let module = &graph.modules[i];
        let Some(parsed) = module.parsed.as_ref().filter(|_| written[i]) else { return Default::default() };
        if !layout {
            return std::sync::Arc::new(comment_cuts(&module.source, &parsed.droppable));
        }
        parsed.written_cuts.get_or_init(|| std::sync::Arc::new(with_layout(&module.source, parsed, comment_cuts(&module.source, &parsed.droppable), whole))).clone()
    };
    let bytes = uncut_bytes(graph, layout, written);
    if crate::par::worth_it(graph.modules.len(), bytes) { crate::par::map_big_first(graph.modules.len(), |i| if written[i] { graph.modules[i].source.len() } else { 0 }, made) } else { (0..graph.modules.len()).map(made).collect() }
}

/// The source whose cuts are still to be worked out: all of it, except what a module has kept from an earlier build.
fn uncut_bytes(graph: &Graph, layout: bool, written: &[bool]) -> usize {
    graph.modules.iter().zip(written).filter(|(_, written)| **written).map(|(m, _)| m).filter(|m| m.parsed.as_ref().is_some_and(|p| !layout || p.written_cuts.get().is_none())).map(|m| m.source.len()).sum()
}

/// Adds to `cuts` what makes the indentation of `source` one tab for each level: each run of white space at the start of a line is
/// replaced by as many tabs as there are lines around it that are indented less. Lines that start inside a string are left as they are.
fn with_layout(source: &str, parsed: &crate::parser::Parsed, cuts: Cuts, whole: bool) -> Cuts {
    // Where the text is content: a line that starts inside one of these keeps its white space, and nothing in it is read as code.
    let mut spans: Vec<(u32, u32)> = parsed.ast.all().iter().filter(|n| matches!(n.kind, NodeKind::TemplateElement { .. } | NodeKind::Str(_) | NodeKind::JsxText(_) | NodeKind::Regex)).map(|n| (n.span.start, n.span.end)).collect();
    spans.sort_unstable();
    // `RATHKIT_LAYOUT=off` leaves the rest as it was read: what `tools/check-plain.mjs` compares with.
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *OFF.get_or_init(|| std::env::var_os("RATHKIT_LAYOUT").is_some_and(|v| v == "off")) {
        return indentation(source, &spans, cuts);
    }
    let joins = || {
        let (parens, groups) = side_by_side(source.len(), || redundant_parens(source, &parsed.ast), || Groups::of(source, &parsed.ast, whole));
        line_joins(source, &parsed.ast, &spans, &parsed.droppable, &parens, &groups)
    };
    let (joins, out) = side_by_side(source.len(), joins, || indentation(source, &spans, cuts));
    with_joins(out, joins)
}

/// From this length on the text of one module is worked through by several threads.
const LONG_MODULE: usize = 64 * 1024;
/// And from this many nodes on its syntax tree.
const MANY_NODES: usize = 32 * 1024;

/// What `a` and `b` return, made at the same time for a long text.
fn side_by_side<A: Send, B: Send>(bytes: usize, a: impl FnOnce() -> A + Send, b: impl FnOnce() -> B + Send) -> (A, B) {
    if bytes >= LONG_MODULE { crate::par::join(a, b) } else { (a(), b()) }
}

/// `cuts` (the comments) and the white space at the starts of lines, as `with_layout` has it.
fn indentation(source: &str, spans: &[(u32, u32)], cuts: Cuts) -> Cuts {
    const TABS: &str = "\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t";
    let bytes = source.as_bytes();
    let inside: Vec<(u32, u32)> = spans.iter().copied().filter(|&(start, end)| bytes.get(start as usize..end as usize).is_some_and(|t| t.contains(&b'\n'))).collect();
    let mut out = Cuts::with_capacity(cuts.len());
    let (mut comments, mut strings) = (cuts.into_iter().peekable(), 0);
    let mut widths: Vec<usize> = vec![0];
    let mut until = 0u32;
    let mut line = 0;
    while line < bytes.len() {
        let width = bytes[line..].iter().take_while(|&&b| b == b' ' || b == b'\t').count();
        let next = bytes[line..].iter().position(|&b| b == b'\n').map_or(bytes.len(), |n| line + n + 1);
        while inside.get(strings).is_some_and(|&(start, _)| (start as usize) < line) {
            until = until.max(inside[strings].1);
            strings += 1;
        }
        let continued = line >= 2 && (bytes[line - 2] == b'\\' || (bytes[line - 2] == b'\r' && line >= 3 && bytes[line - 3] == b'\\'));
        let content = (line > 0 && line <= until as usize) || continued;
        // A comment that is left out takes its own white space with it.
        while let Some(&cut) = comments.peek() {
            if cut.1 as usize > line {
                break;
            }
            out.push(cut);
            comments.next();
        }
        let taken = comments.peek().is_some_and(|c| (c.0 as usize) < line + width.max(1));
        if !content && !taken {
            let blank = bytes.get(line + width).is_none_or(|&b| b == b'\n' || b == b'\r');
            let level = if blank {
                0
            } else {
                while widths.last().is_some_and(|&w| width < w) {
                    widths.pop();
                }
                if widths.last().is_some_and(|&w| width > w) {
                    widths.push(width);
                }
                (widths.len() - 1).min(TABS.len())
            };
            let tabs = &TABS[..level];
            if &source[line..line + width] != tabs {
                out.push((line as u32, (line + width) as u32, tabs));
            }
        }
        line = next;
    }
    out.extend(comments);
    out
}

/// The joins in place of whatever was to be done to the text they cover (its comments and indentation go with them).
fn with_joins(cuts: Cuts, joins: Cuts) -> Cuts {
    if joins.is_empty() {
        return cuts;
    }
    let mut out = Cuts::with_capacity(cuts.len() + joins.len());
    let mut joins = joins.into_iter().peekable();
    let mut floor = 0;
    for cut in cuts {
        while let Some(&join) = joins.peek() {
            if join.0 > cut.0 {
                break;
            }
            out.push(join);
            floor = join.1;
            joins.next();
        }
        if cut.0 >= floor && joins.peek().is_none_or(|j| cut.1 <= j.0) {
            out.push(cut);
        }
    }
    out.extend(joins);
    out
}

/// The line breaks that mean nothing to the program and are left out: after a `(`, `[`, `,` or an operator that needs what follows,
/// and before a `)`, `]`, `.`, `?`, `:` or an operator that continues what came before. A break after a word (`return`, a name), next
/// to a comment that stays, or between the properties of an object is kept. Each entry that starts with a punctuator writes it again,
/// so that it is left alone when the punctuator was written some other way (`copy` sees that the entry starts before what it copies).
///
/// A long text is worked through in stretches, by several threads. Each begins with a statement of a list: nothing before it is joined to it, and
/// of what is open around it only a comma after its end asks (see `Joins::unsure`). Where they begin depends on the text alone.
fn line_joins(source: &str, ast: &crate::ast::Ast, spans: &[(u32, u32)], droppable: &[(u32, u32)], parens: &[u32], groups: &Groups) -> Cuts {
    let bytes = source.as_bytes();
    let mut starts = vec![0usize];
    if bytes.len() >= LONG_MODULE {
        const STRETCH: u32 = 32 * 1024;
        let all = ast.all();
        // The first statement of each list, and the first past each multiple of the length.
        let mut found = crate::par::gather(all.len(), MANY_NODES, |range| {
            let mut found = Vec::new();
            for node in &all[range] {
                let (NodeKind::Program(list) | NodeKind::Block(list)) = node.kind else { continue };
                let mut last = node.span.start / STRETCH;
                for &n in ast.list(list) {
                    let start = ast[n].span.start;
                    if start / STRETCH != last {
                        last = start / STRETCH;
                        found.push(start);
                    }
                }
            }
            found
        });
        found.sort_unstable();
        for start in found {
            if start as usize >= starts[starts.len() - 1] + STRETCH as usize / 2 {
                starts.push(start as usize);
            }
        }
    }
    let one = |k: usize| joins_in(bytes, starts[k], starts.get(k + 1).copied().unwrap_or(bytes.len()), spans, droppable, parens, groups);
    let made: Vec<Joins> = if starts.len() > 1 { crate::par::map(starts.len(), one) } else { vec![one(0)] };
    let mut all = Joins::default();
    for mut next in made {
        for (place, cut, at, closed) in std::mem::take(&mut next.unsure) {
            let around = all.open.len().checked_sub(closed + 1).map(|i| all.open[i]);
            if matches!(around, Some(b'(' | b'[')) {
                // (Each that went in before it has moved it by one.)
                let place = place + next.put_in;
                next.out.insert(place, cut);
                next.put_in += 1;
                next.depends.iter_mut().filter(|d| d.0 >= place).for_each(|d| d.0 += 1);
                if let Ok(i) = next.stays.binary_search(&at) {
                    next.stays.remove(i);
                }
            }
        }
        let before = all.out.len();
        all.depends.extend(next.depends.into_iter().map(|(n, group)| (n + before, group)));
        all.out.append(&mut next.out);
        all.stays.append(&mut next.stays);
        all.open.truncate(all.open.len().saturating_sub(next.closed));
        all.open.append(&mut next.open);
    }
    let Joins { mut out, depends, stays, .. } = all;
    let whole = |group: u32| {
        let (start, end) = groups.spans[group as usize];
        stays.get(stays.partition_point(|&at| at <= start)).is_none_or(|&at| at >= end)
    };
    let mut depends = depends.into_iter().peekable();
    let mut n = 0;
    out.retain(|_| {
        n += 1;
        depends.next_if(|d| d.0 == n - 1).is_none_or(|d| whole(d.1))
    });
    out
}

/// What `line_joins` finds in a stretch of the text.
#[derive(Default)]
struct Joins {
    out: Cuts,
    /// The joins that depend on their group being free of other line breaks (the number in `out`, the group), and where such other breaks are.
    depends: Vec<(usize, u32)>,
    stays: Vec<u32>,
    /// The brackets open at the end that were opened in the stretch, and how many it closed that were not.
    open: Vec<u8>,
    closed: usize,
    /// The breaks after a comma in a bracket opened before the stretch: where the join goes in `out`, the join, the token after it and how many
    /// such brackets were closed by then.
    unsure: Vec<(usize, (u32, u32, &'static str), u32, usize)>,
    put_in: usize,
}

/// The bytes a name or a number is made of.
const WORD: [bool; 256] = {
    let mut table = [false; 256];
    let mut b = 0;
    while b < 256 {
        table[b] = (b as u8).is_ascii_alphanumeric() || b == b'_' as usize || b == b'$' as usize || b >= 0x80;
        b += 1;
    }
    table
};

/// How long the punctuator at `i` is: the longest one that is there, so that `++` is not read as `+`.
fn operator_len(bytes: &[u8], i: usize) -> usize {
    let at = |n: usize| bytes.get(i + n).copied().unwrap_or(0);
    let (a, b) = (at(0), at(1));
    let or_assign = |len: usize| len + usize::from(at(len) == b'=');
    match a {
        b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b';' | b':' => 1,
        b'.' if b == b'.' && at(2) == b'.' => 3,
        b'=' if b == b'>' => 2,
        b'=' | b'!' if b == b'=' => or_assign(2),
        b'?' if b == b'.' => 2,
        b'>' if b == b'>' && at(2) == b'>' => or_assign(3),
        b'?' | b'<' | b'>' | b'*' | b'&' | b'|' if b == a => or_assign(2),
        b'+' | b'-' if b == a => 2,
        b'/' if matches!(b, b'/' | b'*') => 2,
        b'<' | b'>' | b'*' | b'&' | b'|' | b'+' | b'-' | b'/' | b'%' | b'^' => or_assign(1),
        _ => 1,
    }
}

/// Leaves out the white space from `from` to `to` and the parentheses in it, each in an entry of its own. One entry for both would be skipped
/// when something else that is left out (the part of a condition that does not run) ends or begins inside it, and the other parenthesis of the
/// pair would not be. What is `written` for the white space goes last, and the white space alone depends on the group.
fn apart(out: &mut Cuts, depends: &mut Vec<(usize, u32)>, from: usize, parens: &[u32], to: usize, written: &'static str, group: Option<u32>) {
    let (mut at, mut last) = (from, None);
    for p in parens.iter().map(|&p| p as usize).chain([to]) {
        if p > at {
            last = Some(out.len());
            depends.extend(group.map(|group| (out.len(), group)));
            out.push((at as u32, p as u32, ""));
        }
        if p < to {
            out.push((p as u32, p as u32 + 1, ""));
        }
        at = p + 1;
    }
    if let Some(last) = last {
        out[last].2 = written;
    }
}

fn joins_in(bytes: &[u8], from: usize, to: usize, spans: &[(u32, u32)], droppable: &[(u32, u32)], parens: &[u32], groups: &Groups) -> Joins {
    // What a line may end with when the next is joined to it, and what is written for it.
    const AFTER: [(&str, &str); 19] = [("(", "("), ("[", "["), (",", ", "), ("&&", "&& "), ("||", "|| "), ("??", "?? "), ("=", "= "), ("+=", "+= "), ("-=", "-= "), ("===", "=== "), ("!==", "!== "), ("==", "== "), ("!=", "!= "), ("+", "+ "), ("-", "- "), ("?", "? "), (":", ": "), ("=>", "=> "), ("||=", "||= ")];
    let Joins { mut out, mut depends, mut stays, mut open, mut closed, mut unsure, .. } = Joins::default();
    // The token before this one, whether it is a number, the first word of its line, and what of the line breaks and comments lies between.
    let (mut start, mut end, mut number) = (0usize, 0usize, false);
    let mut line_word: &[u8] = b"";
    let (mut broken, mut kept_comment) = (bytes[..from].iter().rev().take_while(|b| b.is_ascii_whitespace()).any(|&b| b == b'\n'), false);
    // The parentheses left out since that token, and whether a line break came before the first of them.
    let mut parens = parens[parens.partition_point(|&p| (p as usize) < from)..].iter().copied().peekable();
    let (mut left_out, mut broken_first) = (Vec::<u32>::new(), false);
    let mut spans = spans[spans.partition_point(|s| s.1 as usize <= from)..].iter().copied().peekable();
    let word = |b: u8| WORD[b as usize];
    // Parentheses that only close go with the white space before them: `(a\n)\nb` is `a\nb`.
    let closing = |left_out: &[u32]| !left_out.is_empty() && left_out.iter().all(|&p| bytes[p as usize] == b')');
    let mut i = from;
    while i < to {
        while spans.peek().is_some_and(|s| (s.1 as usize) <= i) {
            spans.next();
        }
        let span = spans.peek().filter(|s| s.0 as usize <= i).map(|s| s.1 as usize);
        let b = bytes[i];
        if span.is_none() {
            if b == b'\n' || b == b'\r' {
                broken = true;
                i += 1;
                continue;
            }
            if b == b' ' || b == b'\t' {
                i += 1;
                continue;
            }
            if b == b'/' && matches!(bytes.get(i + 1), Some(b'/' | b'*')) {
                let comment_end = if bytes[i + 1] == b'/' {
                    bytes[i..].iter().position(|&c| c == b'\n' || c == b'\r').map_or(bytes.len(), |n| i + n)
                } else {
                    bytes[i + 2..].windows(2).position(|w| w == b"*/").map_or(bytes.len(), |n| i + n + 4)
                };
                if droppable.binary_search_by_key(&(i as u32), |c| c.0).is_err() {
                    kept_comment = true;
                }
                broken |= bytes[i..comment_end].contains(&b'\n');
                i = comment_end;
                continue;
            }
        }
        while parens.peek().is_some_and(|&p| (p as usize) < i) {
            parens.next();
        }
        if parens.peek() == Some(&(i as u32)) {
            if left_out.is_empty() {
                broken_first = broken;
            }
            left_out.push(i as u32);
            i += 1;
            continue;
        }
        let next = if let Some(span_end) = span {
            span_end
        } else if b == b'\'' || b == b'"' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] != b && bytes[j] != b'\n' {
                j += if bytes[j] == b'\\' { 2 } else { 1 };
            }
            (j + 1).min(bytes.len())
        } else if word(b) {
            i + bytes[i..].iter().take_while(|&&c| word(c)).count()
        } else {
            i + operator_len(bytes, i)
        };
        let token = &bytes[i..next.max(i + 1).min(bytes.len())];
        if b == b'}' && end > start && bytes[start] == b';' && groups.ends.binary_search(&(start as u32)).is_ok() {
            out.push((start as u32, start as u32 + 1, ""));
        }
        let joins_before = out.len();
        if broken {
            if !kept_comment && end > 0 {
                let previous = &bytes[start..end];
                let mut group = groups.at(start as u32).or_else(|| groups.at(i as u32).filter(|_| previous == b"," && token == b"}"));
                let after = AFTER.iter().find(|a| a.0.as_bytes() == previous).filter(|a| match a.0 {
                    "," => matches!(open.last(), Some(b'(' | b'[')) || group.is_some(),
                    ":" => line_word != b"case" && line_word != b"default",
                    _ => true,
                });
                // The comma after the last one of a list goes as well, unless it stands for an empty place (`[a, ,]`).
                let last = previous == b"," && matches!(token, b")" | b"]" | b"}") && start > 0 && !matches!(bytes[start - 1], b',' | b'[' | b'/' | b' ' | b'\t' | b'\n' | b'\r');
                if last && after.is_some() && left_out.is_empty() {
                    out.push((start as u32, i as u32, if token == b"}" { " " } else { "" }));
                } else if let Some(&(token, written)) = after {
                    // (With a parenthesis in it, the entry is not one to be left alone: the other parenthesis goes as well.)
                    if left_out.is_empty() { out.push((start as u32, i as u32, written)) } else { out.push((end as u32, i as u32, &written[token.len()..])) }
                } else if !left_out.is_empty() && matches!(token, b"," | b";") {
                    out.push((end as u32, i as u32, ""));
                } else if !left_out.is_empty() && !broken_first && bytes[left_out[0] as usize] == b'(' {
                    out.push((end as u32, i as u32, " "));
                } else if matches!(token, b")" | b"]") {
                    out.push((end as u32, i as u32, ""));
                } else if (token == b"." && !number) || token == b"?." {
                    out.push((end as u32, i as u32, ""));
                } else if matches!(token, b"&&" | b"||" | b"??" | b"?" | b":") {
                    out.push((end as u32, i as u32, " "));
                } else if previous == b"{" && group.is_some() && left_out.is_empty() {
                    out.push((start as u32, i as u32, "{ "));
                } else if let Some(own) = groups.at(i as u32).filter(|_| token != b"{") {
                    group = Some(own);
                    out.push((end as u32, i as u32, " "));
                } else if groups.bodies.binary_search(left_out.first().unwrap_or(&(i as u32))).is_ok() {
                    out.push((end as u32, i as u32, " "));
                }
                if previous == b"," && out.len() == joins_before && left_out.is_empty() && open.is_empty() && closed > 0 {
                    let written = if !last { ", " } else if token == b"}" { " " } else { "" };
                    unsure.push((joins_before, (start as u32, i as u32, written), i as u32, closed));
                }
                let group = group.filter(|&g| g != ALWAYS);
                if out.len() > joins_before && !left_out.is_empty() {
                    let written = out.pop().map_or("", |join| join.2);
                    apart(&mut out, &mut depends, end, &left_out, i, written, group);
                } else if let Some(group) = group.filter(|_| out.len() > joins_before) {
                    depends.push((joins_before, group));
                }
            }
            if out.len() == joins_before {
                stays.push(i as u32);
            }
            line_word = if word(b) { token } else { b"" };
        } else if end == 0 && word(b) {
            line_word = token;
        }
        if out.len() == joins_before && closing(&left_out) && !kept_comment && end > 0 {
            apart(&mut out, &mut depends, end, &left_out, left_out[left_out.len() - 1] as usize + 1, "", None);
        } else if out.len() == joins_before {
            for (n, &p) in left_out.iter().enumerate() {
                // `return(a = b)`
                let space = n == 0 && p as usize == end && end > 0 && word(bytes[end - 1]) && word(b) && left_out.last().is_some_and(|&l| l as usize + 1 == i);
                out.push((p, p + 1, if space { " " } else { "" }));
            }
        }
        left_out.clear();
        if (span.is_some() || matches!(b, b'\'' | b'"')) && token.contains(&b'\n') {
            stays.push(i as u32);
        }
        match token {
            b"(" | b"[" | b"{" => open.push(token[0]),
            b")" | b"]" | b"}" => closed += usize::from(open.pop().is_none()),
            _ => {}
        }
        number = span.is_none() && b.is_ascii_digit();
        (start, end) = (i, next.min(bytes.len()));
        (broken, kept_comment) = (false, false);
        i = next.max(i + 1);
    }
    // Those after the last token: nothing followed that they could have been joined to.
    if closing(&left_out) && !kept_comment && end > 0 {
        apart(&mut out, &mut depends, end, &left_out, left_out[left_out.len() - 1] as usize + 1, "", None);
    } else {
        out.extend(left_out.iter().map(|&p| (p, p + 1, "")));
    }
    Joins { out, depends, stays, open, closed, unsure, put_in: 0 }
}

/// The group of a comma that is joined to what follows whatever else is in its group.
const ALWAYS: u32 = u32::MAX;

/// What is written on one line when nothing in it has to have a line of its own: the properties of an object and the variables of a
/// declaration. The parts of a sequence are, in any case, and so is what an `if` or a loop does without braces, which follows its head.
#[derive(Default)]
struct Groups {
    spans: Vec<(u32, u32)>,
    /// The commas and braces that belong to a group (its number in `spans`, or `ALWAYS`), in the order of the source.
    marks: Vec<(u32, u32)>,
    /// Where the bodies without braces begin.
    bodies: Vec<u32>,
    /// The semicolons after a `return` or `throw` that ends the body of a function on the same line: `{ return a; }`.
    ends: Vec<u32>,
}

impl Groups {
    fn at(&self, position: u32) -> Option<u32> {
        self.marks.binary_search_by_key(&position, |m| m.0).ok().map(|i| self.marks[i].1)
    }

    /// `whole`: functions are written as they are.
    fn of(source: &str, ast: &crate::ast::Ast, whole: bool) -> Groups {
        let bytes = source.as_bytes();
        let mut groups = Groups::default();
        // The comma before a part: between them are only white space and the part's own parentheses (or a comment: then the line break stays).
        let comma = |n: crate::ast::NodeId| {
            let before = bytes[..ast[n].span.start as usize].iter().rposition(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'('));
            before.filter(|&i| bytes[i] == b',').map(|i| i as u32)
        };
        /// A group, a comma or brace (of the last group, or joined always), or a body.
        enum Found {
            Group(u32, u32),
            Mark(u32),
            Always(u32),
            Body(u32),
            End(u32),
        }
        let found = crate::par::gather(ast.all().len(), MANY_NODES, |range| {
        let mut found = Vec::new();
        for node in &ast.all()[range] {
            let (list, braces) = match node.kind {
                NodeKind::Sequence(list) => {
                    found.extend(ast.list(list).iter().skip(1).filter_map(|&n| comma(n)).map(Found::Always));
                    continue;
                }
                NodeKind::If { cons: body, .. } | NodeKind::For { body, .. } | NodeKind::ForIn { body, .. } | NodeKind::ForOf { body, .. } | NodeKind::While { body, .. } => {
                    if !matches!(ast[body].kind, NodeKind::Block(_)) {
                        found.push(Found::Body(ast[body].span.start));
                    }
                    continue;
                }
                NodeKind::Function { body, .. } => {
                    if let (true, NodeKind::Block(list)) = (whole, ast[body].kind) {
                        let last = ast.list(list).last().filter(|&&n| matches!(ast[n].kind, NodeKind::Return(_) | NodeKind::Throw(_)));
                        let end = last.map(|&n| ast[n].span.end as usize).filter(|&end| bytes[end - 1] == b';');
                        found.extend(end.filter(|&end| bytes[end..].iter().find(|b| !matches!(b, b' ' | b'\t')) == Some(&b'}')).map(|end| Found::End(end as u32 - 1)));
                    }
                    continue;
                }
                NodeKind::Object(list) | NodeKind::ObjectPattern(list) => (list, true),
                NodeKind::VarDecl { decls, .. } => (decls, false),
                _ => continue,
            };
            let (start, end) = (node.span.start, node.span.end);
            if !bytes.get(start as usize..end as usize).is_some_and(|text| text.contains(&b'\n')) {
                continue;
            }
            found.push(Found::Group(start, end));
            found.extend(ast.list(list).iter().skip(1).filter_map(|&n| comma(n)).map(Found::Mark));
            if braces && bytes[start as usize] == b'{' && bytes[end as usize - 1] == b'}' {
                found.extend([Found::Mark(start), Found::Mark(end - 1)]);
            }
        }
        found
        });
        for one in found {
            match one {
                Found::Group(start, end) => groups.spans.push((start, end)),
                Found::Mark(at) => groups.marks.push((at, groups.spans.len() as u32 - 1)),
                Found::Always(at) => groups.marks.push((at, ALWAYS)),
                Found::Body(at) => groups.bodies.push(at),
                Found::End(at) => groups.ends.push(at),
            }
        }
        groups.marks.sort_unstable();
        groups.marks.dedup_by_key(|m| m.0);
        groups.bodies.sort_unstable();
        groups.ends.sort_unstable();
        groups
    }
}

/// The parentheses of `source` that change nothing: around an assignment or anything that binds tighter where such an expression may
/// stand without them (`(a = b), (c = d)`, `x = (a = b)`), and around any expression that is already in the ones of an
/// `if`, or that a `return` gives back. The parser says which expressions have parentheses of their own. Both of a pair are in the list, which is
/// in the order of the source.
fn redundant_parens(source: &str, ast: &crate::ast::Ast) -> Vec<u32> {
    use crate::ast::{BinOp, NodeId, flags};
    let bytes = source.as_bytes();
    // How loosely an expression binds: a sequence, an assignment (and what else has the same place), a `?:`, everything else.
    let level = |n: NodeId| match ast[n].kind {
        NodeKind::Sequence(_) => 0,
        NodeKind::Assign { .. } | NodeKind::Yield(_) => 1,
        NodeKind::Conditional { .. } => 2,
        _ => 3,
    };
    let out = crate::par::gather(ast.all().len(), MANY_NODES, |range| {
    let mut out = Vec::new();
    // `keep`: how many of the pairs around the expression belong to what it stands in (`if (..)`, `f(..)` with one argument).
    let mut at = |n: NodeId, least: u8, keep: usize| {
        let node = &ast[n];
        // (Around a function they ask the engine to compile it right away.)
        if !node.has(flags::PARENTHESIZED) || level(n) < least || matches!(node.kind, NodeKind::Function { .. }) {
            return;
        }
        let (start, end) = (node.span.start as usize, node.span.end as usize);
        let space = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r');
        let mut before = bytes[..start].iter().enumerate().rev().filter(|(_, b)| !space(b)).take_while(|(_, b)| **b == b'(').map(|(i, _)| i as u32);
        let mut after = bytes[end..].iter().enumerate().filter(|(_, b)| !space(b)).take_while(|(_, b)| **b == b')').map(|(i, _)| (end + i) as u32);
        let mut pairs = Vec::new();
        while let (Some(open), Some(close)) = (before.next(), after.next()) {
            pairs.push((open, close));
            if pairs.len() > 8 {
                return;
            }
        }
        if pairs.len() <= keep {
            return;
        }
        for &(open, close) in &pairs[..pairs.len() - keep] {
            out.push((open, close));
        }
    };
    // What may stand at the start of a statement: not what would be read as a declaration, a block or a directive there, nor what may be
    // written as one of its parts when the answer to a condition is known (`(true ? {} : a), b`).
    let starts_well = |n: NodeId| {
        let text = &source[ast[n].span.start as usize..];
        !matches!(ast[n].kind, NodeKind::Conditional { .. } | NodeKind::Binary { .. } | NodeKind::Unary { .. } | NodeKind::Str(_)) && !["{", "function", "class", "let", "async", "(", "["].iter().any(|w| text.starts_with(w))
    };
    for node in &ast.all()[range] {
        match node.kind {
            NodeKind::Sequence(list) => {
                for (i, &n) in ast.list(list).iter().enumerate() {
                    if i > 0 || starts_well(n) {
                        at(n, 1, 0);
                    }
                }
            }
            NodeKind::ExprStmt(n) if starts_well(n) => at(n, 0, 0),
            // (A name may be written as the object it stands for.)
            NodeKind::Function { body, .. } if node.has(flags::EXPR_BODY) && starts_well(body) && !matches!(ast[body].kind, NodeKind::Ident(_) | NodeKind::Member { .. }) => at(body, 1, 0),
            NodeKind::Binary { op, left, right } if !matches!(op, BinOp::In | BinOp::InstanceOf | BinOp::Exp) => {
                // What an `&&`, `||` or `??` leaves when the answer to its first part is known may need its parentheses.
                let inner = |n: NodeId| match ast[n].kind {
                    NodeKind::Binary { op, .. } if !matches!(op, BinOp::LogAnd | BinOp::LogOr | BinOp::Nullish) => op.precedence(),
                    _ => 0,
                };
                if inner(left) >= op.precedence() {
                    at(left, 3, 0);
                }
                // `a-(-b*c)` is not `a--b*c`.
                if inner(right) > op.precedence() && bytes[ast[right].span.start as usize].is_ascii_alphanumeric() {
                    at(right, 3, 0);
                }
            }
            NodeKind::Assign { value, .. } => at(value, 1, 0),
            NodeKind::VarDeclarator { init: Some(init), .. } => at(init, 1, 0),
            NodeKind::Property { value, .. } => at(value, 1, 0),
            NodeKind::Array(list) => ast.list(list).iter().for_each(|&n| at(n, 1, 0)),
            NodeKind::Call { args, .. } | NodeKind::New { args, .. } => {
                let args = ast.list(args);
                args.iter().for_each(|&n| at(n, 1, usize::from(args.len() == 1)));
            }
            NodeKind::Conditional { test, cons, alt } => {
                at(test, 3, 0);
                at(cons, 1, 0);
                at(alt, 1, 0);
            }
            NodeKind::If { test: n, .. } | NodeKind::While { test: n, .. } | NodeKind::DoWhile { test: n, .. } | NodeKind::Switch { disc: n, .. } => at(n, 0, 1),
            // A line break after `return` would end the statement. The one after its parenthesis is left out as well, unless a comment is there.
            NodeKind::Return(Some(n)) | NodeKind::Throw(n) => {
                let between = &source[node.span.start as usize..ast[n].span.start as usize];
                if !between.contains(['\u{2028}', '\u{2029}']) && !(between.contains('/') && between.contains(['\n', '\r'])) {
                    at(n, 0, 0);
                }
            }
            _ => {}
        }
    }
    out
    });
    if out.is_empty() {
        return Vec::new();
    }
    // An `in` in the head of a `for` needs the parentheses it has.
    let head = |n: &crate::ast::Node| if let NodeKind::For { init: Some(init), .. } = n.kind { Some((ast[init].span.start, ast[init].span.end)) } else { None };
    let mut heads: Vec<(u32, u32)> = crate::par::gather(ast.all().len(), MANY_NODES, |range| ast.all()[range].iter().filter_map(head).collect());
    heads.sort_unstable();
    // (The heads that begin before it, the nearest first: one inside another is in a function in that one.)
    let in_head = |open: u32| heads[..heads.partition_point(|h| h.0 <= open)].iter().rev().take(8).any(|h| open < h.1);
    let mut out: Vec<u32> = out.into_iter().filter(|&(open, _)| !in_head(open)).flat_map(|(open, close)| [open, close]).collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn comment_cuts(source: &str, comments: &[(u32, u32)]) -> Vec<(u32, u32, &'static str)> {
    let bytes = source.as_bytes();
    let mut out: Vec<(u32, u32, &'static str)> = Vec::with_capacity(comments.len());
    let mut floor = 0usize;
    for &(start, end) in comments {
        let (start, end) = (start as usize, end as usize);
        if start < floor {
            continue;
        }
        let mut from = start;
        while from > floor && matches!(bytes[from - 1], b' ' | b'\t') {
            from -= 1;
        }
        let mut to = end;
        while to < bytes.len() && matches!(bytes[to], b' ' | b'\t') {
            to += 1;
        }
        let line_start = from == 0 || bytes[from - 1] == b'\n';
        let line_end = to >= bytes.len() || matches!(bytes[to], b'\n' | b'\r');
        let breaks = bytes[start..end].contains(&b'\n') || bytes[start..end].contains(&b'\r');
        if line_start && line_end {
            // A line of its own: the line goes, with its break.
            if to < bytes.len() {
                to += if bytes[to] == b'\r' && bytes.get(to + 1) == Some(&b'\n') { 2 } else { 1 };
            }
            out.push((from as u32, to as u32, ""));
        } else if line_end {
            // After code on the same line: the break stays.
            out.push((from as u32, end as u32, ""));
        } else {
            // `from` and `to` already take in the spaces on either side of the comment.
            let space_before = from < start || from == 0 || bytes[from - 1].is_ascii_whitespace();
            let space_after = to > end || to >= bytes.len() || bytes[to].is_ascii_whitespace();
            if breaks {
                out.push((from as u32, to as u32, "\n"));
            } else if space_before && space_after {
                // White space on both sides: one of the two goes with the comment.
                out.push((start as u32, to as u32, ""));
            } else if space_before || space_after {
                out.push((start as u32, end as u32, ""));
            } else {
                out.push((start as u32, end as u32, " "));
            }
        }
        floor = out.last().map_or(floor, |c| c.1 as usize);
    }
    out
}
