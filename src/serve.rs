//! The development server of `rkp serve`: the build kept in memory, served over HTTP, with the page told
//! to reload (or to swap its style sheets) when a rebuild finishes.
//!
//! No dependencies: a `TcpListener`, a thread per connection, and server-sent events for the page. Plugins take part
//! through the host (Vite's `configureServer`, `transformIndexHtml`, `handleHotUpdate`); this side does the HTTP.
//!
//! Without `--hmr` a page cannot have module-by-module hot replacement: the output is one scope-hoisted program, so a script
//! change reloads the page. (With it the build is a table of modules; see `bundle/registry.rs`.) Style sheets are swapped without a reload, and `import.meta.hot` exists so code written
//! for it runs (its `accept` callbacks are not used; `dispose` callbacks run before the reload).

use crate::bundle::HmrModule;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::plugins::PluginHost;

const CLIENT: &str = include_str!("serve/client.js");

pub struct ServeState {
    pub cwd: PathBuf,
    pub host: Option<Arc<PluginHost>>,
    files: Mutex<HashMap<String, Vec<u8>>>,
    /// Entry file (as written on the command line, relative to the project) and the output file that holds it.
    entries: Mutex<Vec<(PathBuf, String)>>,
    /// The html pages that are entries: `/` leads to the first.
    pages: Vec<PathBuf>,
    clients: Mutex<Vec<TcpStream>>,
    /// How many changes the pages have been told of. A page says with which one it was made, and hears at once when it has missed any.
    changes_told: std::sync::atomic::AtomicUsize,
    stopped: AtomicBool,
    /// The connections that are open, by number.
    open: Mutex<HashMap<u64, TcpStream>>,
    middlewares: Mutex<bool>,
    /// `server` of a Vite config.
    settings: crate::plugins::ServerSettings,
    /// What `server.proxy` of a Vite config passes on.
    proxy: Mutex<Option<Arc<crate::plugins::ProxyRules>>>,
    last_error: Mutex<Option<String>>,
    /// Listening beyond this machine: only `public/` is served from disk, and host names must be addresses.
    exposed: Mutex<bool>,
    bound_host: Mutex<String>,
    /// Origins other than this server that may read the build (module federation: a page of another
    /// dev server loads this one's files). `local` stands for any page on this machine.
    cors: Mutex<Vec<String>>,
    /// With `--hmr`: the modules as the pages have them (those of the last build, and what was sent ahead of the next).
    modules: Mutex<Option<HashMap<String, Arc<HmrModule>>>>,
    /// Whether any module of the last build waits (top-level `await`).
    waits: AtomicBool,
    /// The update for the pages, made when the modules of a build were published.
    update: Mutex<Option<String>>,
    /// The modules of the last two builds, so that a file that was one (and may be gone) is known to be a module.
    known_ids: Mutex<std::collections::HashSet<String>>,
    /// With React Fast Refresh: the runtime of the project's `react-refresh`, as a script for the page.
    refresh_runtime: Mutex<Option<String>>,
    /// What the coming rebuild is for, so that a module update can be sent as soon as the modules are written (see `modules_ready`).
    coming: Mutex<Option<Coming>>,
    /// What plugins said of the coming rebuild, for the update made of it.
    chosen: Mutex<Option<Chosen>>,
    /// Whether the build in progress has already sent its update, and has already taken the modules for it.
    early: Mutex<Early>,
    /// Closed while an update that is out is ahead of the files a page would load; files wait on it.
    gate: (Mutex<bool>, std::sync::Condvar),
    /// The source maps that are made when one of them is asked for.
    maps: (Mutex<Maps>, std::sync::Condvar),
}

#[derive(Default)]
struct Maps {
    /// The maps the files of the last build name and that are not made.
    later: std::collections::HashSet<String>,
    /// A page has asked for one.
    asked: bool,
    /// The build in progress is for the maps.
    making: bool,
    /// How many times they were made (or could not be).
    rounds: u64,
}

/// Whether two modules differ in nothing but their code.
fn same_but_code(a: &HmrModule, b: &HmrModule) -> bool {
    (a.kind, a.refresh, a.esm, &a.shape, &a.deps, &a.specs) == (b.kind, b.refresh, b.esm, &b.shape, &b.deps, &b.specs)
}

/// Whether a module's code is the same, which it is without a look when the module was kept from the build before.
fn same_code(a: &Arc<HmrModule>, b: &Arc<HmrModule>) -> bool {
    Arc::ptr_eq(a, b) || a.code == b.code
}

/// The names with the bundler's own prefix that a module's code reads (helpers and externals are numbered across a build).
fn own_names(code: &str) -> std::collections::HashSet<&str> {
    code.match_indices("__rk").filter_map(|(at, _)| code[at..].split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$')).next()).collect()
}

/// One module of an update message.
/// `more`: only what it passes on is not as it was, and the page adds that to the module it has.
fn update_entry(m: &HmrModule, more: bool) -> String {
    let quote = crate::loader::quote;
    let deps = m.deps.iter().map(|d| quote(d)).collect::<Vec<_>>().join(",");
    let specs = m.specs.iter().map(|(s, t)| format!("{}:{}", quote(s), quote(t))).collect::<Vec<_>>().join(",");
    let more = m.passes.as_ref().filter(|_| more).map_or(String::new(), |text| format!(",\"more\":{}", quote(&format!("function (exports, __r) {{\n{text}}}"))));
    format!("{}:{{\"kind\":{},\"code\":{},\"deps\":[{deps}],\"specs\":{{{specs}}},\"refresh\":{}{more}}}", quote(&m.id), quote(m.kind), quote(&m.code), m.refresh)
}

/// The code of a module without what it passes on (see `HmrModule::passes`).
fn without_passes(m: &HmrModule) -> Option<String> {
    m.passes.as_ref().map(|text| m.code.replacen(text.as_str(), "", 1))
}

/// The files a rebuild was started for.
struct Coming {
    changed: Vec<PathBuf>,
    /// The modules plugins have the page updated for, when they say (none: the page is not told of the change).
    chosen: Option<Vec<String>>,
}

/// The modules an update must have, by the word of plugins, and the changed files whose other modules it leaves out.
struct Chosen {
    ids: std::collections::HashSet<String>,
    files: std::collections::HashSet<String>,
}

impl Chosen {
    /// Whether the page keeps the module it has: one of a changed file that the plugins did not choose, and that imports none they did.
    fn leaves_out(&self, id: &str, modules: &HashMap<String, Arc<HmrModule>>) -> bool {
        if !self.files.contains(id.split('?').next().unwrap_or(id)) {
            return false;
        }
        let mut seen = std::collections::HashSet::from([id]);
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            if self.ids.contains(id) {
                return false;
            }
            stack.extend(modules.get(id).into_iter().flat_map(|m| &m.deps).map(String::as_str).filter(|d| seen.insert(d)));
        }
        true
    }
}

#[derive(Default, Clone, Copy)]
struct Early {
    /// The modules of the build are published (so the build must not do it again).
    published: bool,
    /// The page has been told.
    sent: bool,
}

