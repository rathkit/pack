//! The modules of a program one by one, in the form Vite's module runner takes them: for Vitest under `rkp exec`.
//!
//! The runner runs the text of a module in a function that is given `__vite_ssr_import__` and its like. An import is a call of that, waited
//! for; what the module exports is told with a getter for each name; and an imported name is read from the object the import gave, so that
//! it is live, and a mock can stand in for it. A module's text is what the table of `--hmr` has (`registry.rs`): nothing is renamed, shaken or minified.
//!
//! Only modules that are sure to mean the same as they do from Vite are given. The others are left out, and Vite makes those.

use super::registry::member;
use super::*;
use crate::module::ExportSource;

/// What stands before and after the number of an import in the name of its object: Vite's own, which Vitest knows in messages.
const IMPORT: (&str, &str) = ("__vite_ssr_import_", "__");

/// A module for the runner.
pub struct RunnerModule {
    pub path: std::path::PathBuf,
    pub code: String,
    /// Its source map, as JSON.
    pub map: String,
    /// The text it was made from, when the map does not have it: nothing of a module that only passes on names is in its code.
    pub source: Option<String>,
    /// The modules it imports, in order.
    pub deps: Vec<Dep>,
    /// Those of `import()`.
    pub dynamic: Vec<Dep>,
}

/// An imported module, as it is named in the code between the quotes.
#[derive(Clone, PartialEq, Eq)]
pub struct Dep {
    pub name: String,
    /// As the module names it.
    pub specifier: String,
}

/// What stands for `import.meta.env`.
pub(super) const META_ENV: &str = "Object.assign(globalThis.__vitest_worker__?.metaEnv ?? __vite_ssr_import_meta__.env)";

/// Whether a module uses something of `import.meta` that Vite or Vitest replaces (`glob`, `hot`, `vitest`).
fn is_left_to_vite(code: &str) -> bool {
    let known = |rest: &str| rest.starts_with(".env)") || [".url", ".dirname", ".filename"].iter().any(|name| rest.strip_prefix(name).is_some_and(|r| !r.starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == '$')));
    code.split("__vite_ssr_import_meta__").skip(1).any(|rest| !known(rest))
}

/// The files that are scripts. (The others are modules only after a plugin of Vite's.)
const SCRIPTS: [&str; 8] = ["ts", "tsx", "js", "jsx", "mjs", "mts", "cjs", "cts"];

/// What the modules' text may use of the bundler, each with the name it goes by.
const HELPERS: [(&str, &str); 8] = [
    ("__decorate(", HELPER_DECORATE),
    ("__metadata(", HELPER_METADATA),
    ("__esDecorate(", HELPER_STD_DECORATORS),
    ("__spread", HELPER_SPREAD),
    ("__privateAdd(", HELPER_CLASS_PRIVATE),
    ("__async(", HELPER_ASYNC),
    ("__forAwait(", HELPER_FOR_AWAIT),
    ("__asyncGenerator(", HELPER_ASYNC_GEN),
];

/// The modules that the files of `entries` need, those included, and the files that are left to Vite.
pub fn runner_modules(cwd: &std::path::Path, entries: &[String], graph_options: &crate::graph::GraphOptions, target: crate::target::Target) -> (Vec<RunnerModule>, Vec<std::path::PathBuf>) {
    let graph = crate::graph::build(cwd, entries, graph_options);
    let linked = crate::link::link(&graph);
    let shaken = crate::shake::keep_everything(&graph);
    let options = Options { hmr: true, runner: true, preserve_root: Some(cwd.to_path_buf()), sourcemap: SourceMapMode::External, sources_content: true, target, ..Options::default() };
    let mut bundler = prepare(&graph, &linked, &shaken, &options);
    let modules = match bundler.emit(&options) {
        Ok(Emitted::Modules(modules)) => modules,
        _ => Vec::new(),
    };
    let given: HashSet<&std::path::Path> = modules.iter().map(|m| m.path.as_path()).collect();
    let others = graph.modules.iter().map(|m| m.path.as_path()).filter(|p| !given.contains(p)).map(std::path::Path::to_path_buf).collect();
    (modules, others)
}

/// A file as Vite names it: from the project's folder on, or with `/@fs/` and its whole path.
fn address(path: &std::path::Path, root: &std::path::Path) -> String {
    let (rest, before) = path.strip_prefix(root).map_or((path, "/@fs/"), |rest| (rest, "/"));
    format!("{before}{}", rest.to_string_lossy().replace('\\', "/").trim_start_matches('/'))
}

