//! Plugins: Rollup/Vite plugins, esbuild plugins and webpack loaders, run by a Node process.
//!
//! The plugins are JavaScript, so they run where JavaScript does: [`PluginHost`] starts Node
//! with `plugins/host.mjs` (embedded in this binary) and talks to it over a pipe, one JSON
//! message per line. The host turns every kind of plugin into Rollup's hooks; this side calls
//! the hooks at the right points of the build ([`crate::graph`] for `resolveId`, `load` and
//! `transform`, the driver for `renderChunk` and `generateBundle`).
//!
//! Without a config that lists plugins nothing here runs and Node is not needed.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

use crate::bundle::ChunkInfo;
use crate::graph::{Edge, Graph};
use crate::json::Json;
use crate::loader::quote;

const HOST: &str = concat!(include_str!("plugins/host.mjs"), "\n", include_str!("plugins/webpack.mjs"), "\n", include_str!("plugins/parcel.mjs"), "\n", include_str!("plugins/server.mjs"), "\n", include_str!("plugins/proxy.mjs"), "\n", include_str!("plugins/app.mjs"), "\n", include_str!("plugins/page.mjs"), "\n", include_str!("plugins/rsbuild.mjs"), "\n", include_str!("plugins/compiler.mjs"), "\n", include_str!("plugins/rslib.mjs"));

/// The JSX settings a Vite config names (`esbuild` or `oxc`); what it leaves out is `None`.
#[derive(Debug, Default, Clone)]
pub struct JsxSettings {
    pub automatic: Option<bool>,
    pub import_source: Option<String>,
    pub factory: Option<String>,
    pub fragment: Option<String>,
}

/// An answer of the host that is on its way.
struct Answer(Result<std::sync::mpsc::Receiver<Result<Json, String>>, String>);

impl Answer {
    fn wait(self) -> Result<Json, String> {
        self.0?.recv().map_err(|_| "the plugin host stopped".to_string())?
    }
}

/// What the host found out when it loaded the configuration.
#[derive(Debug, Default, Clone)]
pub struct HostInfo {
    pub plugins: Vec<String>,
    pub hooks: HashSet<String>,
    /// `define` entries from the config (and `DefinePlugin`), as `(key, expression)`.
    pub define: Vec<(String, String)>,
    /// `resolve.alias` entries from the config that are a name and an absolute path, as `(name, path)`.
    pub aliases: Vec<(String, String)>,
    /// Entry points the config names (Rollup's `input`).
    pub input: Vec<String>,
    /// The names of those entries, when the config of an environment names them.
    pub input_names: Vec<String>,
    /// The patterns that config has for file names: entries, other chunks, assets; and whether some are functions (`file_name`).
    pub names: [Option<String>; 3],
    /// Patterns of an Rsbuild config: chunks that an entry starts with, their style sheets, and those of chunks that are loaded later.
    pub more_names: [Option<String>; 3],
    /// What an Rsbuild config builds for: a browser, or Node.
    pub for_browser: bool,
    pub asks_names: bool,
    /// The config says how copied files are referred to (`asset_url`).
    pub builds_urls: bool,
    /// A chunk that is loaded later brings its style sheets with it: something other than this program makes the page.
    pub loads_sheets: bool,
    /// Files smaller than this are data URLs in what refers to them (Vite's `build.assetsInlineLimit`), and whether a function decides first (`inline_asset`).
    pub inline_limit: usize,
    pub asks_inline: bool,
    /// The config says what the classes of CSS modules are called (`class_names`).
    pub names_classes: bool,
    /// Names of a CSS module that are no identifiers are named exports too (webpack and Rspack).
    pub exports_every_name: bool,
    /// The options of a module federation plugin in the config, as JSON.
    pub federation: Option<Json>,
    /// `resolve.conditions` and `resolve.mainFields` the plugins ask for (Vite's `config` and `configEnvironment` hooks).
    pub conditions: Vec<String>,
    pub main_fields: Vec<String>,
    /// How a Vite config has JSX compiled.
    pub jsx: JsxSettings,
    /// webpack's `resolve.extensions` (`"..."` stands for the default list), `devtool` as a source map mode (`linked`, `inline`, `external`)
    /// and `output.publicPath`, when the config has them.
    pub extensions: Vec<String>,
    pub sourcemap: Option<String>,
    pub public_path: Option<String>,
    /// The cache groups of webpack's `optimization.splitChunks` the config lists (see `split_matches`).
    pub split_groups: Vec<crate::bundle::ChunkGroup>,
    /// The groups are those of a Vite config (`output.codeSplitting`), which take style sheets, copied files and modules that `import()` loads too.
    pub groups_take_all: bool,
    /// How the config of an environment has its output written: the format and the global name, all in one file, all the styles in one sheet.
    pub format: Option<String>,
    pub global_name: Option<String>,
    pub one_file: bool,
    /// A default export alone is the value itself (Rollup's `output.exports: 'auto'`).
    pub default_alone: bool,
    /// Nobody reads what the entries export (Vite's `preserveEntrySignatures: false`).
    pub unread_entries: bool,
    /// The globals that stand for external modules, as `(specifier, global)`.
    pub globals: Vec<(String, String)>,
    pub one_sheet: bool,
    pub css_minify: Option<bool>,
    /// What a Vite config says the output must run in: `build.target` when it has one, and the browsers of the style sheets, which Vite has a
    /// default for.
    pub target: Option<String>,
    pub css_target: Option<String>,
    /// The browsers are Vite's default.
    pub default_target: bool,
    /// `worker.rolldownOptions.output.entryFileNames`, and whether workers are minified: they are programs of a page, whatever is built.
    pub worker_names: Option<String>,
    pub worker_minify: Option<bool>,
    /// The names of the files that a worker loads with `import()` (`worker.format: 'es'`); without one, a worker is one file.
    pub worker_chunks: Option<String>,
    /// The host was started for style sheets alone (no config): only they are sent to it, not every script.
    pub style_only: bool,
    /// `server` of the config, for `rkp serve`.
    pub serve: ServerSettings,
    /// The build is for a server: `--ssr`, or an environment the config says is one.
    pub server: bool,
    /// `build.ssrEmitAssets` (or an environment's `build.emitAssets`): a server build writes its style sheets and copied files too.
    pub emit_assets: bool,
    /// The configuration has Rollup's plugin for CommonJS, which is left out: what `import x` of such a module means is as it says.
    pub marked_default: bool,
    /// The config has something to say about which packages a server build bundles (see `server_package`).
    package_rules: bool,
}

/// How a file of the output refers to a copied file.
pub enum AssetUrl {
    Text(String),
    /// An expression (`renderBuiltUrl` of a Vite config).
    Code(String),
    /// From the folder of the file that refers to it.
    Relative,
}

/// The bundler's own answer to `this.resolve`.
pub struct Found {
    pub id: String,
    pub external: bool,
    /// Whether the package of the file says that it does something when it is loaded (`sideEffects`).
    pub side_effects: bool,
    /// In a server build, for a request that names a package: whether the server can load it itself, and under what name.
    pub package: Option<(Loadable, String)>,
}

/// Whether what the output is run by finds a package by its name, from the project's folder, and reads it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Loadable {
    Installed,
    /// A package of the same repository, which is bundled unless the config says otherwise.
    Linked,
    No,
}

/// What a Vite config says about a package in a server build (`ssr.external`, `ssr.noExternal`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ServerPackage {
    /// Nothing: an installed package stays outside, a linked one is bundled.
    Default,
    External,
    Bundle,
    /// `ssr.external: true`: linked packages stay outside as well.
    Linked,
}

/// The command line settings plugins may look at.
#[derive(Debug, Default, Clone)]
pub struct CliInfo {
    pub entries: Vec<String>,
    pub outdir: Option<String>,
    pub outfile: Option<String>,
    pub format: String,
    pub minify: bool,
    pub sourcemap: bool,
    pub splitting: bool,
    pub external: Vec<String>,
    pub loaders: Vec<(String, String)>,
    pub platform_browser: bool,
    pub mode: String,
    /// The build is for a server (`--ssr`).
    pub ssr: bool,
    /// The environment of the config to build (`--environment`).
    pub environment: Option<String>,
    /// Every environment is built, as the plugins' `buildApp` hooks ask (`--app`), with these arguments of the command line.
    pub app: Option<Vec<String>>,
    /// Run the module federation plugin of a config (the Vite one) itself, instead of reading its options.
    pub real_federation_plugin: bool,
    /// The command is `serve` (Vite's `command`), not a build.
    pub serve: bool,
    /// What `--public-path` says (webpack loaders read it as `__webpack_public_path__`).
    pub public_path: String,
}

type ResolverFn = dyn Fn(&str, Option<&str>, &str) -> Option<Found> + Send + Sync;
/// Builds an entry on its own and returns the code: `(entry, global name)`. Child compilers of webpack plugins use it.
type ChildBuilder = dyn Fn(&str, &str) -> Result<(String, Vec<(String, Vec<u8>)>), String> + Send + Sync;
/// A module as JavaScript, with a source map: `(code, id)`. `None` when it is JavaScript already, or cannot be compiled on its own.
type CompilerFn = dyn Fn(&str, &str) -> Option<(String, String)> + Send + Sync;
type Pending = Mutex<Option<HashMap<String, Sender<Result<Json, String>>>>>;

struct Shared {
    pending: Pending,
    resolver: Mutex<Option<Arc<ResolverFn>>>,
    child_builder: Mutex<Option<Arc<ChildBuilder>>>,
    compiler: Mutex<Option<Arc<CompilerFn>>>,
    /// Where messages plugins send to the page (`server.ws.send`) go.
    page_sink: Mutex<Option<Arc<dyn Fn(&str) + Send + Sync>>>,
    stdin: Mutex<Box<dyn Write + Send>>,
}

/// The text the last build got for a module, with its number.
pub type Known = Option<(u64, Arc<String>)>;

fn load_question(id: &str, again: bool, known: &Known) -> String {
    let number = known.as_ref().map_or("null".to_string(), |(number, _)| number.to_string());
    format!("{{\"id\":{},\"again\":{again},\"known\":{number}}}", quote(id))
}