impl ServeState {
    pub fn new(cwd: PathBuf, host: Option<Arc<PluginHost>>, pages: Vec<PathBuf>) -> Arc<ServeState> {
        let settings = host.as_ref().map(|h| h.info.serve.clone()).unwrap_or_default();
        Arc::new(ServeState { cwd, host, pages, settings, files: Mutex::new(HashMap::new()), entries: Mutex::new(Vec::new()), clients: Mutex::new(Vec::new()), changes_told: Default::default(), stopped: AtomicBool::new(false), open: Mutex::new(HashMap::new()), middlewares: Mutex::new(false), proxy: Mutex::new(None), last_error: Mutex::new(None), exposed: Mutex::new(false), bound_host: Mutex::new(String::new()), cors: Mutex::new(Vec::new()), modules: Mutex::new(None), waits: AtomicBool::new(false), update: Mutex::new(None), known_ids: Mutex::new(std::collections::HashSet::new()), refresh_runtime: Mutex::new(None), coming: Mutex::new(None), chosen: Mutex::new(None), early: Mutex::new(Early::default()), gate: (Mutex::new(false), std::sync::Condvar::new()), maps: Default::default() })
    }

    /// The finished build: files by name, and which file holds which entry.
    pub fn publish(&self, files: Vec<(String, Vec<u8>)>, entries: Vec<(PathBuf, String)>) {
        *self.files.lock().unwrap() = files.into_iter().collect();
        *self.entries.lock().unwrap() = entries;
        *self.last_error.lock().unwrap() = None;
        self.open_gate();
    }

    /// The source maps that the files just published name and that are made only for a page that asks. Those of the build before are gone.
    pub fn maps_later(&self, names: std::collections::HashSet<String>) {
        self.maps.0.lock().unwrap().later = names;
    }

    /// Asks for the map of that name and waits for it (thirty seconds at most); false when there is none to be made.
    fn ask_for_map(&self, name: &str) -> bool {
        let mut maps = self.maps.0.lock().unwrap();
        if !maps.later.contains(name) {
            return false;
        }
        maps.asked = true;
        crate::watch::interrupt();
        let round = maps.rounds;
        let _ = self.maps.1.wait_timeout_while(maps, std::time::Duration::from_secs(30), |maps| maps.rounds == round).unwrap();
        true
    }

    /// Whether a page waits for a map; the build that follows is for the maps, until `maps_made`.
    pub fn take_map_request(&self) -> bool {
        let mut maps = self.maps.0.lock().unwrap();
        maps.making = std::mem::take(&mut maps.asked);
        maps.making
    }

    pub fn making_maps(&self) -> bool {
        self.maps.0.lock().unwrap().making
    }

    /// The maps are in the files (`add_files`), or could not be made.
    pub fn maps_made(&self) {
        let mut maps = self.maps.0.lock().unwrap();
        maps.making = false;
        maps.rounds += 1;
        self.maps.1.notify_all();
    }

    /// A rebuild is about to start for these files. With `--hmr`, the update for pages is sent when the modules are written and not
    /// when the whole build (source map included) is done, if the files are all modules.
    /// `chosen`: the modules plugins have the page updated for, if they said so.
    pub fn rebuild_for(&self, changed: Vec<PathBuf>, chosen: Option<Vec<String>>) {
        *self.chosen.lock().unwrap() = chosen.as_ref().map(|ids| Chosen { ids: ids.iter().cloned().collect(), files: changed.iter().map(|p| p.to_string_lossy().into_owned()).collect() });
        *self.coming.lock().unwrap() = Some(Coming { changed, chosen });
        *self.early.lock().unwrap() = Early::default();
    }

    /// The modules of the build in progress are written. When the page can take the change as a module update, it is told now: it
    /// does not need the build's files for that. Anything else (a reload, style sheets, an error) is sent when the build is done.
    pub fn modules_ready(&self, modules: &[Arc<HmrModule>]) {
        let Some(coming) = self.coming.lock().unwrap().take() else { return };
        if coming.chosen.as_ref().is_some_and(Vec::is_empty) || coming.changed.is_empty() {
            return;
        }
        self.publish_modules(modules);
        self.early.lock().unwrap().published = true;
        let ids = self.known_ids.lock().unwrap().clone();
        // Style sheets are swapped by their own message, which needs the files; they are left to the end of the build.
        let told = coming.chosen.map_or(coming.changed, |chosen| chosen.into_iter().map(PathBuf::from).collect());
        let only_modules = told.iter().all(|p| !p.extension().is_some_and(|e| e == "css") && ids.contains(&p.to_string_lossy().into_owned()));
        if !only_modules {
            return;
        }
        let update = self.update.lock().unwrap().take();
        if let Some(json) = update {
            // Files wait until the build has published them, so a page that loads now does not get the code from before.
            *self.gate.0.lock().unwrap() = true;
            self.broadcast(&json);
            self.early.lock().unwrap().sent = true;
        } else {
            // Nothing a module holds changed: that is the whole answer (as it is when the build is done).
            self.early.lock().unwrap().sent = true;
        }
    }

    /// Adds a page that listens for updates; for the tests under `tests/`, which hold the other end of the connection.
    #[doc(hidden)]
    pub fn add_listener(&self, stream: TcpStream) {
        self.clients.lock().unwrap().push(stream);
    }

    /// Whether files wait for the build to publish them (an update is out ahead of them); for the tests under `tests/`.
    #[doc(hidden)]
    pub fn files_are_gated(&self) -> bool {
        *self.gate.0.lock().unwrap()
    }

    /// Whether the modules of the build were already published by `modules_ready`.
    pub fn modules_published_early(&self) -> bool {
        self.early.lock().unwrap().published
    }

    /// Whether the page was already told of the build's change by `modules_ready`; asked once, at the end of the build.
    pub fn take_early_sent(&self) -> bool {
        let mut early = self.early.lock().unwrap();
        let sent = early.sent;
        *early = Early::default();
        sent
    }

    /// Makes requests for pages and files wait until `open_gate` (or ten seconds), because there is no build to answer them from yet.
    pub fn hold_files(&self) {
        *self.gate.0.lock().unwrap() = true;
    }

    pub fn open_gate(&self) {
        *self.gate.0.lock().unwrap() = false;
        self.gate.1.notify_all();
    }