/// Answers `rkp --runner-modules`: `request` is JSON with the project's folder (`root`), the files to begin with (`entries`), and what Vite's
/// configuration says (`alias`, `define`, `conditions`, `jsx`, `target`). A line of JSON for each module.
pub fn answer(request: &str) -> Result<String, String> {
    use crate::json::Json;
    let request = Json::parse(request).map_err(|e| e.to_string())?;
    fn of<'a>(json: &'a Json, name: &str) -> Option<&'a Json> {
        if let Json::Object(entries) = json { entries.iter().find(|(k, _)| k == name).map(|(_, v)| v) } else { None }
    }
    let field = |name: &str| of(&request, name);
    let texts = |name: &str| match field(name) {
        Some(Json::Array(items)) => items.iter().filter_map(|i| if let Json::String(s) = i { Some(s.clone()) } else { None }).collect(),
        _ => Vec::new(),
    };
    let pairs = |name: &str| match field(name) {
        Some(Json::Object(entries)) => entries.iter().filter_map(|(k, v)| if let Json::String(s) = v { Some((k.clone(), s.clone())) } else { None }).collect(),
        _ => Vec::new(),
    };
    let Some(Json::String(root)) = field("root") else { return Err("no root".to_string()) };
    let root = std::path::PathBuf::from(root);
    let mut options = crate::graph::GraphOptions { packages_external: true, node_builtins: true, ..Default::default() };
    if let Some(config) = crate::tsconfig::TsConfig::find(&crate::resolve::RealFs::new(), &root) {
        config.apply(&mut options);
    }
    // (Vite does not read `paths` and `baseUrl`.)
    options.resolve.base_url = None;
    options.resolve.alias = pairs("alias").into_iter().map(|(pattern, target)| crate::resolve::Alias { pattern, replacements: vec![target], exact_only: false }).collect();
    if let Some(jsx) = field("jsx") {
        let own = &mut options.jsx;
        for (name, to) in [("importSource", &mut own.import_source), ("factory", &mut own.factory), ("fragment", &mut own.fragment)] {
            if let Some(Json::String(text)) = of(jsx, name) {
                *to = text.clone();
            }
        }
        if let Some(Json::String(runtime)) = of(jsx, "runtime") {
            own.automatic = runtime == "automatic";
        }
        own.dev = of(jsx, "dev") == Some(&Json::Bool(true));
    }
    options.resolve.conditions.extend(texts("conditions"));
    for (key, value) in pairs("define") {
        options.defines.add(crate::define::Define::parse(&key, &value)?);
    }
    let target = match field("target") {
        Some(Json::String(names)) if !names.is_empty() => crate::target::Target::parse(names)?,
        _ => crate::target::Target::ESNEXT,
    };
    let mut out = String::new();
    let (modules, others) = runner_modules(&root, &texts("entries"), &options, target);
    for file in others {
        let _ = write!(out, "{{\"file\":{}}}\n", json_string(&file.to_string_lossy()));
    }
    for m in modules {
        let list = |deps: &[Dep]| deps.iter().map(|d| format!("[{},{}]", json_string(&d.name), json_string(&d.specifier))).collect::<Vec<_>>().join(",");
        let source = m.source.as_ref().map_or(String::new(), |s| format!("\"source\":{},", json_string(s)));
        let _ = write!(out, "{{\"file\":{},\"code\":{},\"map\":{},{source}\"deps\":[{}],\"dynamicDeps\":[{}]}}\n", json_string(&m.path.to_string_lossy()), json_string(&m.code), m.map.trim_end(), list(&m.deps), list(&m.dynamic));
    }
    Ok(out)
}

