//! The hot update made from the changed file alone: it must be what the whole build makes, and be refused when the file alone
//! cannot tell.

use rathkit_pack::bundle::{HmrModule, Options, hot_module};
use rathkit_pack::graph::{GraphOptions, build};
use rathkit_pack::serve::ServeState;
use std::path::PathBuf;
use std::sync::Arc;

struct Project {
    dir: PathBuf,
    state: Arc<ServeState>,
}

fn options() -> Options {
    Options { hmr: true, ..Options::default() }
}

fn full(dir: &std::path::Path) -> Vec<Arc<HmrModule>> {
    let graph = build(dir, &["main.ts".to_string()], &GraphOptions::default());
    assert!(!graph.has_errors(), "{:?}", graph.diagnostics.iter().map(|d| &d.message).collect::<Vec<_>>());
    let linked = rathkit_pack::link::link(&graph);
    let shaken = rathkit_pack::shake::keep_everything(&graph);
    rathkit_pack::bundle::bundle(&graph, &linked, &shaken, &options()).ok().expect("builds").hmr.expect("modules")
}

const FILES: &[(&str, &str)] = &[
    ("main.ts", "import './app';\n"),
    ("app.tsx", "import def, { a, b } from './dep';\nimport * as ns from './dep';\nimport legacy from './old.cjs';\nimport data from './data.json';\nexport { a as again } from './dep';\nexport * from './more';\nenum Color { Red, Green }\nexport class Box { size = 1; #n = 2; get n() { return this.#n; } }\nexport const view = () => <div id=\"x\">{a}{b}{def}{ns.a}{legacy}{data.k}{Color.Green}</div>;\nexport default function run() { return import('./more').then((m) => m.c); }\nif (import.meta.hot) import.meta.hot.accept('./dep', () => {});\nconsole.log(import.meta.url);\n"),
    ("dep.ts", "export const a: number = 1;\nexport const b = 2;\nexport default 3;\n"),
    ("more.ts", "export const c = 4;\n"),
    ("old.cjs", "module.exports = 5;\n"),
    ("data.json", "{\"k\": 6}\n"),
    ("style.css", "a { color: red }\n"),
];