    fn wait_for_files(&self) {
        let mut closed = self.gate.0.lock().unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while *closed {
            let left = until.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break;
            }
            closed = self.gate.1.wait_timeout(closed, left).unwrap().0;
        }
    }

    /// The page gets the runtime of React Fast Refresh, from this file of the `react-refresh` package. It is read now and made into a
    /// script that runs before the page's own, so React finds the hook it injects into.
    pub fn use_react_refresh(&self, runtime_file: &Path) -> std::io::Result<()> {
        let mut source = std::fs::read_to_string(runtime_file)?;
        // (The copy in Vite's plugins is an ES module, and does not export all that is needed.)
        if source.contains("\nexport function register(") {
            source = format!("{source}\n").replace("\nexport default ", "\nvoid ").replace("\nexport ", "\n");
            source.push_str("module.exports = { register, injectIntoGlobalHook, createSignatureFunctionForTransform, performReactRefresh, isLikelyComponentType };\n");
        }
        let script = format!(
            "(function () {{\nvar process = {{ env: {{ NODE_ENV: 'development' }} }};\nvar module = {{ exports: {{}} }};\nvar exports = module.exports;\n{source}\nvar runtime = module.exports;\nruntime.injectIntoGlobalHook(window);\nwindow.__rathkit_refresh = runtime;\nwindow.$RefreshReg$ = function () {{}};\nwindow.$RefreshSig$ = function () {{ return function (type) {{ return type; }}; }};\n}})();\n"
        );
        *self.refresh_runtime.lock().unwrap() = Some(script);
        Ok(())
    }

    /// With `--hmr`: the modules of the build just published. What changed since the last one becomes the update for the pages.
    pub fn publish_modules(&self, modules: &[Arc<HmrModule>]) {
        let quote = crate::loader::quote;
        let mut known = self.modules.lock().unwrap();
        let chosen = self.chosen.lock().unwrap().take();
        let mut next: HashMap<String, Arc<HmrModule>> = modules.iter().map(|m| (m.id.clone(), m.clone())).collect();
        let mut update = None;
        if let Some(before) = known.as_ref() {
            let same_rest = |m: &HmrModule| m.passes.is_some() && before.get(&m.id).is_some_and(|old| without_passes(m) == without_passes(old));
            // (A style sheet is swapped by a message of its own: its module has nothing that the page could take.)
            let is_chosen = |m: &HmrModule| !m.id.ends_with(".css") && chosen.as_ref().is_some_and(|c| c.ids.contains(&m.id));
            let changed = modules.iter().filter(|m| is_chosen(m) || !before.get(&m.id).is_some_and(|old| same_code(old, m)));
            // What is left out is still the page's old module: the next update that may have it does.
            let left_out: Vec<String> = chosen.iter().flat_map(|c| before.keys().filter(|id| next.contains_key(*id) && c.leaves_out(id, &next))).cloned().collect();
            let entries: Vec<String> = changed.filter(|m| !left_out.contains(&m.id)).map(|m| update_entry(m, same_rest(m) && !is_chosen(m))).collect();
            for id in left_out {
                next.insert(id.clone(), before[&id].clone());
            }
            let removed: Vec<String> = before.keys().filter(|k| !next.contains_key(*k)).map(|k| quote(k)).collect();
            if !entries.is_empty() || !removed.is_empty() {
                update = Some(format!("{{\"type\":\"hmr\",\"modules\":{{{}}},\"removed\":[{}]}}", entries.join(","), removed.join(",")));
            }
        }
        let mut ids: std::collections::HashSet<String> = next.keys().cloned().collect();
        if let Some(before) = known.as_ref() {
            ids.extend(before.keys().cloned());
        }
        *self.known_ids.lock().unwrap() = ids;
        *known = Some(next);
        self.waits.store(modules.iter().any(|m| m.code.starts_with("async ")), Ordering::SeqCst);
        *self.update.lock().unwrap() = update;
    }

    /// Whether a file is an ES module of the last build; `None` when it is not one of its modules.
    pub fn module_is_esm(&self, path: &Path) -> Option<bool> {
        self.modules.lock().unwrap().as_ref()?.get(path.to_string_lossy().as_ref()).map(|m| m.esm)
    }

    /// Tells pages of changed modules before the build of them. Each must differ from the last build's only inside its own code:
    /// the same imports and exports, nothing new that the build supplies, and no module of the program waiting (top-level await).
    /// Otherwise nothing is done and the answer is false: the build tells the pages, as ever. The build that follows compares
    /// with what was sent here, so if it made a module differently the pages are told again.
    pub fn send_ahead(&self, fresh: &[Arc<HmrModule>]) -> bool {
        let mut known = self.modules.lock().unwrap();
        let Some(held) = known.as_mut() else { return false };
        let fits = |m: &HmrModule| {
            let Some(old) = held.get(&m.id) else { return false };
            same_but_code(old, m) && !m.code.starts_with("async ") && own_names(&m.code).is_subset(&own_names(&old.code))
        };
        if fresh.is_empty() || !fresh.iter().all(|m| fits(m)) || self.waits.load(Ordering::SeqCst) {
            return false;
        }
        let entries: Vec<String> = fresh.iter().filter(|m| !held.get(&m.id).is_some_and(|old| same_code(old, m))).map(|m| update_entry(m, false)).collect();
        if entries.is_empty() {
            return false;
        }
        for m in fresh {
            held.insert(m.id.clone(), m.clone());
        }
        drop(known);
        *self.gate.0.lock().unwrap() = true;
        self.broadcast(&format!("{{\"type\":\"hmr\",\"modules\":{{{}}},\"removed\":[]}}", entries.join(",")));
        true
    }

    /// Whether the build is a table of modules that pages can update.
    pub fn hmr_active(&self) -> bool {
        self.modules.lock().unwrap().is_some()
    }

    /// The update since the last build (if any change), with the modules, when the build is a table of modules that pages can update, and if so the update since the last build (if any change) and
    /// whether a file is one of its modules.
    pub fn hmr_state(&self) -> Option<(Option<String>, std::collections::HashSet<String>)> {
        self.modules.lock().unwrap().as_ref()?;
        Some((self.update.lock().unwrap().take(), self.known_ids.lock().unwrap().clone()))
    }

    /// Adds files to the published build (they are replaced when the next build is published).
    pub fn add_files(&self, files: Vec<(String, Vec<u8>)>) {
        self.files.lock().unwrap().extend(files);
    }

    /// Lets pages from these origins read the built files and listen for reloads.
    pub fn allow_origins(&self, origins: Vec<String>) {
        *self.cors.lock().unwrap() = origins;
    }

    /// The origin to answer with, when the request comes from one that may read the build.
    fn cors_origin(&self, request: &Request) -> Option<String> {
        let origin = request.headers.iter().find(|(k, _)| k == "origin").map(|(_, v)| v.clone())?;
        let allowed = self.cors.lock().unwrap();
        let host = origin.split("://").nth(1)?.rsplit_once(':').map_or_else(|| origin.split("://").nth(1).unwrap_or(""), |(h, p)| if p.chars().all(|c| c.is_ascii_digit()) { h } else { origin.split("://").nth(1).unwrap_or("") });
        let local = host == "localhost" || host.ends_with(".localhost") || host == "127.0.0.1" || host == "[::1]";
        (allowed.iter().any(|o| o == "*" || *o == origin) || (local && allowed.iter().any(|o| o == "local"))).then_some(origin)
    }

    pub fn style_sheets(&self) -> Vec<String> {
        let mut names: Vec<String> = self.files.lock().unwrap().keys().filter(|n| n.ends_with(".css")).cloned().collect();
        names.sort();
        names
    }

    pub fn set_error(&self, message: &str) {
        *self.last_error.lock().unwrap() = Some(message.to_string());
    }

    /// Sends a JSON message to every page that is listening.
    pub fn broadcast(&self, json: &str) {
        let mut clients = self.clients.lock().unwrap();
        if ["hmr", "css-update", "full-reload"].iter().any(|kind| json.starts_with(&format!("{{\"type\":\"{kind}\""))) {
            self.changes_told.fetch_add(1, Ordering::SeqCst);
        }
        let line = format!("data: {json}\n\n");
        clients.retain_mut(|c| c.write_all(line.as_bytes()).and_then(|()| c.flush()).is_ok());
    }

    pub fn broadcast_error(&self, message: &str) {
        self.set_error(message);
        self.broadcast(&format!("{{\"type\":\"error\",\"message\":{}}}", crate::loader::quote(message)));
    }
}

