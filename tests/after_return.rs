//! What comes after a statement that always leaves (`if (!DEV) return;` in a finished program) goes, with all that only it uses.

use std::process::Command;

/// The output for `main.js` with `heavy.js` and `env.js` beside it, plain and minified; both print what the sources print.
fn build(name: &str, main: &str) -> [String; 2] {
    let dir = std::env::temp_dir().join(format!("rkp-after-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in [("package.json", "{ \"type\": \"module\" }"), ("main.js", main), ("heavy.js", "export const heavy = (...all) => 'HEAVY' + all;\n"), ("env.js", "export const DEV = false, PROD = true;\n"), ("old.cjs", OLD)] {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let said = |file: &str| {
        let run = Command::new("node").current_dir(&dir).arg(file).output().expect("node starts");
        assert!(run.status.success(), "{name} {file}: {}\n{}", String::from_utf8_lossy(&run.stderr), std::fs::read_to_string(dir.join(file)).unwrap());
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

/// Not strict: a function declared in a block is a name of the whole function.
const OLD: &str = "exports.run = function () { if (true) { return typeof late; } { function late() { return 'HEAVY'; } } };\n";
const TOP: &str = "import { heavy } from './heavy.js'; import { DEV, PROD } from './env.js';\n";

#[test]
fn what_never_runs_uses_nothing() {
    let cases = [
        "const f = () => { if (!DEV) return 1; return heavy(2); }; console.log(f());",
        "const f = () => { if (PROD) { console.log(1); return; } const x = heavy(2); console.log(x); }; f();",
        // Functions and variables that only the rest refers to go with it.
        "const f = (a) => { if (PROD) { return a; } var late = a; run(); function run() { late = heavy(late); return late; } return run; }; console.log(f(3));",
        "const f = (a) => { if (DEV) { a++; } else { throw a; } heavy(a); }; try { f(3) } catch (e) { console.log(e) }",
        "for (const a of [1, 2]) { if (!DEV) { console.log(a); continue; } heavy(a); }",
        "const f = (a) => { switch (a) { case 1: if (PROD) return 'one'; heavy(1); default: return 'other'; } }; console.log(f(1), f(2));",
        "const f = (a) => { return a; heavy(a); }; console.log(f(3));",
        "const f = (a) => { if (a) { return 1; } else { return 2; } heavy(a); }; console.log(f(3), f(0));",
    ];
    for (i, main) in cases.iter().enumerate() {
        for out in build(&format!("gone{i}"), &format!("{TOP}{main}\n")) {
            assert!(!out.contains("HEAVY"), "{main}: {out}");
        }
    }
}

#[test]
fn what_is_there_before_it_is_reached_stays() {
    let cases = [
        // A function is there from the start of the block, and so is the name of a `var`.
        "const f = () => { if (PROD) return late(1); function late(a) { return heavy(a); } }; console.log(f());",
        "const f = () => { const g = () => late(2); if (PROD) return g(); function late(a) { return heavy(a); } }; console.log(f());",
        "var x = 'outer'; const f = () => { x = 'inner'; if (PROD) return heavy(x); var x = 1; }; console.log(f(), x);",
        "var x = 'outer'; const f = () => { if (PROD) return heavy(typeof x); for (var x = 1; x < 2; x++) {} }; console.log(f(), x);",
        // Not every way leaves, or it leaves something else.
        "const f = (a) => { if (a) return 1; return heavy(2); }; console.log(f(0));",
        "const f = (a) => { if (DEV) return 1; return heavy(2); }; console.log(f(0));",
        "const f = (a) => { out: { if (PROD) break out; } return heavy(2); }; console.log(f(0));",
        "const f = (a) => { for (;;) { if (PROD) break; } return heavy(2); }; console.log(f(0));",
        "const f = (a) => { const g = () => { return 1; }; return heavy(g()); }; console.log(f(0));",
        "const f = (a) => { try { return 1; } finally { console.log(heavy(2)); } }; console.log(f(0));",
        "const f = (a) => { switch (a) { case 1: if (PROD) break; case 2: return 2; } return heavy(3); }; console.log(f(1));",
        "const f = (a) => { switch (a) { case 1: return () => late(1); case 2: function late(b) { return heavy(b); } } }; console.log(f(1)());",
        "const f = () => { if (PROD) return eval('typeof late') + heavy(1); var late = 1; function g() {} }; console.log(f());",
        "import old from './old.cjs'; console.log(old.run());",
    ];
    for (i, main) in cases.iter().enumerate() {
        for out in build(&format!("kept{i}"), &format!("{TOP}{main}\n")) {
            assert!(out.contains("HEAVY"), "{main}: {out}");
        }
    }
}

#[test]
fn output_that_is_read_ends_at_the_return() {
    let [plain, _] = build("layout", &format!("{TOP}export function check(a) {{\n\tif (!DEV) return a;\n\n\t// Compare.\n\tif (a) heavy(a);\n\n\theavy(2);\n}}\nconsole.log(check(1));\n"));
    assert!(plain.contains("function check(a) {\n\treturn a;\n}"), "{plain}");
}