pub struct PluginHost {
    shared: Arc<Shared>,
    /// The Node process; none when the build is one of an app, whose process holds the plugins (see `connect`).
    child: Mutex<Option<Child>>,
    next: AtomicU64,
    /// Names no plugin has a filter for: an import of one is not asked about (see `resolve_ids`).
    unwanted: Mutex<HashSet<String>>,
    /// The `load` of modules that were asked for before their turn (see `load_ahead`), each with the text the program has of it.
    ahead: Mutex<HashMap<String, (Known, Answer)>>,
    pub info: HostInfo,
}

impl std::fmt::Debug for PluginHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginHost").field("plugins", &self.info.plugins).finish()
    }
}

/// A chunk group as the host describes it.
fn chunk_group(item: &Json) -> crate::bundle::ChunkGroup {
    let text = |k: &str| item.get(k).and_then(Json::as_str).map(str::to_string);
    let number = |k: &str| item.get(k).and_then(Json::as_f64).unwrap_or(0.0);
    crate::bundle::ChunkGroup {
        key: text("key").unwrap_or_default(),
        name: text("name"),
        chunks: match text("chunks").as_deref() {
            Some("initial") => crate::bundle::GroupChunks::Initial,
            Some("all") => crate::bundle::GroupChunks::All,
            _ => crate::bundle::GroupChunks::Async,
        },
        priority: number("priority") as i64,
        min_chunks: number("minChunks").max(1.0) as usize,
        min_size: number("minSize").max(0.0) as usize,
        enforce: item.get("enforce").and_then(Json::as_bool).unwrap_or(false),
    }
}

/// A plugin's answer to `resolveId`.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub id: String,
    pub external: bool,
    pub side_effects: Option<bool>,
}

/// A plugin's answer to `load`.
#[derive(Debug, Clone, Default)]
pub struct Loaded {
    /// The host's number of the text, when more builds follow.
    pub number: Option<u64>,
    pub code: Option<String>,
    pub bytes: Option<Vec<u8>>,
    pub map: Option<String>,
    pub module_type: Option<String>,
    pub resolve_dir: Option<String>,
    pub side_effects: Option<bool>,
    /// For a style sheet: the JavaScript the module stands for (its exports), instead of the usual.
    pub js_face: Option<String>,
}

/// What `transform` made of a module's text.
#[derive(Debug, Clone)]
pub struct Transformed {
    pub code: String,
    pub map: Option<String>,
    pub module_type: Option<String>,
}

/// A file of output as plugins see it.
#[derive(Debug, Clone)]
pub struct BundleFile {
    pub file_name: String,
    pub is_chunk: bool,
    pub name: Option<String>,
    pub is_entry: bool,
    /// The chunk's code or the asset's text; empty for binary assets.
    pub code: String,
    pub bytes: Option<Vec<u8>>,
    pub map: Option<String>,
    /// For a copied file: where it came from.
    pub original: Option<String>,
    /// For a chunk: what it is made of.
    pub info: Option<ChunkInfo>,
}

/// A chunk a plugin asked for with `this.emitFile({ type: 'chunk' })`.
#[derive(Debug, Clone)]
pub struct EmittedChunk {
    pub reference: String,
    /// The resolved id of the module the chunk starts from.
    pub id: String,
    /// The name of the chunk's file, decided when the plugin asked.
    pub file_name: String,
}

/// A chunk as Rollup's `OutputChunk` describes it (without the code).
fn chunk_json(file_name: &str, is_entry: bool, info: Option<&ChunkInfo>) -> String {
    let name = file_name.rsplit_once('.').map_or(file_name, |(s, _)| s);
    let Some(info) = info else {
        return format!("{{\"fileName\":{},\"name\":{},\"isEntry\":{is_entry},\"type\":\"chunk\",\"exports\":[],\"imports\":[],\"dynamicImports\":[],\"modules\":{{}}}}", quote(file_name), quote(name));
    };
    let modules: Vec<String> = info.modules.iter().filter(|(id, _)| !info.shaken_out.contains(id)).map(|(id, len)| format!("{}:{{\"renderedLength\":{len},\"originalLength\":{len},\"removedExports\":[],\"renderedExports\":[],\"code\":null}}", quote(id))).collect();
    let ids: Vec<String> = info.modules.iter().map(|(id, _)| id.clone()).collect();
    format!(
        "{{\"type\":\"chunk\",\"fileName\":{},\"name\":{},\"isEntry\":{},\"isDynamicEntry\":{},\"isImplicitEntry\":false,\"facadeModuleId\":{},\"exports\":{},\"imports\":{},\"dynamicImports\":{},\"importedBindings\":{{}},\"referencedFiles\":[],\"implicitlyLoadedBefore\":[],\"modules\":{{{}}},\"moduleIds\":{},\"viteMetadata\":{{\"importedCss\":{},\"importedAssets\":{}}},\"preliminaryFileName\":{}}}",
        quote(file_name),
        quote(&info.name),
        info.is_entry,
        info.is_dynamic_entry,
        opt_str(info.facade_module.as_deref()),
        string_list(&info.exports),
        string_list(&info.imports),
        string_list(&info.dynamic_imports),
        modules.join(","),
        string_list(&ids),
        string_list(info.css.as_slice()),
        string_list(&info.assets),
        quote(file_name)
    )
}

fn opt_str(value: Option<&str>) -> String {
    value.map_or("null".to_string(), quote)
}

/// A module id that is a style sheet, in CSS or in a language that compiles to it (`Card.vue?vue&type=style&lang.scss` too).
fn is_style_id(id: &str) -> bool {
    const STYLE: &[&str] = &["css", "scss", "sass", "less", "styl", "stylus", "pcss", "postcss"];
    let (file, query) = id.split_once('?').unwrap_or((id, ""));
    let ext = |name: &str| name.rsplit_once('.').is_some_and(|(_, e)| STYLE.contains(&e.to_ascii_lowercase().as_str()));
    ext(file) || query.rsplit_once("lang.").is_some_and(|(_, e)| STYLE.contains(&e.to_ascii_lowercase().as_str()))
}

/// Whether a project with no config file still needs the plugin host: it has a PostCSS configuration, or a Sass, Less or Stylus
/// compiler installed, so style sheets are compiled and processed as they are in Vite.
pub fn needs_style_host(root: &Path) -> bool {
    const POSTCSS: &[&str] = &[
        "postcss.config.js", "postcss.config.cjs", "postcss.config.mjs", "postcss.config.ts", "postcss.config.cts", "postcss.config.mts", ".postcssrc", ".postcssrc.json",
        ".postcssrc.js", ".postcssrc.cjs", ".postcssrc.mjs", ".postcssrc.ts", ".postcssrc.cts", ".postcssrc.mts",
    ];
    if POSTCSS.iter().any(|f| crate::reads::is_file(&root.join(f))) {
        return true;
    }
    if let Ok(text) = crate::reads::read_to_string(&root.join("package.json")) {
        if text.contains("\"postcss\"") && Json::parse(&text).is_ok_and(|j| matches!(j.get("postcss"), Some(Json::Object(_)))) {
            return true;
        }
    }
    let mut dir = Some(root);
    while let Some(d) = dir {
        if ["sass", "sass-embedded", "less", "stylus"].iter().any(|n| crate::reads::is_dir(&d.join("node_modules").join(n))) {
            return true;
        }
        dir = d.parent();
    }
    false
}

fn string_list(values: &[String]) -> String {
    format!("[{}]", values.iter().map(|s| quote(s)).collect::<Vec<_>>().join(","))
}

/// The program that runs plugins, for `rkp(options)` of the npm package, which runs it in the process of its caller.
pub fn host_source() -> &'static str {
    HOST
}

/// The functions of another tool, a file beside that one (`--plugin-host esbuild`).
pub fn functions_source(tool: &str) -> Option<&'static str> {
    match tool {
        "esbuild" => Some(include_str!("plugins/esbuild.mjs")),
        "vite" => Some(include_str!("plugins/vite.mjs")),
        "rollup" => Some(include_str!("plugins/rollup.mjs")),
        "text" => Some(include_str!("plugins/text.mjs")),
        "instance" => Some(include_str!("plugins/instance.mjs")),
        "bun" => Some(include_str!("plugins/bun.mjs")),
        "parcel-core" => Some(include_str!("plugins/parcel-core.mjs")),
        "parcel-server" => Some(include_str!("plugins/parcel-server.mjs")),
        "https" => Some(include_str!("serve/https.mjs")),
        "ncc" => Some(include_str!("plugins/ncc.mjs")),
        "farm" => Some(include_str!("plugins/farm.mjs")),
        _ => None,
    }
}

/// `rkp exec COMMAND ARGS`: runs a command of the project (`astro build`) with Vite's `createBuilder` and `build` answered by this program.
/// The command is one of `node_modules/.bin`, or a file for Node.
///
/// `interrupted` starts to listen for a signal to stop, which the command is told of.
pub fn exec(command: &str, args: &[String], interrupted: impl FnOnce() -> &'static std::sync::atomic::AtomicBool) -> Result<i32, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    // (On Windows a package manager writes a script for each shell, and the one without an extension is not for this.)
    let file_name = if cfg!(windows) { format!("{command}.cmd") } else { command.to_string() };
    let bin = cwd.ancestors().map(|d| d.join("node_modules").join(".bin").join(&file_name)).find(|file| file.exists());
    let dir = std::env::temp_dir().join(format!("rathkit-exec-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos())));
    {
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
        for (name, text) in [("host.mjs", HOST), ("farm.mjs", include_str!("plugins/farm.mjs")), ("exec.mjs", include_str!("plugins/exec.mjs")), ("runner.mjs", include_str!("plugins/runner.mjs")), ("rollup.mjs", include_str!("plugins/rollup.mjs")), ("angular.mjs", include_str!("plugins/angular.mjs")), ("esbuild.mjs", include_str!("plugins/esbuild.mjs")), ("vite.mjs", include_str!("plugins/vite.mjs")), ("instance.mjs", include_str!("plugins/instance.mjs")), ("ncc.mjs", include_str!("plugins/ncc.mjs")), ("parcel-core.mjs", include_str!("plugins/parcel-core.mjs")), ("parcel-server.mjs", include_str!("plugins/parcel-server.mjs"))] {
            std::fs::write(dir.join(name), text).map_err(|e| format!("cannot write {name} to {}: {e}", dir.display()))?;
        }
    }
    let preload = format!("--import={}", file_url(&dir.join("exec.mjs")));
    let options = std::env::var("NODE_OPTIONS").ok().filter(|o| !o.is_empty()).map_or(preload.clone(), |o| format!("{o} {preload}"));
    let mut child = match &bin {
        Some(file) => Command::new(file),
        None if cwd.join(command).is_file() => {
            let mut node = Command::new(std::env::var_os("RATHKIT_NODE").unwrap_or_else(|| "node".into()));
            node.arg(cwd.join(command));
            node
        }
        None => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!("there is no {command} in node_modules/.bin, and no such file"));
        }
    };
    #[cfg(windows)]
    let together = job::Together::new();
    let status = child.args(args).env("NODE_OPTIONS", options).env("RATHKIT_EXE", std::env::current_exe().unwrap_or_default()).env("RATHKIT_VERSION", env!("CARGO_PKG_VERSION")).spawn().and_then(|mut running| {
        let stop = interrupted();
        let id = running.id();
        // (It is over when the command is: the thread ends with this program.)
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            end_program(id);
        });
        running.wait()
    });
    #[cfg(windows)]
    together.release();
    let _ = std::fs::remove_dir_all(&dir);
    status.map(|s| s.code().unwrap_or(1)).map_err(|e| format!("cannot run {command}: {e}"))
}