/// Binds the address and serves in the background. Returns the port.
pub fn start(state: Arc<ServeState>, host: &str, port: u16) -> std::io::Result<u16> {
    let port = bind_and_serve(state.clone(), host, host, port)?;
    configure(&state, port, host);
    Ok(port)
}

/// Serves on the loopback, on a port of its own (0 for any), for the HTTPS proxy to pass requests to; `public_host` is the address people reach the
/// proxy at, which decides what is served (beyond this machine, only `public/`) and which host names are accepted.
pub fn start_behind_proxy(state: Arc<ServeState>, public_host: &str, port: u16) -> std::io::Result<u16> {
    bind_and_serve(state, "127.0.0.1", public_host, port)
}

/// Lets plugins set up the server (`configureServer`) and send messages to pages.
pub fn configure(state: &Arc<ServeState>, port: u16, host: &str) {
    if let Some(plugins) = &state.host {
        let sink_state = state.clone();
        plugins.set_page_sink(Some(Arc::new(move |payload: &str| sink_state.broadcast(payload))));
        match plugins.configure_server(port, host) {
            Ok((has, proxy)) => {
                *state.middlewares.lock().unwrap() = has;
                *state.proxy.lock().unwrap() = proxy.map(Arc::new);
            }
            Err(message) => eprintln!("error: {message}"),
        }
    }
}

fn is_loopback_host(host: &str) -> bool {
    use std::net::ToSocketAddrs;
    host == "localhost" || (host, 0).to_socket_addrs().is_ok_and(|mut a| a.all(|addr| addr.ip().is_loopback()))
}

/// Binds `host:port`. `localhost` is both loopback addresses (127.0.0.1 and ::1) on one port, since a client that names either one
/// must get an answer: the first address the system resolves `localhost` to is not the same everywhere, and `http://127.0.0.1:PORT`
/// would be refused where it is `::1`. A machine without IPv6 simply has the one.
fn bind_listeners(host: &str, port: u16) -> std::io::Result<Vec<TcpListener>> {
    if host != "localhost" {
        return Ok(vec![TcpListener::bind((host, port))?]);
    }
    let taken = |e: &std::io::Error| e.kind() == std::io::ErrorKind::AddrInUse;
    // With any port (0), the one the system gives for the first address may be taken at the second: another is asked for.
    let mut tries = if port == 0 { 20 } else { 1 };
    loop {
        tries -= 1;
        let first = match TcpListener::bind(("127.0.0.1", port)) {
            Ok(listener) => listener,
            // Another program answers there: with the other address alone, which of the two a browser gets would be a matter of luck.
            Err(e) if taken(&e) => return Err(e),
            // No IPv4 loopback: the other one alone, or the original error.
            Err(e) => return TcpListener::bind(("::1", port)).map(|l| vec![l]).map_err(|_| e),
        };
        return match TcpListener::bind(("::1", first.local_addr()?.port())) {
            Ok(second) => Ok(vec![first, second]),
            Err(e) if taken(&e) && tries > 0 => continue,
            Err(e) if taken(&e) => Err(e),
            // No IPv6 loopback.
            Err(_) => Ok(vec![first]),
        };
    }
}

/// An address this process listens at. It stays open when the server there is stopped, for the one that starts at the same address next: who
/// connects in between waits for that one instead of being refused.
struct Port {
    host: String,
    local: std::net::SocketAddr,
    /// The server that answers here now.
    server: Mutex<Arc<ServeState>>,
    changed: std::sync::Condvar,
}

static PORTS: Mutex<Vec<Arc<Port>>> = Mutex::new(Vec::new());

fn bind_and_serve(state: Arc<ServeState>, bind_host: &str, public_host: &str, port: u16) -> std::io::Result<u16> {
    let serve_at = |local: std::net::SocketAddr| {
        *state.exposed.lock().unwrap() = if bind_host == public_host { !local.ip().is_loopback() } else { !is_loopback_host(public_host) };
        *state.bound_host.lock().unwrap() = public_host.to_string();
        local.port()
    };
    let mut ports = PORTS.lock().unwrap();
    for open in ports.iter().filter(|p| p.local.port() == port && p.host == bind_host) {
        let mut server = open.server.lock().unwrap();
        if server.stopped.load(Ordering::SeqCst) {
            let port = serve_at(open.local);
            *server = state.clone();
            open.changed.notify_all();
            return Ok(port);
        }
    }
    let listeners = bind_listeners(bind_host, port)?;
    let local = listeners[0].local_addr()?;
    let port = serve_at(local);
    let open = Arc::new(Port { host: bind_host.to_string(), local, server: Mutex::new(state.clone()), changed: std::sync::Condvar::new() });
    ports.push(open.clone());
    for listener in listeners {
        let open = open.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut server = open.server.lock().unwrap();
                while server.stopped.load(Ordering::SeqCst) {
                    server = open.changed.wait(server).unwrap();
                }
                let state = server.clone();
                drop(server);
                std::thread::spawn(move || {
                    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
                    if let Ok(other) = stream.try_clone() {
                        state.open.lock().unwrap().insert(number, other);
                    }
                    // A server that is stopped closes what is in `open`; this may have come too late for that.
                    if !state.stopped.load(Ordering::SeqCst) {
                        let _ = answer_all(stream, &state);
                    }
                    state.open.lock().unwrap().remove(&number);
                });
            }
        });
    }
    Ok(port)
}

static NUMBER: AtomicU64 = AtomicU64::new(0);

impl ServeState {
    /// Closes every connection, and answers no more. The next server at the same address takes over there (see `Port`), and pages connect again
    /// to that one.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        let open = std::mem::take(&mut *self.open.lock().unwrap());
        let clients = std::mem::take(&mut *self.clients.lock().unwrap());
        for stream in open.into_values().chain(clients) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }
}

const HTTPS: &str = include_str!("serve/https.mjs");

/// The process that speaks TLS for the dev server (see `serve/https.mjs`). It ends when its standard input is closed, so it does not outlive this
/// program; dropping it ends it now, and waits for that, since another may start at the same address.
pub struct HttpsProxy {
    child: std::process::Child,
    _stdin: std::process::ChildStdin,
}

