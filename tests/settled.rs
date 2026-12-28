//! A variable that only statements left out of the bundle would change is its first value (see `frozen::settle`). Each program prints what Node prints
//! for its sources, and a rebuild writes what a build from nothing writes.

use rathkit_pack::bundle::{self, Options};
use rathkit_pack::graph::{GraphOptions, ModuleCache};
use rathkit_pack::{link, shake};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

/// As in Svelte: `current` is set by functions that are called behind a flag, and in `cross`, which is used behind it.
const STATE: &str = "export let current = null;\nexport function push(v) { const before = current; current = v; return before; }\nexport function pop(v) { current = v; }\n";
const FLAG: &str = "export let flag = false;\nexport function enable() { flag = true; }\n";
const USES: &str = "import { current, push, pop } from './state.js';\nimport { flag } from './flag.js';\n\
    export function cross(e) { const before = push(e.r); try { return text(e.t); } finally { pop(before); } }\n\
    export function text(t) { return current ? current.createText(t) : 'dom:' + t; }\n\
    export function run(e) { const before = flag ? push(e.r) : null; try { return text(e.t); } finally { if (flag) pop(before); } }\n\
    export function mount(e) { return flag && e.r ? cross(e) : run(e); }\n";
const R: &str = "const r = { createText: (t) => 'custom:' + t };\n";

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rkp-settled-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    for (file, text) in [("state.js", STATE), ("flag.js", FLAG), ("uses.js", USES)] {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let ring = "import { early } from './ring2.js';\nexport let w = null;\nexport const off = false;\nexport var late = true;\nexport function set(v) { w = v; }\nconsole.log(early);\n";
    let ring2 = "import { w, off, late, set } from './ring.js';\nexport const early = late ? 'late' : 'early';\nexport const use = () => (w || off ? 'createText' : 'none' + late);\nexport const unused = () => set(1);\n";
    std::fs::write(dir.join("ring.js"), ring).unwrap();
    std::fs::write(dir.join("ring2.js"), ring2).unwrap();
    dir.canonicalize().unwrap()
}

fn node(dir: &Path, file: &str) -> String {
    let ran = Command::new("node").current_dir(dir).arg(file).output().unwrap();
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
    String::from_utf8_lossy(&ran.stdout).trim().to_string()
}