impl Bundler<'_> {
    /// The object of import number `n` is called `{0}{n}{1}`.
    pub(super) fn import_name(&self) -> (&'static str, &'static str) {
        if self.runner { IMPORT } else { ("__rki", "") }
    }

    fn runner_dep(&self, module: &Module, index: usize) -> Option<Dep> {
        let specifier = module.record.requests[index].specifier.clone();
        match &module.edges[index] {
            // (`./a.svg?raw` and its like are for Vite's plugins.)
            _ if module.record.requests[index].specifier.contains('?') => None,
            Edge::Module(target) => Some(Dep { name: address(&self.graph.module(*target).path, self.preserve_root.as_deref()?), specifier }),
            Edge::External(name) => Some(Dep { name: name.clone(), specifier }),
            Edge::Unresolved | Edge::Unasked => None,
        }
    }

    pub(super) fn runner_dynamic(&self, module: &Module, index: usize) -> Option<String> {
        Some(format!("__vite_ssr_dynamic_import__({})", json_string(&self.runner_dep(module, index)?.name)))
    }

    /// The lines for what a module exports, then its imports in order. `None` when one of them was not found.
    fn runner_header(&self, module: &Module) -> Option<String> {
        let parsed = module.parsed.as_ref()?;
        let mut header = String::new();
        let mut asked: Vec<Vec<&str>> = vec![Vec::new(); module.record.requests.len()];
        fn name_of(name: &ImportName) -> Option<&str> {
            match name {
                ImportName::Default => Some("default"),
                ImportName::Named(n) => Some(n),
                ImportName::Namespace => None,
            }
        }
        for import in &module.record.imports {
            asked[import.request].extend(name_of(&import.name));
        }
        for export in &module.record.exports {
            let imported = |request: usize, name: &ImportName| format!("{}{request}{}{}", IMPORT.0, IMPORT.1, member(name));
            let value = match &export.source {
                ExportSource::Local(sym) => match module.record.imports.iter().find(|i| i.local == *sym) {
                    Some(import) => imported(import.request, &import.name),
                    None => parsed.ast.atom(parsed.semantic.symbol(*sym).name).to_string(),
                },
                ExportSource::DefaultValue(_) => "__rkd".to_string(),
                ExportSource::Indirect { request, name } => {
                    asked[*request].extend(name_of(name));
                    imported(*request, name)
                }
            };
            let _ = write!(header, "__vite_ssr_exportName__({}, () => {{ try {{ return {value} }} catch {{}} }});\n", json_string(&export.exported));
        }
        for (index, request) in module.record.requests.iter().enumerate() {
            match request.kind {
                RequestKind::Static => {
                    let from = json_string(&self.runner_dep(module, index)?.name);
                    let names = asked[index].iter().map(|n| json_string(n)).collect::<Vec<_>>().join(",");
                    let told = if names.is_empty() { String::new() } else { format!(", {{\"importedNames\":[{names}]}}") };
                    let _ = write!(header, "const {}{index}{} = await __vite_ssr_import__({from}{told});\n", IMPORT.0, IMPORT.1);
                }
                RequestKind::Dynamic => {
                    self.runner_dep(module, index)?;
                }
                _ => return None,
            }
        }
        for index in &module.record.star_exports {
            let _ = write!(header, "__vite_ssr_exportAll__({}{index}{});\n", IMPORT.0, IMPORT.1);
        }
        Some(header)
    }

    /// The text of a module, with the marks of the source map in it.
    fn runner_text(&self, module: &Module, names: &Names) -> Option<String> {
        let Some(Code::Registry(code, _)) = self.code.get(&module.id) else { return None };
        let is_script = module.path.extension().is_some_and(|e| SCRIPTS.iter().any(|s| e == *s));
        if !self.included(module.id) || module.kind != ModuleKind::Esm || !is_script {
            return None;
        }
        // `import(name)`: what Vite makes of a name that is worked out depends on the files that are there.
        let ast = &module.parsed.as_ref()?.ast;
        let is_text = |n: NodeId| matches!(ast[n].kind, NodeKind::Str(_));
        if crate::compress::walk(ast).order.iter().any(|&n| matches!(ast[n].kind, NodeKind::ImportCall { source, .. } if !is_text(source))) {
            return None;
        }
        let header = self.runner_header(module)?;
        let temps: Vec<&str> = self.temps.iter().filter(|(m, _)| *m == module.id).map(|(_, n)| n.as_str()).collect();
        let mut text = if temps.is_empty() { header } else { format!("{header}var {};\n", temps.join(", ")) };
        for stmt in &code.stmts {
            text.push_str(&self.render_stmt(module.id, stmt, names));
            text.push('\n');
        }
        for (name, helper) in HELPERS {
            if text.contains(name) {
                text.insert_str(0, helper);
            }
        }
        Some(text)
    }

    fn runner_module(&self, module: &Module, text: String, marks: &[Mark], options: &Options) -> Option<RunnerModule> {
        let code_is_all_ours = self.tags.strip(&text).len() == text.len();
        let file = self.finish_chunk(0, text, crate::minify::Layout::default(), options, &options.minify, marks).ok()?;
        if is_left_to_vite(&file.code) {
            return None;
        }
        let (mut deps, mut dynamic): (Vec<Dep>, Vec<Dep>) = (Vec::new(), Vec::new());
        for (index, request) in module.record.requests.iter().enumerate() {
            let list = if request.kind == RequestKind::Dynamic { &mut dynamic } else { &mut deps };
            let dep = self.runner_dep(module, index)?;
            list.push(dep);
        }
        let source = code_is_all_ours.then(|| module.source.to_string());
        Some(RunnerModule { path: module.path.to_path_buf(), code: file.code, map: file.map?, source, deps, dynamic })
    }

    /// The modules for the runner. One with an error in it is left out: Vite says what is wrong.
    pub(super) fn run_runner(&mut self, options: &Options) -> Vec<RunnerModule> {
        let errors = std::mem::take(&mut self.errors);
        if std::env::var_os("RATHKIT_PLUGIN_DEBUG").is_some_and(|v| v == "1") {
            errors.iter().for_each(|e| eprintln!("runner: {:?}: {}", e.file, e.message));
        }
        if errors.iter().any(|e| e.file.is_none()) {
            return Vec::new();
        }
        let wrong: HashSet<&std::path::Path> = errors.iter().filter_map(|e| e.file.as_deref()).collect();
        self.plan = self.single_plan();
        let names = self.registry_names();
        let this = &*self;
        let modules = &self.graph.modules;
        let texts = crate::par::map(modules.len(), |i| if wrong.contains(modules[i].path.as_path()) { None } else { this.runner_text(&modules[i], &names).map(std::sync::Mutex::new) });
        // (The marks are made as the text is.)
        let marks = self.marks.take();
        let this = &*self;
        crate::par::map(modules.len(), |i| this.runner_module(&modules[i], std::mem::take(&mut *texts[i].as_ref()?.lock().unwrap()), &marks, options)).into_iter().flatten().collect()
    }
}