impl Drop for HttpsProxy {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts the proxy on `host:port` (port 0 for any), passing requests to the dev server on the loopback at `upstream`. Returns it and
/// the port it listens on. `cert` and `key` are PEM files; with neither, a self-signed certificate for localhost is made and kept.
pub fn start_https(host: &str, port: u16, upstream: u16, cert: Option<&str>, key: Option<&str>, cwd: &Path) -> Result<(HttpsProxy, u16), String> {
    use std::process::{Command, Stdio};
    let dir = std::env::temp_dir().join(format!("rathkit-https-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos())));
    let file = dir.join("https.mjs");
    {
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&file).and_then(|mut f| f.write_all(HTTPS.as_bytes())).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    }
    let quote = crate::loader::quote;
    let names = if matches!(host, "localhost" | "127.0.0.1" | "::1" | "0.0.0.0" | "::" | "[::]" | "[::1]") { String::new() } else { quote(host) };
    let request = format!(
        "{{\"host\":{},\"port\":{port},\"upstream\":{upstream},\"cert\":{},\"key\":{},\"names\":[{names}]}}",
        quote(host),
        cert.map_or("null".to_string(), |c| quote(&cwd.join(c).to_string_lossy())),
        key.map_or("null".to_string(), |k| quote(&cwd.join(k).to_string_lossy())),
    );
    let spawned = Command::new(std::env::var_os("RATHKIT_NODE").unwrap_or_else(|| "node".into()))
        .arg("--no-warnings")
        .arg(&file)
        .arg(&request)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!("Node.js could not be started ({e}); --https needs it"));
        }
    };
    let stdin = child.stdin.take().ok_or("no stdin")?;
    let mut line = String::new();
    let read = child.stdout.take().map(|out| BufReader::new(out).read_line(&mut line));
    let _ = std::fs::remove_dir_all(&dir);
    if !matches!(read, Some(Ok(n)) if n > 0) {
        let _ = child.kill();
        return Err("the HTTPS proxy did not start (is the certificate readable?)".to_string());
    }
    match line.trim().strip_prefix("listening ").and_then(|p| p.parse::<u16>().ok()) {
        Some(public) => Ok((HttpsProxy { child, _stdin: stdin }, public)),
        None => {
            let _ = child.kill();
            Err(format!("the HTTPS proxy said: {}", line.trim()))
        }
    }
}

struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// One client's connection. Requests are answered one after the other for as long as `keep` stays true.
struct Connection {
    reader: BufReader<TcpStream>,
    stream: TcpStream,
    /// The next request can be read after this one: false when the client closes, or when it is not certain where this request ends.
    keep: bool,
    /// `server.headers` of the config, for the answers of the server's own.
    headers: Vec<(String, String)>,
    /// The request is a `HEAD`: the answer has the headers of one with a body, and no body.
    head: bool,
}

/// How long a connection stays open with nothing asked, in seconds. Clients are told less, so they do not ask on one that is being closed.
const IDLE: u64 = 75;
const IDLE_TOLD: u64 = 60;
const LARGEST_BODY: usize = 16 << 20;

fn read_request(connection: &mut Connection) -> std::io::Result<Option<Request>> {
    let reader = &mut connection.reader;
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else { return Ok(None) };
    let (method, target) = (method.to_string(), target.to_string());
    let mut keep = parts.next() == Some("HTTP/1.1") && parts.next().is_none();
    let mut headers: Vec<(String, String)> = Vec::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            keep = false;
            break;
        }
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            break;
        }
        match trimmed.split_once(':') {
            Some((k, v)) => {
                keep &= !k.is_empty() && !k.contains(|c: char| c.is_ascii_whitespace());
                headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
            }
            None => keep = false,
        }
    }
    let mut lengths = headers.iter().filter(|(k, _)| k == "content-length").map(|(_, v)| v);
    let length = match (lengths.next(), lengths.next()) {
        (None, _) => 0,
        (Some(v), other) => {
            let asked = if v.bytes().all(|b| b.is_ascii_digit()) { v.parse::<usize>().ok() } else { None };
            keep &= other.is_none() && asked.is_some_and(|n| n <= LARGEST_BODY);
            asked.unwrap_or(0).min(LARGEST_BODY)
        }
    };
    keep &= !headers.iter().any(|(k, v)| k == "transfer-encoding" || k == "upgrade" || (k == "connection" && v.split(',').any(|t| t.trim().eq_ignore_ascii_case("close"))));
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    connection.keep = keep;
    connection.head = method == "HEAD";
    Ok(Some(Request { method, target, headers, body }))
}