/// On Windows, ending a program leaves those it started running. `rkp exec` and its command are one job, which the system ends when this program is
/// ended from outside; what the command leaves running when it is over by itself (a browser it opened) stays.
#[cfg(windows)]
mod job {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(job: *mut c_void, class: i32, information: *const c_void, size: u32) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
        fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
    }

    /// Ctrl-C and Ctrl-Break reach the command too: this program waits for it to end. (Programs that are started do not inherit a handler.)
    unsafe extern "system" fn wait_for_command(event: u32) -> i32 {
        i32::from(event <= 1)
    }

    pub struct Together(*mut c_void);

    impl Together {
        /// Puts this program in a job, before it starts the command: what it starts is in the job from its first moment.
        pub fn new() -> Together {
            // SAFETY: calls of the system's, with a job that was just made. The handle stays open until this program ends, which is what ends the job.
            unsafe {
                SetConsoleCtrlHandler(Some(wait_for_command), 1);
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                let together = Together(job);
                if !job.is_null() && together.end_with_this(true) {
                    AssignProcessToJobObject(job, GetCurrentProcess());
                }
                together
            }
        }

        /// The command is over: nothing ends with this program any more.
        pub fn release(&self) {
            if !self.0.is_null() {
                self.end_with_this(false);
            }
        }

        fn end_with_this(&self, yes: bool) -> bool {
            // JOBOBJECT_EXTENDED_LIMIT_INFORMATION (class 9), 144 bytes: the flags are at byte 16, and 0x2000 is JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE.
            #[cfg(target_pointer_width = "64")]
            {
                let mut limits = [0u64; 18];
                limits[2] = if yes { 0x2000 } else { 0 };
                // SAFETY: the system reads as many bytes as are said, of an array of that size.
                unsafe { SetInformationJobObject(self.0, 9, limits.as_ptr().cast(), 144) != 0 }
            }
            #[cfg(not(target_pointer_width = "64"))]
            {
                let _ = yes;
                false
            }
        }
    }
}

/// Asks a program to end. (One in a terminal was told by the terminal; it hears it a second time.)
fn end_program(id: u32) {
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn kill(pid: i32, signum: i32) -> i32;
        }
        // SAFETY: a call of the system's, with the id of a program that this one started and has not waited for yet.
        unsafe { kill(id as i32, 15) };
    }
    #[cfg(not(unix))]
    let _ = id;
}

/// A path as a `file:` address without what an option of Node's cannot hold.
fn file_url(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut url = String::from(if text.starts_with('/') { "file://" } else { "file:///" });
    for b in text.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'_' | b'.' | b'~' => url.push(b as char),
            _ => url.push_str(&format!("%{b:02X}")),
        }
    }
    url
}

