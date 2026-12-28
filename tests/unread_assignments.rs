//! What is put into a variable of a module that nothing reads is left out, with all that only it uses.

use std::process::Command;

/// The output for `m.js` (used by `main`), plain and minified; both print what the sources print.
fn build(name: &str, module: &str, main: &str) -> [String; 2] {
    let dir = std::env::temp_dir().join(format!("rkp-unread-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in [("package.json", "{ \"type\": \"module\" }"), ("m.js", module), ("main.js", main), ("heavy.js", "export const heavy = (...all) => 'HEAVY' + all;\n")] {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let said = |file: &str| {
        let run = Command::new("node").current_dir(&dir).arg(file).output().expect("node starts");
        (String::from_utf8_lossy(&run.stdout).into_owned(), run.status.code())
    };
    let outs = [&[][..], &["--minify"]].map(|flags| {
        let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--outfile", "out.js"]).args(flags).output().unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        assert_eq!(said("out.js"), said("main.js"), "{name} {flags:?}");
        std::fs::read_to_string(dir.join("out.js")).unwrap()
    });
    let _ = std::fs::remove_dir_all(&dir);
    outs
}

#[test]
fn an_unread_variable_goes_with_what_it_is_given() {
    let module = "import { heavy } from './heavy.js';
        export let encode = () => { throw new Error('early'); };
        export let Element, Plain;
        if (typeof HTMLElement === 'function') { Element = class extends HTMLElement { run() { return heavy('element'); } }; }
        if (typeof Map === 'function') Plain = class { run() { return heavy('plain'); } };
        var early; early = () => heavy('top');
        export function init(x) { encode = (data) => heavy(data, x); if (x) encode = null; else encode = () => heavy(); return x; }\n";
    for out in build("goes", module, "import { init } from './m.js'; console.log(init(1), init(0));\n") {
        assert!(!out.contains("HEAVY") && !out.contains("HTMLElement {") && !out.contains("extends"), "{out}");
    }
}

#[test]
fn what_is_read_or_does_something_stays() {
    let cases = [
        // Read by another function, by another module, by its own `typeof`, through a second assignment, or as the value of the assignment.
        ("read", "import { heavy } from './heavy.js'; let f = () => 'first'; export const init = () => { f = () => heavy('f'); }; export const call = () => f();\n", "import { init, call } from './m.js'; console.log(call()); init(); console.log(call());\n"),
        ("live", "import { heavy } from './heavy.js'; export let f; export const init = () => { f = heavy('f'); f = [f, heavy]; };\n", "import { init, f } from './m.js'; init(); console.log(f[0], f[1]('x'));\n"),
        ("typeof", "import { heavy } from './heavy.js'; let f; export const init = () => { f = () => heavy('f'); return typeof f; };\n", "import { init } from './m.js'; console.log(init());\nimport { heavy } from './heavy.js'; console.log(heavy(1));\n"),
        ("chain", "import { heavy } from './heavy.js'; let a, b; export const init = () => { a = b = heavy('f'); return b; };\n", "import { init } from './m.js'; console.log(init());\n"),
        ("space", "import { heavy } from './heavy.js'; export let f; export const init = () => { f = () => heavy('f'); };\n", "import * as m from './m.js'; m.init(); const all = m; console.log(Object.keys(all).join(), all.f());\n"),
        // The value does something: a call, a getter that may run, a global that may not be there.
        ("call", "import { heavy } from './heavy.js'; let f; const say = (x) => { console.log(heavy(x)); return x; }; export const init = () => { f = say('said'); };\n", "import { init } from './m.js'; init();\n"),
        ("getter", "import { heavy } from './heavy.js'; let f; const o = { get p() { console.log(heavy('got')); return 1; } }; export const init = () => { f = o.p; };\n", "import { init } from './m.js'; init();\n"),
    ];
    for (name, module, main) in cases {
        for out in build(name, module, main) {
            assert!(out.contains("HEAVY"), "{name}: {out}");
        }
    }
    // These throw, and must go on doing so.
    for (name, module) in [
        ("missing", "let F; export const init = () => { F = class extends NotThere {}; };\n"),
        ("other", "let F; export const init = () => { if (typeof Map === 'function') F = class extends NotThere {}; };\n"),
        ("nested", "let F; export const init = () => { if (typeof NotThere === 'function') { F = 1; } else F = class extends NotThere {}; };\n"),
        ("constant", "const F = 1; export const init = () => { F = 2; };\n"),
        ("early", "try { F = 2; } catch (e) { console.log(e.name); } let F; export const init = () => {};\n"),
    ] {
        build(name, module, "import { init } from './m.js'; try { init(); console.log('no'); } catch (e) { console.log(e.name); }\n");
    }
}

/// An assignment in a function nothing calls does not count, though what it is given to is read (Vue's `registerRuntimeCompiler`).
#[test]
fn an_assignment_that_never_runs_uses_nothing() {
    let module = "import { heavy } from './heavy.js';
        let install, table = {};
        export function register(x) { install = () => heavy(x); table.entry = heavy; }
        export function start() { if (install) install(); return Object.keys(table).join() + typeof install; }\n";
    for out in build("never", module, "import { start } from './m.js'; console.log(start());\n") {
        assert!(!out.contains("HEAVY"), "{out}");
    }
    for out in build("runs", module, "import { start, register } from './m.js'; console.log(start()); register(2); console.log(start());\n") {
        assert!(out.contains("HEAVY"), "{out}");
    }
}

/// The same in a module that is loaded whole, by `import()` or `require`: what stays has its variable (`start_hydrating` of Svelte 4).
#[test]
fn a_module_loaded_whole_keeps_no_assignment_without_its_variable() {
    let modules = [
        ("let", "let flag = false; const start = () => { flag = true; }; export const init = (x) => { if (x) { start(); } flag = false; return x; };\n"),
        ("var", "var flag; function start() { flag = 'on'; } export function init(x) { if (x) start(); else flag = null; return x; }\n"),
        ("top", "let flag = 0; flag = 1; flag = 2; export const init = (x) => { flag = x; return x; };\n"),
        ("property", "function Old() {} Old.made = 1; export const init = (x) => { Old.last = 'x'; return x; };\n"),
        ("class", "let F; if (typeof Map === 'function') { F = class extends Map {}; } export const init = (x) => x;\n"),
        ("read", "let flag = 0; export const init = (x) => { flag = x + 1; return x; }; export const last = () => flag;\n"),
    ];
    let loads = [
        ("import", "import('./m.js').then((m) => console.log(m.init(1), m.init(0), m.last?.()));\n"),
        ("require", "const m = require('./m.js'); console.log(m.init(1), m.init(0), m.last?.());\n"),
        ("escapes", "import * as m from './m.js'; const all = [m]; console.log(all[0].init(1), all[0].init(0), all[0].last?.());\n"),
    ];
    for (name, module) in modules {
        for (load, main) in loads {
            let dir = std::env::temp_dir().join(format!("rkp-whole-{}-{name}-{load}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            for (file, text) in [("package.json", "{ \"type\": \"module\" }"), ("m.js", module), ("main.js", main)] {
                std::fs::write(dir.join(file), text).unwrap();
            }
            for flags in [&["--splitting"][..], &["--splitting", "--minify"], &[], &["--minify"]] {
                let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--outdir", "out"]).args(flags).output().unwrap();
                assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
                let file = if flags.contains(&"--splitting") { "out/main.js" } else { "out/bundle.js" };
                let run = Command::new("node").current_dir(&dir).arg(file).output().expect("node starts");
                let said = String::from_utf8_lossy(&run.stdout).into_owned();
                let expected = if name == "read" { "1 0 1\n" } else { "1 0 undefined\n" };
                assert_eq!(said, expected, "{name} {load} {flags:?}: {}", String::from_utf8_lossy(&run.stderr));
                let _ = std::fs::remove_dir_all(dir.join("out"));
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
