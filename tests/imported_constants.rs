//! A constant that a module imports decides what the module uses: `if (DEV) { report() }` does not keep `report` when `DEV` is `false`.

use std::process::Command;

/// The output for `m.js` (used by `main`; there is an `env.js` too), plain and minified; both print what the sources print.
fn build(name: &str, module: &str, main: &str) -> [String; 2] {
    let dir = std::env::temp_dir().join(format!("rkp-imported-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in [("package.json", "{ \"type\": \"module\" }"), ("m.js", module), ("main.js", main), ("heavy.js", "export const heavy = (...all) => 'HEAVY' + all;\n"), ("false.js", "export default false;\n"), ("env.js", ENV)] {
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

const ENV: &str = "export { default as BROWSER } from './false.js'; export const DEV = process.env.NODE_ENV === 'none'; export let NOTHING = null, changed = false; export const flip = () => { changed = true; };\n";

#[test]
fn a_branch_that_never_runs_uses_nothing() {
    let cases = [
        "import { BROWSER } from './env.js'; import { heavy } from './heavy.js'; export const run = () => { if (BROWSER) { heavy(1); } return 2; };\n",
        "import { NOTHING } from './env.js'; import { heavy } from './heavy.js'; export const run = () => (NOTHING ? heavy(1) : 2);\n",
        "import off from './false.js'; import { heavy } from './heavy.js'; export function run() { if (!off) return 2; else return heavy(1); }\n",
        "import { BROWSER as B } from './env.js'; import { heavy } from './heavy.js'; let f; const set = () => { f = heavy; }; export const run = () => { B && set(); return typeof f; };\n",
    ];
    for (i, module) in cases.iter().enumerate() {
        for out in build(&format!("dead{i}"), module, "import { run } from './m.js'; console.log(run());\n") {
            assert!(!out.contains("HEAVY"), "{out}");
        }
    }
}

#[test]
fn what_can_be_something_else_stays() {
    let run = "import { run } from './m.js'; console.log(run());\n";
    let cases = [
        // Assigned later; a name of the function that hides the constant; one that the constant's module gets from this one.
        ("later", "import { changed, flip } from './env.js'; import { heavy } from './heavy.js'; export const run = () => { flip(); return changed ? heavy(1) : 2; };\n", run),
        ("hidden", "import { BROWSER } from './env.js'; import { heavy } from './heavy.js'; const go = (BROWSER) => (BROWSER ? heavy(1) : 2); export const run = () => go(1) + go(BROWSER);\n", run),
        ("cycle", "import { early } from './main.js'; import { heavy } from './heavy.js'; export const run = () => (early ? 1 : heavy(2)); export const now = typeof run;\n", "import { run } from './m.js'; export var early = false; console.log(run());\n"),
    ];
    for (name, module, main) in cases {
        for out in build(name, module, main) {
            assert!(out.contains("HEAVY"), "{name}: {out}");
        }
    }
}

/// What the constant decided may leave a parameter unread: the function is still written where it is called.
#[test]
fn an_argument_nothing_reads_is_left_out() {
    let module = "import { BROWSER } from './env.js'; let context = null; function push(fn) { context = { p: context }; if (BROWSER) { context.fn = fn; } }
        export class R { child(f) { f(this); } run(e, t) { push(t); this.child(() => push); return JSON.stringify(context); } }\n";
    let [_, minified] = build("argument", module, "import { R } from './m.js'; const r = new R(); console.log(r.run(1, 2), r.run(3, 4));\n");
    assert!(!minified.contains(".fn"), "{minified}");
    let module = "let context = null; function push(fn) { context = { p: context }; context.q = 1; } export class R { run(e, t) { push(t); return JSON.stringify(context); } }\n";
    let [_, minified] = build("once", module, "import { R } from './m.js'; const r = new R(); console.log(r.run(1, 2), r.run(3, 4));\n");
    assert!(!minified.contains("=>"), "{minified}");
}