impl PluginHost {
    /// Starts the host and loads `config` (relative to `root`). Fails with a message that says what
    /// to fix: Node missing, a config that does not load.
    pub fn start(root: &Path, config: Option<&str>, cli: &CliInfo) -> Result<Arc<PluginHost>, String> {
        if let Some((stdin, stdout)) = connect()? {
            return PluginHost::talk(root, config, cli, None, stdin, stdout, None);
        }
        // The host is too long for a command line argument, so it goes in a file: in a private folder, created
        // new, so another user of the machine cannot swap it for theirs or point it somewhere with a link.
        let host_dir = std::env::temp_dir().join(format!("rathkit-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos())));
        let host_file = host_dir.join("host.mjs");
        {
            let mut dir = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
            dir.create(&host_dir).map_err(|e| format!("cannot make {}: {e}", host_dir.display()))?;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = options.open(&host_file).map_err(|e| format!("cannot write the plugin host to {}: {e}", host_file.display()))?;
            file.write_all(HOST.as_bytes()).map_err(|e| format!("cannot write the plugin host to {}: {e}", host_file.display()))?;
        }
        let child = Command::new(std::env::var_os("RATHKIT_NODE").unwrap_or_else(|| "node".into()))
            .arg("--no-warnings")
            .arg(&host_file)
            .current_dir(root)
            .env("RATHKIT_PUBLIC_PATH", &cli.public_path)
            .envs(cli.app.is_some().then_some(("RATHKIT_APP", "1")))
            .envs(cli.real_federation_plugin.then_some(("RATHKIT_REAL_FEDERATION_PLUGIN", "1")))
            // `this.parse` in plugins runs this same program (`--estree`).
            .env("RATHKIT_EXE", std::env::current_exe().unwrap_or_default())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("plugins need Node.js, which could not be started ({e}); install Node or set RATHKIT_NODE"));
        // Node has read the file by the time it answers; it is not needed after that.
        let mut child = child?;
        let stdin = child.stdin.take().ok_or("no stdin for the plugin host")?;
        let stdout = child.stdout.take().ok_or("no stdout for the plugin host")?;
        PluginHost::talk(root, config, cli, Some(child), Box::new(stdin), Box::new(stdout), Some((host_file, host_dir)))
    }

    /// Starts the talk with a host over its input and output, and has it read the config. `written`: the file (and its folder) the host was
    /// started from, which goes once it has been read.
    fn talk(root: &Path, config: Option<&str>, cli: &CliInfo, child: Option<Child>, stdin: Box<dyn Write + Send>, stdout: Box<dyn Read + Send>, written: Option<(PathBuf, PathBuf)>) -> Result<Arc<PluginHost>, String> {
        let shared = Arc::new(Shared { pending: Mutex::new(Some(HashMap::new())), resolver: Mutex::new(None), child_builder: Mutex::new(None), compiler: Mutex::new(None), page_sink: Mutex::new(None), stdin: Mutex::new(stdin) });
        let (ready_tx, ready_rx) = channel::<()>();
        let reader_shared = shared.clone();
        std::thread::spawn(move || {
            let mut ready = Some(ready_tx);
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let Ok(message) = Json::parse(&line) else { continue };
                if message.get("ready").is_some() {
                    if let Some(tx) = ready.take() {
                        let _ = tx.send(());
                    }
                } else if message.get("event").and_then(Json::as_str) == Some("ws") {
                    let sink = reader_shared.page_sink.lock().expect("sink").clone();
                    if let (Some(sink), Some(payload)) = (sink, message.get("payload").and_then(Json::as_str)) {
                        sink(payload);
                    }
                } else if let Some(level) = message.get("log").and_then(Json::as_str) {
                    let text = message.get("message").and_then(Json::as_str).unwrap_or("");
                    match level {
                        "debug" => {}
                        "error" => eprintln!("error: {text}"),
                        _ => eprintln!("warning: {text}"),
                    }
                } else if let Some(method) = message.get("method").and_then(Json::as_str) {
                    let id = message.get("id").and_then(Json::as_str).unwrap_or("").to_string();
                    if method == "bundleEntry" || method == "compile" {
                        // A whole build, which asks the host for load and transform (it must not hold up this thread), or a module that takes a while.
                        let method = method.to_string();
                        let shared = reader_shared.clone();
                        let params = message.get("params").cloned();
                        std::thread::spawn(move || {
                            let reply = answer(&shared, &method, params.as_ref());
                            reply_to_host(&shared, &id, reply);
                        });
                    } else {
                        let reply = answer(&reader_shared, method, message.get("params"));
                        reply_to_host(&reader_shared, &id, reply);
                    }
                } else if let Some(id) = message.get("id").and_then(Json::as_str) {
                    let slot = reader_shared.pending.lock().expect("pending").as_mut().and_then(|waiting| waiting.remove(id));
                    if let Some(tx) = slot {
                        let outcome = match message.get("error") {
                            Some(error) => Err(describe_error(error)),
                            None => Ok(message.get("result").cloned().unwrap_or(Json::Null)),
                        };
                        let _ = tx.send(outcome);
                    }
                }
            }
            // The host is gone: nobody is going to answer, and what is asked from now on fails at once.
            for (_, tx) in reader_shared.pending.lock().expect("pending").take().into_iter().flatten() {
                let _ = tx.send(Err("the plugin host stopped".to_string()));
            }
        });
        let ready = ready_rx.recv_timeout(std::time::Duration::from_secs(30)).map_err(|_| "the plugin host did not start".to_string());
        if let Some((file, dir)) = written {
            let _ = std::fs::remove_file(&file);
            let _ = std::fs::remove_dir(&dir);
        }
        ready?;
        let mut host = PluginHost { shared, child: Mutex::new(child), next: AtomicU64::new(1), unwanted: Mutex::default(), ahead: Mutex::default(), info: HostInfo::default() };
        let params = format!(
            "{{\"root\":{},\"config\":{},\"cli\":{{\"entries\":{},\"outdir\":{},\"outfile\":{},\"format\":{},\"minify\":{},\"sourcemap\":{},\"splitting\":{},\"external\":{},\"loaders\":[{}],\"platformBrowser\":{},\"mode\":{},\"ssr\":{},\"environment\":{},\"app\":{},\"args\":{},\"serve\":{}}}}}",
            quote(&root.to_string_lossy()),
            opt_str(config),
            string_list(&cli.entries),
            opt_str(cli.outdir.as_deref()),
            opt_str(cli.outfile.as_deref()),
            quote(&cli.format),
            cli.minify,
            cli.sourcemap,
            cli.splitting,
            string_list(&cli.external),
            cli.loaders.iter().map(|(a, b)| format!("[{},{}]", quote(a), quote(b))).collect::<Vec<_>>().join(","),
            cli.platform_browser,
            quote(if cli.mode.is_empty() { "production" } else { &cli.mode }),
            cli.ssr,
            opt_str(cli.environment.as_deref()),
            cli.app.is_some(),
            string_list(cli.app.as_deref().unwrap_or_default()),
            cli.serve,
        );
        let result = host.call("init", &params)?;
        let strings = |key: &str| -> Vec<String> { result.get(key).and_then(Json::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default() };
        host.info.plugins = strings("plugins");
        host.info.input = strings("input");
        host.info.input_names = strings("inputNames");
        if let Some(names) = result.get("names") {
            host.info.names = ["entry", "chunk", "asset"].map(|kind| names.get(kind).and_then(Json::as_str).map(str::to_string));
            host.info.more_names = ["first", "css", "cssChunk"].map(|kind| names.get(kind).and_then(Json::as_str).map(str::to_string));
            host.info.asks_names = names.get("asks").and_then(Json::as_bool).unwrap_or(false);
        }
        let flag = |key: &str| result.get(key).and_then(Json::as_bool).unwrap_or(false);
        host.info.marked_default = flag("markedDefault");
        (host.info.server, host.info.emit_assets, host.info.package_rules) = (flag("server"), flag("emitAssets"), flag("packageRules"));
        host.info.builds_urls = flag("buildsUrls");
        host.info.for_browser = flag("forBrowser");
        host.info.loads_sheets = flag("loadsSheets");
        host.info.asks_inline = flag("asksInline");
        host.info.names_classes = flag("namesClasses");
        host.info.exports_every_name = flag("exportsEveryName");
        host.info.inline_limit = result.get("inlineLimit").and_then(Json::as_f64).map_or(0, |n| n.max(0.0) as usize);
        host.info.conditions = strings("conditions");
        host.info.main_fields = strings("mainFields");
        if let Some(jsx) = result.get("jsx") {
            let text = |key: &str| jsx.get(key).and_then(Json::as_str).map(str::to_string);
            host.info.jsx = JsxSettings { automatic: text("mode").map(|m| m == "automatic"), import_source: text("importSource"), factory: text("factory"), fragment: text("fragment") };
        }
        host.info.extensions = strings("extensions");
        if let Some(targets) = result.get("targets") {
            let text = |key: &str| targets.get(key).and_then(Json::as_str).map(str::to_string);
            (host.info.target, host.info.css_target) = (text("js"), text("css"));
            host.info.default_target = targets.get("byDefault").and_then(Json::as_bool).unwrap_or(false);
        }
        host.info.sourcemap = result.get("sourcemap").and_then(Json::as_str).map(str::to_string);
        host.info.public_path = result.get("publicPath").and_then(Json::as_str).map(str::to_string);
        if let Some(list) = result.get("splitGroups").and_then(Json::as_array) {
            host.info.split_groups = list.iter().map(chunk_group).collect();
            host.info.groups_take_all = result.get("groupsTakeAll").and_then(Json::as_bool).unwrap_or(false);
        }
        if let Some(output) = result.get("output") {
            let text = |key: &str| output.get(key).and_then(Json::as_str).map(str::to_string);
            let is = |key: &str| output.get(key).and_then(Json::as_bool).unwrap_or(false);
            (host.info.format, host.info.global_name) = (text("format"), text("name"));
            if let Some(Json::Object(globals)) = output.get("globals") {
                host.info.globals = globals.iter().filter_map(|(spec, name)| Some((spec.clone(), name.as_str()?.to_string()))).collect();
            }
            (host.info.one_file, host.info.one_sheet) = (is("oneFile"), is("oneSheet"));
            host.info.default_alone = is("defaultAlone");
            host.info.unread_entries = is("unreadEntries");
            host.info.css_minify = output.get("cssMinify").and_then(Json::as_bool);
            host.info.worker_names = text("workerNames");
            host.info.worker_chunks = text("workerChunks");
            host.info.worker_minify = output.get("workerMinify").and_then(Json::as_bool);
        }
        host.info.style_only = result.get("styleOnly").and_then(Json::as_bool).unwrap_or(false);
        if let Some(serve) = result.get("serve") {
            host.info.serve = ServerSettings::of(serve);
        }
        host.info.federation = result.get("federation").filter(|f| !matches!(f, Json::Null)).cloned();
        if let Some(Json::Object(hooks)) = result.get("hooks") {
            host.info.hooks = hooks.iter().filter(|(_, v)| v.as_bool() == Some(true)).map(|(k, _)| k.clone()).collect();
        }
        if let Some(aliases) = result.get("aliases").and_then(Json::as_array) {
            for pair in aliases {
                if let Some([name, target]) = pair.as_array() {
                    if let (Some(name), Some(target)) = (name.as_str(), target.as_str()) {
                        host.info.aliases.push((name.to_string(), target.to_string()));
                    }
                }
            }
        }
        if let Some(defines) = result.get("define").and_then(Json::as_array) {
            for pair in defines {
                if let Some([k, v]) = pair.as_array() {
                    if let (Some(k), Some(v)) = (k.as_str(), v.as_str()) {
                        host.info.define.push((k.to_string(), v.to_string()));
                    }
                }
            }
        }
        Ok(Arc::new(host))
    }

    /// Where `server.ws.send` messages from plugins go (the dev server's pages).
    pub fn set_page_sink(&self, sink: Option<Arc<dyn Fn(&str) + Send + Sync>>) {
        *self.shared.page_sink.lock().expect("sink") = sink;
    }

    /// `configureServer` for the plugins: whether any added a middleware, and what `server.proxy` of the config passes on.
    pub fn configure_server(&self, port: u16, host: &str) -> Result<(bool, Option<ProxyRules>), String> {
        let result = self.call("configureServer", &format!("{{\"port\":{port},\"host\":{}}}", quote(host)))?;
        let proxy = result.get("proxy").and_then(|p| {
            Some(ProxyRules {
                port: p.get("port")?.as_f64()? as u16,
                token: p.get("token")?.as_str()?.to_string(),
                prefixes: p.get("prefixes")?.as_array()?.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
                ask: p.get("ask").and_then(Json::as_bool).unwrap_or(false),
            })
        });
        Ok((result.get("middlewares").and_then(Json::as_bool).unwrap_or(false), proxy))
    }

    /// What a rule of `server.proxy` that is a pattern or has `bypass` says about a request.
    pub fn proxy_decision(&self, method: &str, url: &str, headers: &[(String, String)], body: &[u8]) -> Result<ProxyDecision, String> {
        let list: Vec<String> = headers.iter().map(|(k, v)| format!("{}:{}", quote(k), quote(v))).collect();
        let result = self.call("proxyDecision", &format!("{{\"method\":{},\"url\":{},\"headers\":{{{}}},\"body\":{}}}", quote(method), quote(url), list.join(","), quote(&crate::loader::base64(body))))?;
        if result.get("proxy").and_then(Json::as_bool) == Some(true) {
            return Ok(ProxyDecision::Pass);
        }
        if let Some(url) = result.get("url").and_then(Json::as_str) {
            return Ok(ProxyDecision::Here(url.to_string()));
        }
        Ok(answer_of(&result).map_or(ProxyDecision::None, |(status, headers, body)| ProxyDecision::Answer(status, headers, body)))
    }

    /// A request through the plugins' middlewares: `(status, headers, body)` if one answered.
    pub fn serve_request(&self, method: &str, url: &str, headers: &[(String, String)], body: &[u8]) -> Result<Option<(u16, Vec<(String, String)>, Vec<u8>)>, String> {
        let list: Vec<String> = headers.iter().map(|(k, v)| format!("{}:{}", quote(k), quote(v))).collect();
        let result = self.call("serveRequest", &format!("{{\"method\":{},\"url\":{},\"headers\":{{{}}},\"body\":{}}}", quote(method), quote(url), list.join(","), quote(&crate::loader::base64(body))))?;
        Ok(answer_of(&result))
    }

    /// Plugins' `transformIndexHtml`.
    pub fn transform_index_html(&self, html: &str, url: &str) -> Result<String, String> {
        let result = self.call("transformIndexHtml", &format!("{{\"html\":{},\"path\":{}}}", quote(html), quote(url)))?;
        Ok(result.as_str().map(str::to_string).unwrap_or_else(|| html.to_string()))
    }

    /// A page that a build starts from: its file, and its text once the `transformIndexHtml` hooks with the order `pre` have had it. Both may come
    /// from a plugin (`resolveId` and `load`).
    pub fn page(&self, entry: &str, file: std::path::PathBuf, root: &Path) -> Result<(std::path::PathBuf, String), String> {
        let id = self.resolve_id(entry, None, true, "import-statement")?.filter(|found| !found.external).map(|found| found.id);
        let given = self.load(id.as_deref().unwrap_or(&file.to_string_lossy()), false, None)?.and_then(|loaded| loaded.code);
        let file = id.map_or(file, std::path::PathBuf::from);
        let html = match given {
            Some(html) => html,
            None => crate::reads::read_to_string(&file).map_err(|e| e.to_string())?,
        };
        let url = format!("/{}", file.strip_prefix(root).unwrap_or(&file).to_string_lossy().replace('\\', "/"));
        let result = self.call("transformIndexHtml", &format!("{{\"html\":{},\"path\":{},\"stage\":\"source\"}}", quote(&html), quote(&url)))?;
        Ok((file, result.as_str().map(str::to_string).unwrap_or(html)))
    }

    /// Plugins' `transformIndexHtml` for a page of a finished build: they are given the built files too.
    pub fn transform_built_page(&self, html: &str, url: &str) -> Result<String, String> {
        let result = self.call("transformIndexHtml", &format!("{{\"html\":{},\"path\":{},\"stage\":\"built\"}}", quote(html), quote(url)))?;
        Ok(result.as_str().map(str::to_string).unwrap_or_else(|| html.to_string()))
    }

    /// Plugins' `hotUpdate` and `handleHotUpdate` for a changed file: the modules they have the page updated for (none: the page is
    /// left as it is), or `None` when no plugin says.
    pub fn hot_update(&self, file: &str, event: &str) -> Result<Option<Vec<String>>, String> {
        let result = self.call("hotUpdate", &format!("{{\"file\":{},\"event\":{}}}", quote(file), quote(event)))?;
        Ok(result.get("modules").and_then(Json::as_array).map(|list| list.iter().filter_map(|id| id.as_str().map(str::to_string)).collect()))
    }

    /// A message the page sent with `import.meta.hot.send`, as the JSON text `{"event":..,"data":..}`.
    pub fn page_message(&self, raw: &str) -> Result<(), String> {
        self.call("wsMessage", &format!("{{\"raw\":{}}}", quote(raw))).map(|_| ())
    }

    /// Lets plugins compile an entry on its own (webpack child compilers).
    pub fn set_child_builder(&self, builder: Option<Arc<ChildBuilder>>) {
        *self.shared.child_builder.lock().expect("builder") = builder;
    }

    pub fn has(&self, hook: &str) -> bool {
        self.info.hooks.contains(hook)
    }

    /// Lets plugins' `this.resolve` and the host's fall-through use the bundler's resolver:
    /// `(specifier, importer, kind)` -> `(path, external)`.
    pub fn set_resolver(&self, resolver: Option<Arc<ResolverFn>>) {
        *self.shared.resolver.lock().expect("resolver") = resolver;
    }

    /// What compiles a module for plugins that expect JavaScript.
    pub fn set_compiler(&self, compiler: Option<Arc<CompilerFn>>) {
        *self.shared.compiler.lock().expect("compiler") = compiler;
    }

    fn call(&self, method: &str, params: &str) -> Result<Json, String> {
        self.call_together(method, &[params.to_string()]).pop().expect("an answer for each question")
    }

    /// Asks everything in one write, and waits for all the answers: the host works on them side by side.
    fn call_together(&self, method: &str, params: &[String]) -> Vec<Result<Json, String>> {
        self.send(method, params).into_iter().map(Answer::wait).collect()
    }

    /// Asks everything in one write. The answers are waited for one by one.
    fn send(&self, method: &str, params: &[String]) -> Vec<Answer> {
        let mut lines = String::new();
        let mut answers = Vec::with_capacity(params.len());
        {
            let mut pending = self.shared.pending.lock().expect("pending");
            let Some(pending) = pending.as_mut() else { return params.iter().map(|_| Answer(Err("the plugin host stopped".to_string()))).collect() };
            for params in params {
                let id = format!("r{}", self.next.fetch_add(1, Ordering::Relaxed));
                lines.push_str(&format!("{{\"id\":{},\"method\":{},\"params\":{params}}}\n", quote(&id), quote(method)));
                let (tx, rx) = channel();
                pending.insert(id, tx);
                answers.push(rx);
            }
        }
        let sent = {
            let mut stdin = self.shared.stdin.lock().expect("stdin");
            stdin.write_all(lines.as_bytes()).and_then(|()| stdin.flush()).map_err(|e| format!("the plugin host is gone: {e}"))
        };
        answers.into_iter().map(|rx| Answer(sent.clone().map(|()| rx))).collect()
    }

    /// `--app`: runs the plugins' `buildApp` hooks, which build the environments; done when they are.
    pub fn build_app(&self) -> Result<(), String> {
        self.call("buildApp", "{}").map(|_| ())
    }

    /// The pattern a function of the config gives the file of a chunk.
    pub fn chunk_file_name(&self, info: &ChunkInfo) -> Result<Option<String>, String> {
        let kind = if info.is_entry { "entry" } else { "chunk" };
        let answer = self.call("fileName", &format!("{{\"kind\":\"{kind}\",\"file\":{}}}", chunk_json(&info.file, info.is_entry, Some(info))))?;
        Ok(answer.as_str().map(str::to_string))
    }

    /// How scripts and style sheets refer to the copied file `name`.
    pub fn asset_url(&self, name: &str) -> Result<[AssetUrl; 2], String> {
        let answer = self.call("assetUrl", &format!("{{\"name\":{}}}", quote(name)))?;
        Ok(["js", "css"].map(|kind| {
            let text = |key: &str| answer.get(kind).and_then(|a| a.get(key)).and_then(Json::as_str).map(str::to_string);
            text("runtime").map(AssetUrl::Code).or_else(|| text("url").map(AssetUrl::Text)).unwrap_or(AssetUrl::Relative)
        }))
    }

    /// What the config calls the `names` of a CSS module, and its `@value`s, which keep their name: of each the name in the page, and the names that scripts find it by.
    pub fn class_names(&self, file: &str, code: &str, names: &[String], values: &[(String, String)]) -> Result<Vec<(String, String, Vec<String>)>, String> {
        let list = names.iter().map(|n| quote(n)).collect::<Vec<_>>().join(",");
        let values = values.iter().filter(|v| !names.contains(&v.0)).map(|v| quote(&v.0)).collect::<Vec<_>>().join(",");
        let answer = self.call("classNames", &format!("{{\"file\":{},\"code\":{},\"names\":[{list}],\"values\":[{values}]}}", quote(file), quote(code)))?;
        let text = |v: Option<&Json>| v.and_then(Json::as_str).unwrap_or_default().to_string();
        Ok(answer.as_array().unwrap_or(&[]).iter().filter_map(Json::as_array).map(|one| (text(one.first()), text(one.get(1)), one.get(2).and_then(Json::as_array).unwrap_or(&[]).iter().map(|n| text(Some(n))).collect())).collect())
    }

    /// Whether the config wants `file` as a data URL; `None` leaves it to the size.
    pub fn inline_asset(&self, file: &str) -> Result<Option<bool>, String> {
        Ok(self.call("inlineAsset", &format!("{{\"file\":{}}}", quote(file)))?.as_bool())
    }

    /// The same for a copied file, or a style sheet.
    pub fn asset_file_name(&self, name: &str, original: Option<&str>) -> Result<Option<String>, String> {
        let answer = self.call("fileName", &format!("{{\"kind\":\"asset\",\"file\":{{\"name\":{},\"original\":{}}}}}", quote(name), opt_str(original)))?;
        Ok(answer.as_str().map(str::to_string))
    }

    pub fn build_start(&self) -> Result<(), String> {
        if self.has("buildStart") { self.call("buildStart", "{}").map(|_| ()) } else { Ok(()) }
    }

    pub fn build_end(&self, error: Option<&str>) -> Result<(), String> {
        if self.has("buildEnd") { self.call("buildEnd", &format!("{{\"error\":{}}}", opt_str(error))).map(|_| ()) } else { Ok(()) }
    }

    /// Files plugins asked to be watched (`this.addWatchFile`).
    pub fn watch_files(&self) -> Vec<std::path::PathBuf> {
        match self.call("watchFiles", "{}") {
            Ok(list) => list.as_array().unwrap_or(&[]).iter().filter_map(|v| v.as_str()).map(std::path::PathBuf::from).filter(|p| p.is_file()).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// `this.meta.watchMode` for the plugins.
    pub fn set_watch_mode(&self, on: bool) {
        let _ = self.call("watchMode", &format!("{{\"on\":{on}}}"));
    }

    /// Files changed while watching: what plugins cached about them is dropped and `watchChange` runs.
    pub fn watch_change(&self, changes: &[(String, &str)]) -> Result<(), String> {
        let items: Vec<String> = changes.iter().map(|(id, event)| format!("{{\"id\":{},\"event\":{}}}", quote(id), quote(event))).collect();
        self.call("watchChange", &format!("{{\"changes\":[{}]}}", items.join(","))).map(|_| ())
    }

    /// What the plugins said of modules is dropped: the next build asks again.
    pub fn forget(&self) -> Result<(), String> {
        self.call("forget", "{}").map(|_| ())
    }

    pub fn close_watcher(&self) -> Result<(), String> {
        self.call("closeWatcher", "{}").map(|_| ())
    }

    pub fn close_bundle(&self) -> Result<(), String> {
        if self.has("closeBundle") { self.call("closeBundle", "{}").map(|_| ()) } else { Ok(()) }
    }

    /// Whether the config bundles the package `name` in a server build.
    pub fn server_package(&self, name: &str) -> ServerPackage {
        if !self.info.package_rules {
            return ServerPackage::Default;
        }
        match self.call("serverPackage", &format!("{{\"name\":{}}}", quote(name))).as_ref().map(Json::as_str) {
            Ok(Some("external")) => ServerPackage::External,
            Ok(Some("bundle")) => ServerPackage::Bundle,
            Ok(Some("linked")) => ServerPackage::Linked,
            _ => ServerPackage::Default,
        }
    }

    /// The first plugin's answer to `resolveId`, if any claims the request.
    pub fn resolve_id(&self, source: &str, importer: Option<&str>, is_entry: bool, kind: &str) -> Result<Option<Resolved>, String> {
        self.resolve_ids(&[(source, kind, &[])], importer, is_entry).pop().expect("an answer for each question")
    }

    /// `resolve_id` for several imports of one module, asked at the same time as Rollup does. Of each
    /// it says the name, the kind and the attributes (`with { type: "text" }`). The answers are in the order of `sources`.
    pub fn resolve_ids(&self, sources: &[(&str, &str, &[(String, String)])], importer: Option<&str>, is_entry: bool) -> Vec<Result<Option<Resolved>, String>> {
        if !self.has("resolveId") {
            return sources.iter().map(|_| Ok(None)).collect();
        }
        let importer = opt_str(importer);
        // Names that no filter of a plugin matches are not asked about again.
        let asked: Vec<bool> = {
            let unwanted = self.unwanted.lock().expect("unwanted names");
            sources.iter().map(|(source, ..)| !unwanted.contains(*source)).collect()
        };
        let questions: Vec<String> = sources
            .iter()
            .zip(&asked)
            .filter(|(_, asked)| **asked)
            .map(|((source, kind, attributes), _)| {
                let attributes = attributes.iter().map(|(key, value)| format!("{}:{}", quote(key), quote(value))).collect::<Vec<_>>().join(",");
                let attributes = if attributes.is_empty() { attributes } else { format!(",\"attributes\":{{{attributes}}}") };
                format!("{{\"source\":{},\"importer\":{importer},\"isEntry\":{is_entry},\"kind\":{}{attributes},\"onlyPlugins\":true}}", quote(source), quote(kind))
            })
            .collect();
        let resolved = |source: &str, result: Json| {
            (!matches!(result, Json::Null)).then(|| Resolved {
                id: result.get("id").and_then(Json::as_str).unwrap_or(source).to_string(),
                external: result.get("external").and_then(Json::as_bool).unwrap_or(false),
                side_effects: result.get("sideEffects").and_then(Json::as_bool),
            })
        };
        let mut answers = if questions.is_empty() { Vec::new() } else { self.call_together("resolveId", &questions) }.into_iter();
        let mut answer = |source: &str, asked: bool| {
            if !asked {
                return Ok(None);
            }
            let result = answers.next().expect("an answer for each question")?;
            if result.as_bool() == Some(false) {
                self.unwanted.lock().expect("unwanted names").insert(source.to_string());
                return Ok(None);
            }
            Ok(resolved(source, result))
        };
        sources.iter().zip(asked).map(|((source, ..), asked)| answer(source, asked)).collect()
    }

    /// `moduleParsed`, as soon as one module is read and its imports are known (not when the whole graph is). Plugins
    /// that wait for every module to be parsed (the federation plugin does, before it writes its own) need it this way.
    pub fn module_parsed(&self, id: &str, imported: &[String], dynamic: &[String], esm: bool, side_effects: bool, exports: &[String], entry: bool) {
        if !self.has("moduleParsed") {
            return;
        }
        let _ = self.call(
            "moduleParsed",
            &format!(
                "{{\"id\":{},\"importedIds\":{},\"dynamicallyImportedIds\":{},\"esm\":{esm},\"sideEffects\":{side_effects},\"isEntry\":{entry},\"exports\":{},\"hasDefaultExport\":{}}}",
                quote(id),
                string_list(imported),
                string_list(dynamic),
                string_list(exports),
                exports.iter().any(|e| e == "default")
            ),
        );
    }

    /// Asks for modules that were just found, all of them at once; `load` has the answers. Each of them has to be loaded.
    pub fn load_ahead(&self, modules: Vec<(String, Known)>, again: bool) {
        if !self.has("load") {
            return;
        }
        let questions: Vec<String> = modules.iter().map(|(id, known)| load_question(id, again, known)).collect();
        let answers = self.send("load", &questions);
        self.ahead.lock().expect("loads").extend(modules.into_iter().zip(answers).map(|((id, known), answer)| (id, (known, answer))));
    }

    /// A build is starting: what an earlier one asked for and did not take is not for this one.
    pub fn forget_ahead(&self) {
        self.ahead.lock().expect("loads").clear();
    }

    /// `again`: more builds follow, so the host keeps the text to compare the next one with. `known`: the text the last build got, with its number;
    /// when it is the same now, the host says so instead of sending it.
    pub fn load(&self, id: &str, again: bool, known: Known) -> Result<Option<Loaded>, String> {
        if !self.has("load") {
            return Ok(None);
        }
        let (known, answer) = match self.ahead.lock().expect("loads").remove(id) {
            Some(asked) => asked,
            None => {
                let question = load_question(id, again, &known);
                (known, self.send("load", &[question]).pop().expect("an answer for each question"))
            }
        };
        let result = answer.wait()?;
        if matches!(result, Json::Null) {
            return Ok(None);
        }
        let text = |key: &str| result.get(key).and_then(Json::as_str).map(str::to_string);
        let same = known.filter(|_| result.get("same").and_then(Json::as_bool) == Some(true));
        Ok(Some(Loaded {
            number: result.get("number").and_then(Json::as_f64).map(|n| n as u64),
            code: same.map(|(_, text)| text.to_string()).or_else(|| text("code")),
            bytes: text("bytes").map(|b| crate::loader::base64_decode(&b)),
            map: text("map"),
            module_type: text("moduleType"),
            resolve_dir: text("resolveDir"),
            side_effects: result.get("sideEffects").and_then(Json::as_bool),
            js_face: text("jsFace"),
        }))
    }

    pub fn transform(&self, code: &str, id: &str, module_type: Option<&str>) -> Result<Option<Transformed>, String> {
        if !self.has("transform") || (self.info.style_only && !is_style_id(id)) {
            return Ok(None);
        }
        let result = self.call("transform", &format!("{{\"code\":{},\"id\":{},\"moduleType\":{}}}", quote(code), quote(id), opt_str(module_type)))?;
        if matches!(result, Json::Null) {
            return Ok(None);
        }
        let text = |key: &str| result.get(key).and_then(Json::as_str).map(str::to_string);
        Ok(Some(Transformed { code: text("code").unwrap_or_default(), map: text("map"), module_type: text("moduleType") }))
    }

    /// Plugins' `renderStart`, before the finished files are shown to any of them.
    fn render_start(&self, format: &str, dir: Option<&str>) -> Result<(), String> {
        if self.has("renderStart") {
            self.call("renderStart", &format!("{{\"options\":{{\"format\":{},\"dir\":{}}}}}", quote(format), opt_str(dir)))?;
        }
        Ok(())
    }

    /// Tells the host of all the chunks there are, which `renderChunk` hooks are given beside the one they are asked about.
    fn rendered_chunks(&self, files: &[OutputFile], chunks: &[ChunkInfo]) -> Result<(), String> {
        if !self.has("renderChunk") {
            return Ok(());
        }
        let info_of = |name: &str| chunks.iter().find(|c| c.file == name);
        let list: Vec<String> = files.iter().filter(|f| is_chunk(&f.name) && f.data.is_none()).map(|f| (f, info_of(&f.name))).map(|(f, info)| chunk_json(&f.name, info.is_some_and(|i| i.is_entry), info)).collect();
        self.call("renderedChunks", &format!("{{\"chunks\":[{}]}}", list.join(",")))?;
        Ok(())
    }

    /// `renderChunk` over all plugins. Returns the new code and map when something changed.
    pub fn render_chunk(&self, code: &str, file_name: &str, is_entry: bool, format: &str, map: Option<&str>, info: Option<&ChunkInfo>) -> Result<Option<(String, Option<String>, bool)>, String> {
        if !self.has("renderChunk") {
            return Ok(None);
        }
        let params = format!(
            "{{\"code\":{},\"map\":{},\"chunk\":{},\"options\":{{\"format\":{},\"sourcemap\":{}}}}}",
            quote(code),
            opt_str(map),
            chunk_json(file_name, is_entry, info),
            quote(format),
            map.is_some()
        );
        let result = self.call("renderChunk", &params)?;
        if matches!(result, Json::Null) {
            return Ok(None);
        }
        let new_code = result.get("code").and_then(Json::as_str).unwrap_or(code).to_string();
        let new_map = result.get("map").and_then(Json::as_str).map(str::to_string);
        let dropped = result.get("mapDropped").and_then(Json::as_bool).unwrap_or(false);
        Ok(Some((new_code, new_map, dropped)))
    }

    /// The chunks plugins have asked for so far, with the ids they start from resolved.
    pub fn emitted_chunks(&self) -> Result<Vec<EmittedChunk>, String> {
        let result = self.call("emittedChunks", "{}")?;
        let mut chunks = Vec::new();
        for item in result.as_array().unwrap_or(&[]) {
            let text = |key: &str| item.get(key).and_then(Json::as_str).map(str::to_string);
            if let (Some(reference), Some(id), Some(file_name)) = (text("reference"), text("id"), text("fileName")) {
                chunks.push(EmittedChunk { reference, id, file_name });
            }
        }
        Ok(chunks)
    }

    /// Runs the `test` of every chunk group on the modules in one call, and returns the groups, for each path those it matches, and whether what
    /// the modules of a group import is in the group with them.
    pub fn split_matches(&self, paths: &[String]) -> Result<(Vec<crate::bundle::ChunkGroup>, Vec<Vec<usize>>, bool, bool), String> {
        let result = self.call("splitGroups", &format!("{{\"paths\":{}}}", string_list(paths)))?;
        let mut matches = vec![Vec::new(); paths.len()];
        for pair in result.get("matches").and_then(Json::as_array).unwrap_or(&[]) {
            if let Some([index, groups]) = pair.as_array() {
                if let (Some(i), Some(list)) = (index.as_f64(), groups.as_array()) {
                    if let Some(slot) = matches.get_mut(i as usize) {
                        *slot = list.iter().filter_map(|g| g.as_f64().map(|g| g as usize)).collect();
                    }
                }
            }
        }
        // (A function that names the groups may have given more than the config lists.)
        let groups = result.get("groups").and_then(Json::as_array).map_or_else(|| self.info.split_groups.clone(), |list| list.iter().map(chunk_group).collect());
        let says = |key: &str| result.get(key).and_then(Json::as_bool).unwrap_or(false);
        Ok((groups, matches, says("withImports"), says("takesEntry")))
    }

    /// Tells the host the shape of the finished graph: `moduleParsed` runs for each module, and
    /// `getModuleInfo` knows who imports whom.
    pub fn module_graph(&self, graph: &Graph, entries: &[String]) -> Result<(), String> {
        if !["moduleParsed", "buildEnd", "generateBundle", "renderChunk", "transform", "moduleGraph"].iter().any(|hook| self.has(hook)) {
            return Ok(());
        }
        let id_of = |edge: &Edge| -> Option<String> {
            match edge {
                Edge::Module(m) => Some(graph.module(*m).path.to_string_lossy().into_owned()),
                Edge::External(spec) => Some(spec.clone()),
                Edge::Unresolved | Edge::Unasked => None,
            }
        };
        let mut importers: HashMap<String, Vec<String>> = HashMap::new();
        let mut dynamic_importers: HashMap<String, Vec<String>> = HashMap::new();
        for module in &graph.modules {
            let me = module.path.to_string_lossy().into_owned();
            for (request, edge) in module.record.requests.iter().zip(&module.edges) {
                if let Some(target) = id_of(edge) {
                    let map = if request.kind == crate::module::RequestKind::Dynamic { &mut dynamic_importers } else { &mut importers };
                    let list = map.entry(target).or_default();
                    if !list.contains(&me) {
                        list.push(me.clone());
                    }
                }
            }
        }
        let mut items = Vec::new();
        for module in &graph.modules {
            let me = module.path.to_string_lossy().into_owned();
            let (mut imported, mut dynamic) = (Vec::new(), Vec::new());
            for (request, edge) in module.record.requests.iter().zip(&module.edges) {
                if let Some(target) = id_of(edge) {
                    let list = if request.kind == crate::module::RequestKind::Dynamic { &mut dynamic } else { &mut imported };
                    if !list.contains(&target) {
                        list.push(target);
                    }
                }
            }
            let exports = crate::link::export_names(graph, module.id);
            items.push(format!(
                "{{\"id\":{},\"isEntry\":{},\"importedIds\":{},\"dynamicallyImportedIds\":{},\"importers\":{},\"dynamicImporters\":{},\"exports\":{},\"hasDefaultExport\":{},\"esm\":{},\"sideEffects\":{}}}",
                quote(&me),
                graph.entries.contains(&module.id),
                string_list(&imported),
                string_list(&dynamic),
                string_list(importers.get(&me).map_or(&[][..], |v| v.as_slice())),
                string_list(dynamic_importers.get(&me).map_or(&[][..], |v| v.as_slice())),
                string_list(&exports),
                exports.iter().any(|e| e == "default"),
                module.kind == crate::graph::ModuleKind::Esm,
                module.side_effects
            ));
        }
        self.call("moduleGraph", &format!("{{\"modules\":[{}],\"entries\":{}}}", items.join(","), string_list(entries))).map(|_| ())
    }

    /// `generateBundle`: the plugins may change files, add some, and remove some. Returns the files
    /// that are different (or new) and the names that are gone.
    pub fn generate_bundle(&self, files: &[BundleFile], format: &str, dir: Option<&str>) -> Result<(Vec<BundleFile>, Vec<String>), String> {
        let list: Vec<String> = files
            .iter()
            .map(|f| {
                if f.is_chunk {
                    format!("{{\"type\":\"chunk\",\"fileName\":{},\"name\":{},\"code\":{},\"map\":{},\"isEntry\":{},\"chunk\":{}}}", quote(&f.file_name), opt_str(f.name.as_deref()), quote(&f.code), opt_str(f.map.as_deref()), f.is_entry, chunk_json(&f.file_name, f.is_entry, f.info.as_ref()))
                } else if let Some(bytes) = &f.bytes {
                    format!("{{\"type\":\"asset\",\"fileName\":{},\"name\":{},\"source\":{},\"encoding\":\"base64\",\"originalFileName\":{}}}", quote(&f.file_name), opt_str(f.name.as_deref()), quote(&crate::loader::base64(bytes)), opt_str(f.original.as_deref()))
                } else {
                    format!("{{\"type\":\"asset\",\"fileName\":{},\"name\":{},\"source\":{},\"encoding\":\"utf8\"}}", quote(&f.file_name), opt_str(f.name.as_deref()), quote(&f.code))
                }
            })
            .collect();
        let params = format!("{{\"files\":[{}],\"options\":{{\"format\":{},\"dir\":{}}}}}", list.join(","), quote(format), opt_str(dir));
        Ok(Self::files_of(&self.call("generateBundle", &params)?))
    }

    /// The files plugins emitted that are not among `names`.
    fn emitted_files(&self, names: &[String]) -> Result<Vec<BundleFile>, String> {
        Ok(Self::files_of(&self.call("emittedFiles", &format!("{{\"names\":{}}}", string_list(names)))?).0)
    }

    /// The files in an answer of the host, and the names of those it took away.
    fn files_of(result: &Json) -> (Vec<BundleFile>, Vec<String>) {
        let mut changed = Vec::new();
        for item in result.get("files").and_then(Json::as_array).unwrap_or(&[]) {
            let text = |key: &str| item.get(key).and_then(Json::as_str).map(str::to_string);
            let is_chunk = text("type").as_deref() == Some("chunk");
            let file_name = text("fileName").unwrap_or_default();
            let (code, bytes) = if is_chunk {
                (text("code").unwrap_or_default(), None)
            } else if text("encoding").as_deref() == Some("base64") {
                (String::new(), Some(crate::loader::base64_decode(&text("source").unwrap_or_default())))
            } else {
                (text("source").unwrap_or_default(), None)
            };
            changed.push(BundleFile { file_name, is_chunk, name: text("name"), is_entry: false, code, bytes, map: text("map"), original: text("originalFileName"), info: None });
        }
        let deleted = result.get("deleted").and_then(Json::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
        (changed, deleted)
    }

    pub fn write_bundle(&self, names: &[String], format: &str, dir: Option<&str>) -> Result<(), String> {
        if !self.has("writeBundle") {
            return Ok(());
        }
        self.call("writeBundle", &format!("{{\"names\":{},\"options\":{{\"format\":{},\"dir\":{}}}}}", string_list(names), quote(format), opt_str(dir))).map(|_| ())
    }

    /// Stops Node.
    pub fn shutdown(&self) {
        let _ = self.call("shutdown", "{}");
        if let Some(child) = self.child.lock().expect("child").as_mut() {
            let _ = child.wait();
        }
    }
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            if let Some(child) = child.as_mut() {
                let _ = child.kill();
            }
        }
    }
}

/// What goes to a host, and what comes from it.
type Line = (Box<dyn Write + Send>, Box<dyn Read + Send>);

/// The host of the app this build is a part of, when it is one: the program that started the build says where the host listens and the word
/// that lets the build in (`PORT:WORD` in `RATHKIT_BUILD_HOST`).
fn connect() -> Result<Option<Line>, String> {
    let Some(place) = std::env::var("RATHKIT_BUILD_HOST").ok().filter(|p| !p.is_empty()) else { return Ok(None) };
    let failed = |e: std::io::Error| format!("cannot reach the plugin host of the app: {e}");
    let (port, word) = place.split_once(':').ok_or("RATHKIT_BUILD_HOST is not PORT:WORD")?;
    let port: u16 = port.parse().map_err(|_| "RATHKIT_BUILD_HOST is not PORT:WORD".to_string())?;
    let stream = std::net::TcpStream::connect(("127.0.0.1", port)).map_err(failed)?;
    stream.set_nodelay(true).map_err(failed)?;
    let mut writer = std::io::BufWriter::new(stream.try_clone().map_err(failed)?);
    writeln!(writer, "{word}").and_then(|()| writer.flush()).map_err(failed)?;
    Ok(Some((Box::new(writer), Box::new(stream))))
}

fn reply_to_host(shared: &Shared, id: &str, reply: Result<String, String>) {
    let text = match reply {
        Ok(result) => format!("{{\"id\":{},\"result\":{result}}}", quote(id)),
        Err(error) => format!("{{\"id\":{},\"error\":{{\"message\":{}}}}}", quote(id), quote(&error)),
    };
    let mut stdin = shared.stdin.lock().expect("stdin");
    let _ = writeln!(stdin, "{text}");
    let _ = stdin.flush();
}

fn describe_error(error: &Json) -> String {
    let text = |key: &str| error.get(key).and_then(Json::as_str);
    let mut message = text("message").unwrap_or("plugin error").to_string();
    if let Some(plugin) = text("plugin") {
        message = format!("[{plugin}] {message}");
    }
    if let Some(id) = text("id") {
        message = format!("{message} (in {id})");
    }
    if std::env::var_os("RATHKIT_PLUGIN_DEBUG").is_some_and(|v| !v.is_empty()) {
        if let Some(stack) = text("stack") {
            message = format!("{message}\n{stack}");
        }
    }
    message
}

/// Requests the host makes of us.
fn answer(shared: &Shared, method: &str, params: Option<&Json>) -> Result<String, String> {
    match method {
        "defaultResolve" => {
            let get = |key: &str| params.and_then(|p| p.get(key)).and_then(Json::as_str);
            let source = get("source").unwrap_or("");
            let resolver = shared.resolver.lock().expect("resolver").clone();
            let Some(resolver) = resolver else { return Ok("null".to_string()) };
            match resolver(source, get("importer"), get("kind").unwrap_or("import-statement")) {
                Some(Found { id, external, side_effects, package }) => {
                    let (package, name) = match package {
                        Some((Loadable::Installed, name)) => ("\"installed\"", quote(&name)),
                        Some((Loadable::Linked, name)) => ("\"linked\"", quote(&name)),
                        Some((Loadable::No, name)) => ("\"no\"", quote(&name)),
                        None => ("null", "null".to_string()),
                    };
                    Ok(format!("{{\"id\":{},\"external\":{external},\"sideEffects\":{side_effects},\"package\":{package},\"name\":{name}}}", quote(&id)))
                }
                None => Ok("null".to_string()),
            }
        }
        "compile" => {
            let get = |key: &str| params.and_then(|p| p.get(key)).and_then(Json::as_str).unwrap_or("");
            let compiler = shared.compiler.lock().expect("compiler").clone();
            Ok(match compiler.and_then(|compile| compile(get("code"), get("id"))) {
                Some((code, map)) => format!("{{\"code\":{},\"map\":{}}}", quote(&code), quote(&map)),
                None => "null".to_string(),
            })
        }
        "minifySheet" => {
            let text = params.and_then(|p| p.get("code")).and_then(Json::as_str).unwrap_or("");
            Ok(quote(&crate::css::minify_text(text)))
        }
        "bundleEntry" => {
            let get = |key: &str| params.and_then(|p| p.get(key)).and_then(Json::as_str);
            let builder = shared.child_builder.lock().expect("builder").clone();
            let Some(builder) = builder else { return Err("this build cannot compile a child entry".to_string()) };
            let (code, assets) = builder(get("entry").unwrap_or(""), get("globalName").unwrap_or("RESULT"))?;
            let files: Vec<String> = assets.iter().map(|(name, data)| format!("{{\"name\":{},\"data\":{}}}", quote(name), quote(&crate::loader::base64(data)))).collect();
            Ok(format!("{{\"code\":{},\"assets\":[{}]}}", quote(&code), files.join(",")))
        }
        other => Err(format!("unknown request {other}")),
    }
}

// ---- the output side ------------------------------------------------------------------------------

use crate::bundle::{Output, OutputFile};

fn is_chunk(name: &str) -> bool {
    name.ends_with(".js") || name.ends_with(".mjs") || name.ends_with(".cjs")
}

/// Splits the `//# sourceMappingURL=` line the bundler adds to the end of a chunk off its code.
fn split_map_comment(code: &str) -> (&str, &str) {
    let trimmed = code.trim_end_matches('\n');
    if let Some(at) = trimmed.rfind("\n//# sourceMappingURL=") {
        if !trimmed[at + 1..].contains('\n') {
            return (&code[..at], &code[at..]);
        }
    }
    (code, "")
}

/// A map for text that now has `lines` more lines in front.
fn shift_map(map: &str, lines: usize) -> String {
    match map.find("\"mappings\":\"") {
        Some(at) => {
            let start = at + "\"mappings\":\"".len();
            format!("{}{}{}", &map[..start], ";".repeat(lines), &map[start..])
        }
        None => map.to_string(),
    }
}

/// Runs `renderChunk` and `generateBundle` over the finished files, as Rollup does before writing.
/// Plugins may change chunks, change or add assets, and remove files.
///
/// A name with a `[hash]` has a mark in the place of the hash while `renderChunk` runs, as in Rollup: the hash is one of what the hooks leave.
pub fn post_process(host: &PluginHost, output: &mut Output, format: &str, dir: Option<&str>) -> Result<(), String> {
    host.render_start(format, dir)?;
    host.rendered_chunks(&output.files, &output.chunks)?;
    render_chunks(host, &mut output.files, &output.chunks, format)?;
    output.fill_in_hashes();
    let (files, chunks) = (&mut output.files, &output.chunks);
    // With no plugin that looks at the finished files they stay here: the text and maps of a large program take longer to hand over than to make.
    if !host.has("wholeBundle") {
        let names: Vec<String> = files.iter().map(|f| f.name.clone()).collect();
        let emitted = host.emitted_files(&names)?;
        files.extend(emitted.into_iter().map(|item| OutputFile { name: item.file_name, code: item.code, map: item.map, data: item.bytes, original: item.original, title: None }));
        return Ok(());
    }
    let info_of = |name: &str| chunks.iter().find(|c| c.file == name);
    let view: Vec<BundleFile> = files
        .iter()
        .map(|f| BundleFile {
            file_name: f.name.clone(),
            is_chunk: is_chunk(&f.name) && f.data.is_none(),
            // A copied file is named as it was (`logo.svg`), a chunk by its file name without the extension.
            name: Some(match &f.original {
                _ if f.title.is_some() => f.title.clone().unwrap_or_default(),
                Some(original) => std::path::Path::new(original).file_name().map_or(f.name.clone(), |n| n.to_string_lossy().into_owned()),
                None => f.name.rsplit_once('.').map_or(f.name.clone(), |(s, _)| s.to_string()),
            }),
            is_entry: info_of(&f.name).is_some_and(|i| i.is_entry),
            code: f.code.clone(),
            bytes: f.data.clone(),
            map: f.map.clone(),
            original: f.original.clone(),
            info: info_of(&f.name).cloned(),
        })
        .collect();
    let (changed, deleted) = host.generate_bundle(&view, format, dir)?;
    files.retain(|f| !deleted.contains(&f.name));
    for item in changed {
        match files.iter_mut().find(|f| f.name == item.file_name) {
            Some(existing) => {
                existing.code = item.code;
                existing.data = item.bytes;
                if item.map.is_some() {
                    existing.map = item.map;
                }
            }
            None => files.push(OutputFile { name: item.file_name, code: item.code, map: item.map, data: item.bytes, original: item.original, title: None }),
        }
    }
    Ok(())
}

/// Gives each chunk to the `renderChunk` hooks.
fn render_chunks(host: &PluginHost, files: &mut [OutputFile], chunks: &[ChunkInfo], format: &str) -> Result<(), String> {
    let info_of = |name: &str| chunks.iter().find(|c| c.file == name);
    for file in files.iter_mut().filter(|f| is_chunk(&f.name) && f.data.is_none()) {
        let (body, comment) = split_map_comment(&file.code);
        let (body, comment) = (body.to_string(), comment.to_string());
        let info = info_of(&file.name);
        let Some((code, map, dropped)) = host.render_chunk(&body, &file.name, info.is_some_and(|i| i.is_entry), format, file.map.as_deref(), info)? else { continue };
        if code == body {
            continue;
        }
        let new_map = match (map, &file.map) {
            (Some(m), _) => Some(m),
            // No map came back: if the plugin only wrapped the code in lines of its own, the old map still
            // describes it once the first line moves down.
            (None, Some(old)) => match code.find(&body) {
                Some(at) if code[..at].ends_with('\n') || at == 0 => Some(shift_map(old, code[..at].matches('\n').count())),
                _ => {
                    if dropped {
                        eprintln!("warning: a renderChunk plugin changed {} without a source map; its map is dropped", crate::bundle::without_marks(&file.name));
                    }
                    None
                }
            },
            (None, None) => None,
        };
        file.code = format!("{code}{comment}");
        if new_map.is_some() || file.map.is_some() {
            file.map = new_map;
        }
    }
    Ok(())
}

/// What `server` of a Vite config says about the development server itself. A flag of the command line comes before what is said here.
#[derive(Debug, Default, Clone)]
pub struct ServerSettings {
    pub port: Option<u16>,
    /// With a port of the config that is taken, the next free one is used, unless this is set.
    pub strict_port: bool,
    pub host: Option<String>,
    pub https: bool,
    /// The names of the certificate's file and the key's.
    pub https_files: Option<(String, String)>,
    /// Put on every answer that is the server's own.
    pub headers: Vec<(String, String)>,
    /// Host names that are answered beside local ones and addresses: `*` is any, `.name` is `name` and what is under it.
    pub allowed_hosts: Vec<String>,
    pub cors: Vec<String>,
    /// `hmr.overlay: false`: a build error is not shown over the page.
    pub no_overlay: bool,
    /// The page to open in a browser when the server is up.
    pub open: Option<String>,
    /// The folders whose files are served as they are; without a config it is `public`.
    pub public_dirs: Option<Vec<std::path::PathBuf>>,
    /// The server is behind one of Vite's in another process, which has pages under this address: it answers for what is built, and nothing else.
    pub behind: Option<String>,
}

impl ServerSettings {
    fn of(json: &Json) -> ServerSettings {
        let is = |name: &str| json.get(name).and_then(Json::as_bool).unwrap_or(false);
        let text = |name: &str| json.get(name).and_then(Json::as_str).map(str::to_string);
        let list = |name: &str| -> Vec<String> { json.get(name).and_then(Json::as_array).unwrap_or(&[]).iter().filter_map(|v| v.as_str().map(str::to_string)).collect() };
        let pair = |v: &Json| Some((v.as_array()?.first()?.as_str()?.to_string(), v.as_array()?.get(1)?.as_str()?.to_string()));
        ServerSettings {
            port: json.get("port").and_then(Json::as_f64).filter(|p| (0.0..65536.0).contains(p)).map(|p| p as u16),
            strict_port: is("strictPort"),
            host: text("host"),
            https: is("https"),
            https_files: json.get("httpsFiles").and_then(pair),
            headers: json.get("headers").and_then(Json::as_array).unwrap_or(&[]).iter().filter_map(pair).collect(),
            allowed_hosts: list("allowedHosts"),
            cors: list("cors"),
            no_overlay: json.get("overlay").and_then(Json::as_bool) == Some(false),
            open: text("open"),
            behind: json.get("behind").and_then(Json::as_str).map(str::to_string),
            public_dirs: json.get("publicDirs").map(|_| list("publicDirs").into_iter().map(std::path::PathBuf::from).collect()),
        }
    }
}

/// What `server.proxy` passes on: requests whose address starts with one of `prefixes` go to the proxy at `port` on the loopback, with `token`. With
/// `ask`, there are patterns or functions among the rules, and only the host can tell.
pub struct ProxyRules {
    pub port: u16,
    pub token: String,
    pub prefixes: Vec<String>,
    pub ask: bool,
}

pub enum ProxyDecision {
    /// No rule is about it.
    None,
    Pass,
    /// It is answered here, as a request for this address.
    Here(String),
    Answer(u16, Vec<(String, String)>, Vec<u8>),
}

/// `{ handled, status, headers, body }` of the host, when it answered a request.
fn answer_of(result: &Json) -> Option<(u16, Vec<(String, String)>, Vec<u8>)> {
    if result.get("handled").and_then(Json::as_bool) != Some(true) {
        return None;
    }
    let status = result.get("status").and_then(Json::as_f64).unwrap_or(200.0) as u16;
    let mut headers = Vec::new();
    if let Some(Json::Object(map)) = result.get("headers") {
        headers.extend(map.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))));
    }
    Some((status, headers, crate::loader::base64_decode(result.get("body").and_then(Json::as_str).unwrap_or(""))))
}

