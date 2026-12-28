//! A `let` or `const` that nothing assigns after its declaration decides what is used, in any scope: `let invalid = false` in a component that never
//! sets it.

use std::process::Command;

/// The output for `main.js` with `heavy.js` beside it, plain and minified; both print what the sources print.
fn build(name: &str, main: &str) -> [String; 2] {
    let dir = std::env::temp_dir().join(format!("rkp-locals-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in [("package.json", "{ \"type\": \"module\" }"), ("main.js", main), ("heavy.js", "export const heavy = (...all) => 'HEAVY' + all;\n")] {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let said = |file: &str| {
        let run = Command::new("node").current_dir(&dir).arg(file).output().expect("node starts");
        assert!(run.status.success(), "{name} {file}: {}", String::from_utf8_lossy(&run.stderr));
        String::from_utf8_lossy(&run.stdout).into_owned()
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

const TOP: &str = "import { heavy } from './heavy.js';\n";

#[test]
fn a_variable_nothing_assigns_is_its_value() {
    let cases = [
        "const f = () => { let bad = false; const show = (go) => { if (bad) go(heavy); }; show(console.log); return bad; }; console.log(f());",
        "function f() { let timer; const stop = () => { if (timer) heavy(timer); }; stop(); return typeof timer; } console.log(f());",
        "const f = (a) => { const on = null; for (let i = 0; i < a; i++) { if (on !== null) heavy(i); } return on ?? a; }; console.log(f(2));",
        "const DEBUG = false; const f = () => { if (DEBUG) heavy(1); return DEBUG; }; console.log(f());",
        "class A { #x = 1; get() { const off = !0; return off ? this.#x : heavy(1); } } console.log(new A().get());",
    ];
    for (i, main) in cases.iter().enumerate() {
        for out in build(&format!("gone{i}"), &format!("{TOP}{main}\n")) {
            assert!(!out.contains("HEAVY"), "{main}: {out}");
        }
    }
}

#[test]
fn a_variable_that_changes_is_not() {
    let cases = [
        "const f = () => { let bad = false; const set = () => { bad = true; }; set(); return bad ? heavy(1) : 2; }; console.log(f());",
        "const f = () => { let n; n ??= 1; return n ? heavy(1) : 2; }; console.log(f());",
        "for (let x of [0, 1]) { if (x) console.log(heavy(x)); }",
        "for (const x in { a: 1 }) { if (x) console.log(heavy(x)); }",
        "for (let i; !i; i = 1) { console.log(i); const g = () => i; setTimeout(() => { if (g()) console.log(heavy(1)); }); }",
        "const f = () => { let [a] = [1], { b } = { b: 2 }; return a && b ? heavy(1) : 2; }; console.log(f());",
        "const f = (bad) => { { let bad = false; if (bad) console.log(1); } return bad ? heavy(1) : 2; }; console.log(f(1));",
        "const f = () => { let bad = false; eval('bad = true'); return bad ? heavy(1) : 2; }; console.log(f());",
        "const f = () => { let bad = false; [bad] = [true]; return bad ? heavy(1) : 2; }; console.log(f());",
        "var late = () => (on ? heavy(1) : 2); var on = false; console.log(late()); on = true; console.log(late());",
        "export let on = false; export const go = () => { on = true; }; go(); console.log(on ? heavy(1) : 2);",
    ];
    for (i, main) in cases.iter().enumerate() {
        for out in build(&format!("kept{i}"), &format!("{TOP}{main}\n")) {
            assert!(out.contains("HEAVY"), "{main}: {out}");
        }
    }
}