fn respond(connection: &mut Connection, status: u16, headers: &[(String, String)], body: &[u8]) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        _ => "OK",
    };
    // These have no body, whatever a plugin gives, and a client does not look for one.
    let bodiless = status < 200 || status == 204 || status == 304;
    connection.keep &= status >= 200;
    let mut answer = format!("HTTP/1.1 {status} {reason}\r\n");
    for (k, v) in headers {
        if !["content-length", "transfer-encoding", "connection", "keep-alive"].iter().any(|own| k.eq_ignore_ascii_case(own)) {
            answer.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    for (k, v) in &connection.headers {
        if !headers.iter().any(|(own, _)| own.eq_ignore_ascii_case(k)) {
            answer.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    if !bodiless {
        answer.push_str(&format!("content-length: {}\r\n", body.len()));
    }
    match connection.keep {
        true => answer.push_str(&format!("connection: keep-alive\r\nkeep-alive: timeout={IDLE_TOLD}\r\n\r\n")),
        false => answer.push_str("connection: close\r\n\r\n"),
    }
    let mut answer = answer.into_bytes();
    let body = if bodiless || connection.head { &[][..] } else { body };
    // What is small goes out in one piece.
    let (with, after) = if body.len() <= 64 << 10 { (body, &[][..]) } else { (&[][..], body) };
    answer.extend_from_slice(with);
    connection.stream.write_all(&answer)?;
    connection.stream.write_all(after)
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("wasm") => "application/wasm",
        Some("txt") => "text/plain; charset=utf-8",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        _ => "application/octet-stream",
    }
}

/// A path below `base`, or none if it climbs out or names a hidden file.
fn safe_join(base: &Path, url_path: &str) -> Option<PathBuf> {
    let decoded = percent_decode(url_path);
    let mut out = base.to_path_buf();
    for part in decoded.split('/').filter(|p| !p.is_empty()) {
        if part == ".." || part.starts_with('.') || part.contains('\\') || part.contains('\0') {
            return None;
        }
        out.push(part);
    }
    Some(out)
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Keeps other web sites from using the server through the visitor's browser: the `Host` must be an address or a
/// local name (DNS rebinding comes with a foreign name), and a request that names an `Origin` must come from this server.
fn check_origin(request: &Request, state: &ServeState) -> Result<(), &'static str> {
    let header = |name: &str| request.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let host_of = |value: &str| -> String {
        let value = value.trim();
        match value.strip_prefix('[') {
            Some(rest) => format!("[{}", rest.split(']').next().unwrap_or("")) + "]",
            None => value.rsplit_once(':').map_or(value, |(h, p)| if p.chars().all(|c| c.is_ascii_digit()) { h } else { value }).to_string(),
        }
    };
    if let Some(host) = header("host") {
        let name = host_of(host).to_ascii_lowercase();
        let bound = state.bound_host.lock().unwrap().to_ascii_lowercase();
        let is_address = name.parse::<std::net::IpAddr>().is_ok() || (name.starts_with('[') && name.ends_with(']'));
        let local = name == "localhost" || name.ends_with(".localhost");
        let named = state.settings.allowed_hosts.iter().any(|allowed| {
            let allowed = allowed.to_ascii_lowercase();
            allowed == "*" || allowed == name || allowed.strip_prefix('.').is_some_and(|under| name == under || name.ends_with(&allowed))
        });
        if !(is_address || local || name == bound || named) {
            return Err("Blocked: unexpected Host header");
        }
        if let Some(origin) = header("origin") {
            // A page of another dev server may read what this one built.
            if matches!(request.method.as_str(), "GET" | "HEAD" | "OPTIONS") && state.cors_origin(request).is_some() {
                return Ok(());
            }
            let origin_host = origin.split("://").nth(1).unwrap_or("");
            if origin != "null" && !origin_host.eq_ignore_ascii_case(host.trim()) {
                return Err("Blocked: cross-origin request");
            }
            if origin == "null" {
                return Err("Blocked: cross-origin request");
            }
        }
    }
    Ok(())
}

/// Answers the requests of a connection until one of the two sides has had enough.
fn answer_all(stream: TcpStream, state: &Arc<ServeState>) -> std::io::Result<()> {
    // An answer is written whole: there is nothing to wait for before sending it.
    let _ = stream.set_nodelay(true);
    stream.set_read_timeout(Some(std::time::Duration::from_secs(IDLE)))?;
    let mut connection = Connection { reader: BufReader::new(stream.try_clone()?), stream, keep: false, headers: Vec::new(), head: false };
    while let Some(request) = read_request(&mut connection)? {
        answer(&request, &mut connection, state)?;
        if !connection.keep || state.stopped.load(Ordering::SeqCst) {
            break;
        }
    }
    Ok(())
}

/// Passes a connection to the proxy of the plugin host (`src/plugins/proxy.mjs`): what the client sent so far, then everything either side sends until
/// the target is done. Nothing is held back, so event streams and WebSockets work, and a body of any length goes through.
fn pass_on(request: &Request, connection: &mut Connection, rules: &crate::plugins::ProxyRules) -> std::io::Result<()> {
    connection.keep = false;
    let Ok(mut upstream) = TcpStream::connect(("127.0.0.1", rules.port)) else {
        return respond(connection, 502, &[], b"The proxy is not running");
    };
    let _ = upstream.set_nodelay(true);
    let upgrade = request.headers.iter().any(|(k, _)| k == "upgrade");
    let mut head = format!("{} {} HTTP/1.1\r\n", request.method, request.target);
    for (name, value) in &request.headers {
        // One request a connection, unless it becomes a WebSocket's. The token is the server's to give.
        if name != "x-rathkit-pack-proxy" && (upgrade || name != "connection") {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    if !upgrade {
        head.push_str("connection: close\r\n");
    }
    head.push_str(&format!("x-rathkit-pack-proxy: {}\r\n\r\n", rules.token));
    upstream.write_all(head.as_bytes())?;
    upstream.write_all(&request.body)?;
    // A stream may be silent for longer than a client is waited for.
    connection.stream.set_read_timeout(None)?;
    let mut to = upstream.try_clone()?;
    let (reader, client) = (&mut connection.reader, &mut connection.stream);
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let _ = std::io::copy(reader, &mut to);
            // The client has gone.
            let _ = to.shutdown(std::net::Shutdown::Both);
        });
        let _ = std::io::copy(&mut upstream, client);
        // Ends the other direction too: its thread waits for the client.
        let _ = client.shutdown(std::net::Shutdown::Both);
    });
    Ok(())
}