#[cfg(test)]
mod style_tests {
    use super::*;

    #[test]
    fn style_ids() {
        for id in ["/a/b.css", "/a/b.module.scss", "/a/b.SASS", "/a/b.less", "/a/b.styl", "/a/b.pcss", "/a/App.vue?vue&type=style&index=0&lang.scss", "/a/x.css?used"] {
            assert!(is_style_id(id), "{id}");
        }
        for id in ["/a/b.js", "/a/b.tsx", "/a/App.vue", "/a/App.vue?vue&type=script&lang.ts", "/a/css", "/a/b.json"] {
            assert!(!is_style_id(id), "{id}");
        }
    }

    #[test]
    fn a_project_needs_the_style_host_for_a_postcss_config_or_a_compiler() {
        let base = std::env::temp_dir().join(format!("rkp-style-host-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("plain")).unwrap();
        assert!(!needs_style_host(&base.join("plain")));
        std::fs::create_dir_all(base.join("cfg")).unwrap();
        std::fs::write(base.join("cfg/postcss.config.js"), "module.exports = {}").unwrap();
        assert!(needs_style_host(&base.join("cfg")));
        std::fs::create_dir_all(base.join("pkg")).unwrap();
        std::fs::write(base.join("pkg/package.json"), "{\"postcss\": {\"plugins\": {}}}").unwrap();
        assert!(needs_style_host(&base.join("pkg")));
        // A dependency on postcss is not a configuration.
        std::fs::create_dir_all(base.join("dep")).unwrap();
        std::fs::write(base.join("dep/package.json"), "{\"dependencies\": {\"postcss\": \"8\"}}").unwrap();
        assert!(!needs_style_host(&base.join("dep")));
        std::fs::create_dir_all(base.join("sass/node_modules/sass")).unwrap();
        assert!(needs_style_host(&base.join("sass")));
        // A compiler above the project counts too (a monorepo).
        std::fs::create_dir_all(base.join("sass/app")).unwrap();
        assert!(needs_style_host(&base.join("sass/app")));
        let _ = std::fs::remove_dir_all(&base);
    }
}
