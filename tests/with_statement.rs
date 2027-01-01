//! Inside `with (o)` a name is looked up in `o` first, as it is written. So what a `with` can see keeps its name and its place, as for a direct `eval`.
//! And a script that starts with `"use strict"` does so when it is compiled by itself.

use std::process::Command;

const PROGRAM: &str = r#"function f(o, longName) { with (o) { return longName; } }
function g(o) { var hidden = 1; with (o) { hidden = 2; return function () { return hidden; }; } }
var top1 = "mine"; function h(o) { with (o) { return top1; } }
function k(o) { var once = "once"; with (o) { return once; } }
function twice(a, b) { return a + b; } function l(o) { with (o) { return twice(1, 2); } }
console.log(f({ longName: 5 }, 1), f({ t: 9, e: 8 }, 1), g({ hidden: 7 })(), h({ top1: "theirs" }), k({ once: "theirs" }), f({}, "x"), l({ twice: Math.max }), l({}));
"#;
const STRICT: &str = "// A script.\n'use strict';\nvar x = function () { return this === undefined; };\nconsole.log(x(), (function (a) { a = 2; return arguments[0]; })(1));\n";

fn bundled(name: &str, file: &str, text: &str, args: &[&str]) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-with-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(file), text).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", file, "--outfile", "o.cjs"]).args(args).env("RATHKIT_CACHE", "off").output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    let ran = Command::new("node").current_dir(&dir).arg("o.cjs").output().unwrap();
    let made = std::fs::read_to_string(dir.join("o.cjs")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    format!("{}{}", String::from_utf8_lossy(&ran.stdout), if ran.status.success() { String::new() } else { format!("{}\n{made}", String::from_utf8_lossy(&ran.stderr)) })
}

#[test]
fn what_a_with_sees_keeps_its_name() {
    for args in [&["--format=cjs"][..], &["--format=cjs", "--minify"], &["--format=iife", "--minify"], &["--no-bundle", "--format=cjs", "--minify"], &["--format=cjs", "--minify", "--sourcemap"], &["--format=cjs", "--target=es5", "--minify"]] {
        assert_eq!(bundled("names", "a.cjs", PROGRAM, args), "5 1 2 theirs theirs x 2 3\n", "{args:?}");
    }
}

#[test]
fn a_strict_script_stays_strict() {
    for args in [&["--no-bundle", "--format=esm"][..], &["--no-bundle", "--format=esm", "--minify"], &["--no-bundle", "--format=cjs"], &["--format=iife", "--minify"]] {
        assert_eq!(bundled("strict", "a.js", STRICT, args), "true 1\n", "{args:?}");
    }
}