fn project(name: &str, replace: &[(&str, &str)]) -> Project {
    let dir = std::env::temp_dir().join(format!("rkp-hot-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("node_modules/react")).unwrap();
    std::fs::write(dir.join("node_modules/react/jsx-runtime.js"), "export const jsx = () => 0;\nexport const jsxs = jsx;\n").unwrap();
    for (file, text) in FILES {
        let text = replace.iter().find(|(f, _)| f == file).map_or(*text, |(_, t)| *t);
        std::fs::write(dir.join(file), text).unwrap();
    }
    // As the build names files (Windows: no `\\?\` prefix).
    let dir = rathkit_pack::resolve::without_verbatim_prefix(&std::fs::canonicalize(&dir).unwrap());
    let state = ServeState::new(dir.clone(), None, Vec::new());
    state.publish_modules(&full(&dir));
    Project { dir, state }
}

impl Project {
    fn early(&self, file: &str) -> Option<Arc<HmrModule>> {
        hot_module(&self.dir, &self.dir.join(file), &GraphOptions::default(), &options(), &|p| self.state.module_is_esm(p))
    }

    /// Writes the file; the early module and whether it is sent.
    fn change(&self, file: &str, text: &str) -> (Option<Arc<HmrModule>>, bool) {
        std::fs::write(self.dir.join(file), text).unwrap();
        let early = self.early(file);
        let sent = early.as_ref().is_some_and(|m| self.state.send_ahead(std::slice::from_ref(m)));
        (early, sent)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn source(file: &str) -> &'static str {
    FILES.iter().find(|(f, _)| *f == file).unwrap().1
}

#[test]
fn what_is_sent_ahead_is_what_the_build_makes() {
    let p = project("same", &[]);
    let edits = [
        ("app.tsx", format!("{}globalThis.edit = 1;\n", source("app.tsx"))),
        ("app.tsx", source("app.tsx").replace("id=\"x\"", "id=\"y\"")),
        ("app.tsx", source("app.tsx").replace("get n() { return this.#n; }", "get n() { return this.#n + a; }")),
        ("dep.ts", "export const a: number = 10;\nexport const b = a + 2;\nexport default 3;\n".to_string()),
    ];
    for (file, text) in edits {
        let (early, sent) = p.change(file, &text);
        let early = early.expect("made from the file");
        assert!(sent, "{file} was not sent ahead:\n{}", early.code);
        let built = full(&p.dir);
        let same = built.iter().find(|m| m.id == early.id).expect("in the build");
        assert_eq!(early.code, same.code);
        assert_eq!((&early.deps, &early.specs, &early.shape), (&same.deps, &same.specs, &same.shape));
        p.state.publish_modules(&built);
    }
}

#[test]
fn a_change_the_file_alone_cannot_tell_waits_for_the_build() {
    let dep = source("dep.ts");
    let cases = [
        ("a new import", "dep.ts", format!("import {{ c }} from './more';\n{dep}globalThis.c = c;\n")),
        ("a new export", "dep.ts", format!("{dep}export const d = 1;\n")),
        ("an export gone", "dep.ts", dep.replace("export const b = 2;\n", "")),
        ("top-level await", "dep.ts", format!("{dep}await 0;\n")),
        ("a syntax error", "dep.ts", "export const = ;\n".to_string()),
        ("an import of nothing", "dep.ts", format!("import './gone';\n{dep}")),
        ("a style sheet", "style.css", "a { color: blue }\n".to_string()),
        ("CommonJS", "old.cjs", "module.exports = 50;\n".to_string()),
        ("JSON", "data.json", "{\"k\": 60}\n".to_string()),
    ];
    for (n, (what, file, text)) in cases.into_iter().enumerate() {
        let p = project(&format!("wait{n}"), &[]);
        assert!(!p.change(file, &text).1, "{what} was sent ahead");
    }
}

#[test]
fn nothing_is_sent_ahead_when_a_module_of_the_program_waits() {
    let p = project("tla", &[("more.ts", "await 0;\nexport const c = 4;\n")]);
    let (_, sent) = p.change("dep.ts", "export const a: number = 7;\nexport const b = 2;\nexport default 3;\n");
    assert!(!sent);
}

#[test]
fn a_file_saved_with_the_same_content_is_left_to_the_build() {
    let p = project("unchanged", &[]);
    assert!(!p.change("dep.ts", source("dep.ts")).1);
}

#[test]
fn with_react_refresh_what_is_sent_ahead_is_what_the_build_makes() {
    let component = "import { jsx } from 'react/jsx-runtime';\nimport { useState } from './hooks';\nexport function Counter() { const [n, set] = useState(0); return <b onClick={() => set(n + 1)}>{n}</b>; }\nexport default function App() { return <Counter />; }\n";
    let dir = std::env::temp_dir().join(format!("rkp-hot-refresh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("node_modules/react")).unwrap();
    let dir = rathkit_pack::resolve::without_verbatim_prefix(&std::fs::canonicalize(&dir).unwrap());
    std::fs::write(dir.join("node_modules/react/jsx-runtime.js"), "export const jsx = () => 0;\nexport const jsxs = jsx;\n").unwrap();
    std::fs::write(dir.join("hooks.ts"), "export const useState = (v: number) => [v, () => 0];\n").unwrap();
    std::fs::write(dir.join("main.ts"), "import './view';\n").unwrap();
    std::fs::write(dir.join("view.tsx"), component).unwrap();
    let options = Options { hmr: true, react_refresh: true, ..Options::default() };
    let built = || {
        let graph = build(&dir, &["main.ts".to_string()], &GraphOptions::default());
        let linked = rathkit_pack::link::link(&graph);
        let shaken = rathkit_pack::shake::keep_everything(&graph);
        rathkit_pack::bundle::bundle(&graph, &linked, &shaken, &options).ok().expect("builds").hmr.expect("modules")
    };
    let state = ServeState::new(dir.clone(), None, Vec::new());
    state.publish_modules(&built());
    // A change of the markup, then of the hooks a component calls (which changes its refresh signature).
    for text in [component.replace("{n}</b>", "{n}!</b>"), component.replace("useState(0);", "useState(0); useState(1);")] {
        std::fs::write(dir.join("view.tsx"), &text).unwrap();
        let early = hot_module(&dir, &dir.join("view.tsx"), &GraphOptions::default(), &options, &|p| state.module_is_esm(p)).expect("made from the file");
        assert!(early.refresh, "a component module registers with refresh");
        assert!(state.send_ahead(std::slice::from_ref(&early)), "not sent ahead:\n{}", early.code);
        let after = built();
        assert_eq!(early.code, after.iter().find(|m| m.id == early.id).expect("in the build").code);
        state.publish_modules(&after);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Without a source map each module is scanned and written alone; with one, all are scanned first. The code is the same, also when a module
/// waits, when a class or a JSON file is among them, and when the modules were kept from the build before.
#[test]
fn modules_written_alone_are_what_the_whole_build_writes() {
    use rathkit_pack::bundle::SourceMapMode;
    let waits: &[(&str, &str)] = &[("more.ts", "export const c = await Promise.resolve(4);\nfor await (const x of [1]) console.log(x);\n")];
    let classes: &[(&str, &str)] = &[("dep.ts", "export class A { #x = 1; static s = 2; get x() { return this.#x; } }\nexport const a = new A().x, b = 2;\nexport default class { }\n")];
    for (name, replace) in [("alone", &[][..]), ("alone-waits", waits), ("alone-class", classes)] {
        let p = project(name, replace);
        let graph = build(&p.dir, &["main.ts".to_string()], &GraphOptions::default());
        assert!(!graph.has_errors());
        let linked = rathkit_pack::link::link(&graph);
        let shaken = rathkit_pack::shake::keep_everything(&graph);
        let code = |sourcemap, keep_scans| {
            let options = Options { sourcemap, keep_scans, ..options() };
            let output = rathkit_pack::bundle::bundle(&graph, &linked, &shaken, &options).ok().expect("builds");
            let text = output.files[0].code.clone();
            text.split("\n//# sourceMappingURL=").next().unwrap().trim_end().to_string()
        };
        let whole = code(SourceMapMode::Linked, false);
        assert!(whole.contains("__r.def("));
        assert_eq!(whole.contains("await __r.w("), name == "alone-waits", "{whole}");
        for _ in 0..2 {
            assert!(code(SourceMapMode::None, true) == whole, "{name}: not the same code");
        }
    }
}