fn answer(request: &Request, connection: &mut Connection, state: &Arc<ServeState>) -> std::io::Result<()> {
    let here;
    let mut request = request;
    if let Err(reason) = check_origin(request, state) {
        connection.keep = false;
        return respond(connection, 403, &[], reason.as_bytes());
    }
    let mut path = request.target.split('?').next().unwrap_or("");
    connection.headers.clear();
    let cors = state.cors_origin(request);
    let with_cors = |mut headers: Vec<(String, String)>| {
        if let Some(origin) = &cors {
            headers.push(("access-control-allow-origin".into(), origin.clone()));
            headers.push(("vary".into(), "origin".into()));
        }
        headers
    };
    if request.method == "OPTIONS" && cors.is_some() {
        return respond(connection, 204, &with_cors(vec![("access-control-allow-methods".into(), "GET, HEAD, OPTIONS".into()), ("access-control-allow-headers".into(), "*".into()), ("access-control-max-age".into(), "600".into())]), b"");
    }
    match path {
        "/__rathkit/react-refresh.js" if state.refresh_runtime.lock().unwrap().is_some() => {
            let script = state.refresh_runtime.lock().unwrap().clone().unwrap_or_default();
            return respond(connection, 200, &[("content-type".into(), "text/javascript; charset=utf-8".into()), ("cache-control".into(), "no-store".into())], script.as_bytes());
        }
        "/__rathkit/client.js" => {
            let client = if state.settings.no_overlay { CLIENT.replacen("const overlays = true;", "const overlays = false;", 1) } else { CLIENT.to_string() };
            return respond(connection, 200, &[("content-type".into(), "text/javascript; charset=utf-8".into()), ("cache-control".into(), "no-store".into())], client.as_bytes());
        }
        "/__rathkit/events" => {
            // The connection is the page's from here on, for what is sent to all of them.
            connection.keep = false;
            let mut stream = connection.stream.try_clone()?;
            // A page that stops reading must not hold up every broadcast.
            stream.set_write_timeout(Some(std::time::Duration::from_secs(2)))?;
            let allow = match &cors {
                Some(origin) => format!("access-control-allow-origin: {origin}\r\nvary: origin\r\n"),
                None => String::new(),
            };
            stream.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\n{allow}connection: keep-alive\r\n\r\n").as_bytes())?;
            // (No change is told between this answer and the page's place in the list.)
            let mut clients = state.clients.lock().unwrap();
            let made_with = request.target.split_once("?at=").and_then(|(_, at)| at.parse::<usize>().ok());
            let has_missed = made_with.is_some_and(|at| at < state.changes_told.load(Ordering::SeqCst));
            let first = match state.last_error.lock().unwrap().clone() {
                Some(message) => format!("data: {{\"type\":\"connected\"}}\n\ndata: {{\"type\":\"error\",\"message\":{}}}\n\n", crate::loader::quote(&message)),
                None if has_missed => "data: {\"type\":\"connected\"}\n\ndata: {\"type\":\"full-reload\"}\n\n".to_string(),
                None => "data: {\"type\":\"connected\"}\n\n".to_string(),
            };
            stream.write_all(first.as_bytes())?;
            stream.flush()?;
            clients.push(stream);
            return Ok(());
        }
        // A page whose html the server in front has, and has had the plugins change. One with a script that is not built here is not for us.
        "/__rathkit/page" if request.method == "POST" && state.settings.behind.is_some() => {
            let name = request.target.split_once('?').map_or("", |(_, name)| name);
            let file = state.cwd.join(percent_decode(name).trim_start_matches('/'));
            let html = String::from_utf8_lossy(&request.body);
            let folder = file.parent().unwrap_or(&state.cwd);
            state.wait_for_files();
            if !builds_all(&html, folder, state) {
                return respond(connection, 404, &[], b"");
            }
            return respond(connection, 200, &[("content-type".into(), "text/html; charset=utf-8".into())], prepare_page(&html, folder, state, false).as_bytes());
        }
        "/__rathkit/send" if request.method == "POST" => {
            if let Some(host) = &state.host {
                let _ = host.page_message(&String::from_utf8_lossy(&request.body));
            }
            return respond(connection, 204, &[], b"");
        }
        _ => {}
    }
    // Plugins' middlewares come first, as in Vite. A request for a WebSocket is not one of theirs.
    let upgrade = request.headers.iter().any(|(k, _)| k == "upgrade");
    if !upgrade && *state.middlewares.lock().unwrap() {
        if let Some(host) = &state.host {
            if let Ok(Some((status, headers, body))) = host.serve_request(&request.method, &request.target, &request.headers, &request.body) {
                return respond(connection, status, &headers, &body);
            }
        }
    }
    // (In a statement of its own: the lock would be held for as long as the request is passed on.)
    let rules = state.proxy.lock().unwrap().clone();
    if let (Some(rules), Some(host)) = (rules, &state.host) {
        use crate::plugins::ProxyDecision;
        let decision = match rules.ask {
            true => host.proxy_decision(&request.method, &request.target, &request.headers, &request.body).unwrap_or(ProxyDecision::None),
            false if rules.prefixes.iter().any(|p| request.target.starts_with(p.as_str())) => ProxyDecision::Pass,
            false => ProxyDecision::None,
        };
        match decision {
            ProxyDecision::Pass => return pass_on(request, connection, &rules),
            ProxyDecision::Answer(status, headers, body) => return respond(connection, status, &headers, &body),
            // (`bypass` gave the address of something that is here, such as `/index.html` for a page.)
            ProxyDecision::Here(url) if url != request.target => {
                here = Request { method: request.method.clone(), target: url, headers: request.headers.clone(), body: Vec::new() };
                request = &here;
                path = here.target.split('?').next().unwrap_or("");
            }
            ProxyDecision::Here(_) | ProxyDecision::None => {}
        }
    }
    connection.headers.clone_from(&state.settings.headers);
    // An origin that is named may read all the server has, as in Vite. (Pages of other local servers, for module federation: what was built.)
    if let Some(origin) = cors.as_ref().filter(|origin| state.cors.lock().unwrap().iter().any(|o| o == "*" || o == *origin)) {
        connection.headers.extend([("access-control-allow-origin".to_string(), origin.clone()), ("vary".to_string(), "origin".to_string())]);
    }
    if request.method != "GET" && request.method != "HEAD" {
        return respond(connection, 404, &[], b"Not found");
    }
    let name = path.trim_start_matches('/');
    // An output file.
    state.wait_for_files();
    let found = state.files.lock().unwrap().get(name).cloned();
    let found = match found {
        None if state.ask_for_map(name) => state.files.lock().unwrap().get(name).cloned(),
        other => other,
    };
    if state.settings.behind.is_some() {
        return match found {
            Some(bytes) => respond(connection, 200, &[("content-type".into(), content_type(name).into()), ("cache-control".into(), "no-store".into())], &bytes),
            None => respond(connection, 404, &[], b""),
        };
    }
    // A page that a plugin made (`HtmlWebpackPlugin`, Rsbuild) is prepared as any other: `/`, `/about.html`, `/about`.
    let opened = request.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("accept") && v.contains("text/html"));
    let made = |name: String| state.files.lock().unwrap().get(&name).cloned().map(|bytes| (name, bytes));
    let page = match name {
        _ if name.is_empty() || name.ends_with('/') => made(format!("{name}index.html")),
        _ if name.ends_with(".html") => found.clone().map(|bytes| (name.to_string(), bytes)),
        _ if opened && found.is_none() => made(format!("{name}.html")),
        _ => None,
    };
    if let Some((file, bytes)) = page {
        return respond_page(connection, state, &String::from_utf8_lossy(&bytes), &state.cwd.join(file), path, true);
    }
    if let Some(bytes) = found {
        return respond(connection, 200, &with_cors(vec![("content-type".into(), content_type(name).into()), ("cache-control".into(), "no-store".into())]), &bytes);
    }
    // A page: the project's own, or one made for the entries.
    let is_page = name.is_empty() || name.ends_with('/') || name.ends_with(".html");
    let index = state.cwd.join("index.html");
    if name.is_empty() && !state.pages.is_empty() && !state.pages.contains(&index) {
        // The page is somewhere else, and what it names is relative to where it is.
        let place = state.pages[0].strip_prefix(&state.cwd).map(|p| p.to_string_lossy().replace('\\', "/"));
        if let Ok(place) = place {
            let place = place.strip_suffix("index.html").unwrap_or(&place);
            return respond(connection, 302, &[("location".into(), format!("/{}", percent_encoded(place))), ("cache-control".into(), "no-store".into())], b"");
        }
    }
    if is_page {
        let file = if name.is_empty() || name.ends_with('/') { format!("{name}index.html") } else { name.to_string() };
        let html = match safe_join(&state.cwd, &file).and_then(|p| std::fs::read_to_string(&p).ok().map(|text| (text, p))) {
            Some(found) => Some(found),
            None if name.is_empty() => Some((default_page(state), index.clone())),
            None => None,
        };
        if let Some((html, file)) = html {
            return respond_page(connection, state, &html, &file, path, false);
        }
    }
    // Files from `public/`, then from the project.
    let exposed = *state.exposed.lock().unwrap();
    let mut bases: Vec<PathBuf> = state.settings.public_dirs.clone().unwrap_or_else(|| vec![state.cwd.join("public")]);
    if !exposed {
        bases.push(state.cwd.clone());
    }
    for base in bases {
        if let Some(file) = safe_join(&base, path) {
            // Dependencies and the project's own configuration are not for pages.
            // Parts of the path, whatever the separator (a backslash on Windows).
            let relative = file.strip_prefix(&state.cwd).unwrap_or(&file).to_string_lossy().replace('\\', "/");
            let private = relative.split('/').any(|part| part == "node_modules") || relative.starts_with("rathkit.config.") || relative == "package.json" || relative == "Cargo.toml";
            // Nor are certificates and keys (what starts with a dot, such as `.env`, is not found at all).
            let extension = file.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            let private = private || (base == state.cwd && ["crt", "pem", "key", "p12", "pfx", "cer", "der"].contains(&extension.as_str()));
            if file.is_file() && !private {
                if let Ok(bytes) = std::fs::read(&file) {
                    return respond(connection, 200, &[("content-type".into(), content_type(name).into()), ("cache-control".into(), "no-store".into())], &bytes);
                }
            }
        }
    }
    // An address that is no file, opened in a browser: the page's own script decides what is shown there (a router), as with Vite.
    if opened && !name.rsplit('/').next().unwrap_or("").contains('.') {
        if let Some((file, bytes)) = made("index.html".to_string()).filter(|_| state.pages.is_empty()) {
            return respond_page(connection, state, &String::from_utf8_lossy(&bytes), &state.cwd.join(file), path, true);
        }
        let page = state.pages.first().unwrap_or(&index);
        if let Ok(html) = std::fs::read_to_string(page) {
            return respond_page(connection, state, &html, page, path, false);
        }
    }
    respond(connection, 404, &[], b"Not found")
}

