//! Generators and async functions for `--target es5`, as they are written in code without semicolons, and a `"use strict"` inside a function
//! of a script that is compiled alone.

use std::process::Command;

const PROGRAM: &str = r#"
function f(files) { var name, n = []; for (name in files) n.push(name); for (name of [1, 2]) n.push(name); return n }
console.log(f({ a: 1 }).join());
async function g(h) { for (const d of [1]) { let result; try { result = await h(d); } catch (e) { result = e } console.log(result); } }
g(async (x) => x + 1);
function u(files) { for (name in files) console.log(name); var name }
u({ q: 1 });
var HOP = (o, k) => k in o; function x1(files) { for (var name in files) if (HOP(files, name)) { console.log(name); } }
x1({ a: 1 });
function y(files) { for (var name in files) { ((n) => console.log(n, name))(1); setTimeout(() => name) } }
y({ b: 1 });
async function z(files) { for (var name in files) if (HOP(files, name)) { await 1; console.log(name) } for (var q of [1]) await q; for (let w in files) { await 1; console.log(w) } }
z({ c: 1 });
function k(files, name) { switch (1) { case 1: for (name in files) console.log(name); for (let name in files) console.log(name) } }
k({ d: 1 });
function* gg(files) { for (var name in files) if (HOP(files, name)) yield name; var i; for (i in files) yield i }
console.log([...gg({ e: 1 })].join());
"#;

#[test]
fn machines_without_semicolons() {
    let dir = std::env::temp_dir().join(format!("rkp-machines-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.js"), PROGRAM).unwrap();
    std::fs::write(dir.join("own.cjs"), PROGRAM).unwrap();
    std::fs::write(dir.join("strict.cjs"), "var strict = (function () {\n  'use strict';\n  return this === undefined;\n})(), sloppy = (function () { return this === undefined })();\nconsole.log(strict, sloppy);\n").unwrap();
    let node = |file: &str| {
        let ran = Command::new("node").current_dir(&dir).arg(file).output().unwrap();
        assert!(ran.status.success(), "{file}: {}\n{}", String::from_utf8_lossy(&ran.stderr), std::fs::read_to_string(dir.join(file)).unwrap());
        String::from_utf8_lossy(&ran.stdout).to_string()
    };
    let build = |file: &str, args: &[&str]| {
        let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", file, "--outfile", "o.cjs"]).args(args).env("RATHKIT_CACHE", "off").output().unwrap();
        assert!(run.status.success(), "{args:?}: {}", String::from_utf8_lossy(&run.stderr));
        node("o.cjs")
    };
    let want = node("own.cjs");
    for args in [&["--format=cjs", "--target=es5"][..], &["--format=cjs", "--target=es5", "--minify"]] {
        assert_eq!(build("a.js", args), want, "{args:?}");
    }
    for args in [&["--no-bundle", "--minify-syntax"][..], &["--no-bundle", "--minify"], &["--format=cjs", "--minify"]] {
        assert_eq!(build("strict.cjs", args), "true false\n", "{args:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