#[test]
fn a_variable_is_constant_only_when_nothing_in_the_bundle_changes_it() {
    if Command::new("node").arg("--version").output().is_err() {
        return;
    }
    let dir = scratch("constant");
    // Whether the output still has the custom way.
    for (main, custom) in [
        ("import { mount } from './uses.js'; console.log(mount({ t: 1 }));".to_string(), false),
        ("import * as uses from './uses.js'; console.log(uses.mount({ t: 1 }));".to_string(), false),
        (format!("import {{ mount }} from './uses.js'; import {{ enable }} from './flag.js'; {R} console.log(mount({{ t: 1, r }})); enable(); console.log(mount({{ t: 2, r }}), mount({{ t: 3 }}));"), true),
        (format!("import {{ mount, cross }} from './uses.js'; {R} console.log(mount({{ t: 1, r }}), cross({{ t: 2, r }}));"), true),
        (format!("import {{ text }} from './uses.js'; import {{ push }} from './state.js'; {R} console.log(text(1)); push(r); console.log(text(2));"), true),
        (format!("import {{ text }} from './uses.js'; import * as state from './state.js'; {R} const name = 'push'; console.log(text(1)); state[name](r); console.log(text(2));"), true),
        // Modules that import each other, with a `let`, a `const` and a `var` (which can be read before it has its value).
        ("import './ring.js'; import { use } from './ring2.js'; console.log(use());".into(), false),
        // In the entry: a statement, a method, a loop, a function that is called or handed on, and one that is not.
        ("export let w = null; w = { x: 1 }; const use = () => (w ? 'createText' + w.x : 'none'); console.log(use());".into(), true),
        ("let w = null; class K { go() { w = { x: 1 }; } } const use = () => (w ? 'createText' + w.x : 'none'); console.log(use()); new K().go(); console.log(use()); export {};".into(), true),
        ("let w = null; class K { go() { w = { x: 1 }; } } const use = () => (w ? 'createText' + w.x : 'none'); console.log(use()); export {};".into(), false),
        ("let w; for (w of [{ x: 1 }]); const use = () => (w ? 'createText' + w.x : 'none'); console.log(use()); export {};".into(), true),
        ("let w; [w] = [{ x: 1 }]; const use = () => (w ? 'createText' + w.x : 'none'); console.log(use()); export {};".into(), true),
        ("let w = false; const set = () => { w = true; }; const use = () => (w ? 'createText' : 'none'); [1].forEach(set); console.log(use()); export {};".into(), true),
        ("let w = false; const set = () => { w = true; }; const other = () => set(); const use = () => (w ? 'createText' : 'none'); console.log(use()); export {};".into(), false),
        ("let w = false; const set = /* @__PURE__ */ (() => { w = true; return 1; })(); const use = () => (w ? 'createText' : 'none'); console.log(typeof use()); export {};".into(), false),
        // Each is changed only where the other is set, by functions that are used: neither is taken to be constant on the word of the other.
        ("let a = false, b = false; const f = () => { if (b) a = true; }; const g = () => { if (a) b = true; }; const h = () => { b = true; }; f(); g(); console.log(a, b); h(); f(); console.log(a ? 'createText' : 'none', b); export {};".into(), true),
    ] {
        std::fs::write(dir.join("main.js"), &main).unwrap();
        let expected = node(&dir, "main.js");
        for args in [&[][..], &["--minify"], &["--minify", "--format=cjs"], &["--no-treeshake"]] {
            let built = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--outfile", if args.len() == 2 { "out.cjs" } else { "out.js" }]).args(args).output().unwrap();
            assert!(built.status.success(), "{main}: {}", String::from_utf8_lossy(&built.stderr));
            let out = if args.len() == 2 { "out.cjs" } else { "out.js" };
            assert_eq!(node(&dir, out), expected, "{main} {args:?}");
            if args.first() == Some(&"--minify") {
                let text = std::fs::read_to_string(dir.join(out)).unwrap();
                assert_eq!(text.contains("createText"), custom, "{main}: {text}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn write(dir: &Path, name: &str, text: &str, tick: u64) {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + tick)).unwrap();
}

fn build(dir: &Path, cache: Option<Arc<ModuleCache>>) -> String {
    let keep = cache.is_some();
    let graph = rathkit_pack::graph::build(dir, &["main.js".to_string()], &GraphOptions { cache: cache.clone(), ..GraphOptions::default() });
    assert!(!graph.has_errors(), "{:?}", graph.diagnostics.iter().map(|d| d.message.clone()).collect::<Vec<_>>());
    let linked = link::link(&graph);
    let shaken = shake::shake(&graph, &linked);
    let output = bundle::bundle(&graph, &linked, &shaken, &Options { keep_scans: keep, ..Options::default() }).unwrap_or_else(|d| panic!("{:?}", d.iter().map(|d| d.message.clone()).collect::<Vec<_>>()));
    if let Some(cache) = cache {
        cache.store(graph);
    }
    output.into_code()
}

#[test]
fn a_rebuild_knows_when_something_changes_the_variable_after_all() {
    let dir = scratch("rebuild");
    let main = "import { mount } from './uses.js';\nconsole.log(mount({ t: 1 }));\n";
    let enabled = "import { mount } from './uses.js';\nimport { enable } from './flag.js';\nenable();\nconsole.log(mount({ t: 1 }));\n";
    write(&dir, "main.js", main, 1);
    write(&dir, "other.js", "export const other = 1;\n", 1);
    let named = rathkit_pack::graph::build(&dir, &["main.js".to_string()], &GraphOptions::default()).modules[0].path.clone();
    let cache = Arc::new(ModuleCache::default());
    cache.reuse_resolutions(true);
    cache.changes_are_known(None);
    assert!(!build(&dir, Some(cache.clone())).contains("createText"));
    let steps: [(&str, String, bool); 9] = [
        ("uses.js", USES.replace("'dom:'", "'page:'"), false),
        ("main.js", main.replace("t: 1", "t: 2"), false),
        ("state.js", format!("{STATE}push(null);\n"), true),
        ("state.js", STATE.to_string(), false),
        ("uses.js", USES.replace("flag && e.r", "e.r"), true),
        ("uses.js", USES.to_string(), false),
        ("main.js", enabled.to_string(), true),
        ("main.js", main.to_string(), false),
        ("flag.js", FLAG.replace("false", "true"), true),
    ];
    for (tick, (file, text, custom)) in steps.into_iter().enumerate() {
        write(&dir, file, &text, tick as u64 + 2);
        cache.changes_are_known(Some(HashSet::from([named.with_file_name(file)])));
        let warm = build(&dir, Some(cache.clone()));
        cache.changes_are_known(None);
        assert_eq!(warm, build(&dir, None), "step {tick}: a rebuild differs from a build from nothing");
        assert_eq!(warm.contains("createText"), custom, "step {tick}: {warm}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