/// Answers with a page of the project, `file`, for the address `path`. One that a plugin `made` names its scripts and sheets itself.
fn respond_page(connection: &mut Connection, state: &ServeState, html: &str, file: &Path, path: &str, made: bool) -> std::io::Result<()> {
    let transformed = state.host.as_ref().and_then(|host| host.transform_index_html(html, path).ok());
    let page = prepare_page(transformed.as_deref().unwrap_or(html), file.parent().unwrap_or(&state.cwd), state, made);
    respond(connection, 200, &[("content-type".into(), "text/html; charset=utf-8".into()), ("cache-control".into(), "no-store".into())], page.as_bytes())
}

/// A path as it is written in an address.
fn percent_encoded(path: &str) -> String {
    path.bytes().map(|b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// A page for entries that come with none: their script, their style sheets and the reload client.
fn default_page(state: &ServeState) -> String {
    let entries = state.entries.lock().unwrap().clone();
    let mut head = String::from("<meta charset=\"utf-8\">\n");
    for sheet in state.style_sheets() {
        head.push_str(&format!("<link rel=\"stylesheet\" href=\"/{sheet}\">\n"));
    }
    let mut body = String::from("<div id=\"app\"></div>\n<div id=\"root\"></div>\n");
    for (_, file) in &entries {
        if file.ends_with(".js") || file.ends_with(".mjs") {
            body.push_str(&format!("<script type=\"module\" src=\"/{file}\"></script>\n"));
        }
    }
    format!("<!doctype html>\n<html>\n<head>\n{head}</head>\n<body>\n{body}</body>\n</html>\n")
}

/// Whether every module script of the project's that a page names is built.
fn builds_all(html: &str, page_dir: &Path, state: &ServeState) -> bool {
    let real_path = |p: &Path| std::fs::canonicalize(p).ok();
    let built: Vec<PathBuf> = state.entries.lock().unwrap().iter().filter_map(|(entry, _)| real_path(entry)).collect();
    crate::html::module_scripts(html).iter().filter_map(|script| real_path(&crate::html::target(&script.src, page_dir, &state.cwd))).all(|file| built.contains(&file))
}

/// Points an html file's scripts at the built files, and adds the style sheets and the reload client.
fn prepare_page(html: &str, page_dir: &Path, state: &ServeState, made: bool) -> String {
    let entries = state.entries.lock().unwrap().clone();
    let base = state.settings.behind.as_deref().unwrap_or("/");
    let mut out = html.to_string();
    // What the page names, from where the page is. A style sheet that is built is among those added below, so its own tag goes.
    let real_path = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let built: Vec<(PathBuf, &String)> = entries.iter().map(|(entry, file)| (real_path(entry), file)).collect();
    let find = |src: &str| {
        let wanted = real_path(&crate::html::target(src, page_dir, &state.cwd));
        built.iter().find(|(entry, _)| *entry == wanted).map(|(_, file)| *file)
    };
    let scripts = crate::html::module_scripts(&out).into_iter().filter_map(|s| find(&s.src).map(|file| (s.start, s.end, format!("{base}{file}"))));
    let sheets = crate::html::style_sheets(&out).into_iter().filter(|s| find(&s.src).is_some()).map(|s| (s.tag_start, s.tag_end, String::new()));
    let mut edits: Vec<(usize, usize, String)> = scripts.chain(sheets).collect();
    edits.sort_by_key(|(start, _, _)| std::cmp::Reverse(*start));
    for (start, end, text) in edits {
        out.replace_range(start..end, &text);
    }
    // `<script type="module" src="/src/main.ts">` names an entry; the built file replaces it.
    for (entry, file) in &entries {
        // The project's folder and the entry may be written differently (Windows short names, a symlinked folder): compare the real ones.
        let real = |p: &std::path::Path| std::fs::canonicalize(p).map(|c| crate::resolve::without_verbatim_prefix(&c)).unwrap_or_else(|_| p.to_path_buf());
        let relative = entry.strip_prefix(&state.cwd).map(|r| r.to_path_buf()).or_else(|_| real(entry).strip_prefix(real(&state.cwd)).map(|r| r.to_path_buf())).unwrap_or_else(|_| entry.clone()).to_string_lossy().replace('\\', "/");
        let relative = relative.trim_start_matches("./").to_string();
        for needle in [format!("/{relative}"), format!("./{relative}"), relative.clone()] {
            for quote in ['"', '\''] {
                out = out.replace(&format!("src={quote}{needle}{quote}"), &format!("src={quote}{base}{file}{quote}"));
            }
        }
    }
    let refresh = state.refresh_runtime.lock().unwrap().is_some();
    // Vite's plugin for React begins the page with a script that imports its runtime from Vite's server. The one below stands for it; without it,
    // what the plugin puts around a component still finds its two functions.
    if let Some(at) = out.find("\"/@react-refresh\"") {
        if let (Some(start), Some(end)) = (out[..at].rfind("<script"), out[at..].find("</script>")) {
            let stand_in = if refresh { "" } else { "<script>window.$RefreshReg$ = () => {}; window.$RefreshSig$ = () => (type) => type;</script>" };
            out.replace_range(start..at + end + "</script>".len(), stand_in);
        }
    }
    let mut extra = String::new();
    for sheet in state.style_sheets().into_iter().filter(|_| !made) {
        if !out.contains(&format!("{base}{sheet}")) {
            extra.push_str(&format!("<link rel=\"stylesheet\" href=\"{base}{sheet}\">\n"));
        }
    }
    if refresh {
        extra.push_str(&format!("<script src=\"{base}__rathkit/react-refresh.js\"></script>\n"));
    }
    extra.push_str(&format!("<script type=\"module\" src=\"{base}__rathkit/client.js?at={}\"></script>\n", state.changes_told.load(Ordering::SeqCst)));
    match out.to_ascii_lowercase().find("</head>") {
        Some(at) => out.insert_str(at, &extra),
        None => out = format!("{extra}{out}"),
    }
    out
}
