//! A function written where it is called, with a body that does nothing, is only its arguments: `(a => {})(g());` is `g();`. The arguments
//! still run, in order, and a call that is more than that (a spread, a default value that runs code, a method of the function) stays.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNT: AtomicUsize = AtomicUsize::new(0);

/// Bundles `main.js` as an ES module minified, checks that Node prints what it prints for the source, and returns the output.
fn same(text: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-empty-call-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.mjs"), text).unwrap();
    let node = |f: &str| {
        let out = Command::new("node").current_dir(&dir).arg(f).output().unwrap();
        format!("{}{}", out.status.success(), String::from_utf8_lossy(&out.stdout))
    };
    let want = node("main.mjs");
    let out = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.mjs", "--format=esm", "--minify", "--outfile", "o.mjs"]).env("RATHKIT_CACHE", "off").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(node("o.mjs"), want);
    let code = std::fs::read_to_string(dir.join("o.mjs")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    code
}

const G: &str = "let n = 0;\nfunction g() { n++; console.log('g', n); return n; }\n";

#[test]
fn a_call_of_an_empty_function_is_its_arguments() {
    let code = same(&format!("{G}(function (a) {{}})(g());\n((a, b) => {{}})(g(), g());\nconsole.log('n', n);\n"));
    assert!(!code.contains("=>{}") && !code.contains("function(a){}"), "{code}");
}

#[test]
fn a_function_with_a_body_stays() {
    let code = same(&format!("{G}((a) => {{ console.log('in', a); }})(g());\n"));
    assert!(code.contains("in"), "{code}");
}

#[test]
fn a_spread_a_default_and_a_method_stay() {
    same(&format!("{G}((a) => {{}})(...[g(), g()]);\n((a = g()) => {{}})();\n((a = g()) => {{}})(undefined);\n(function () {{}}).call(null, g());\nconsole.log('n', n);\n"));
}

#[test]
fn an_object_or_function_argument_first_in_the_statement_is_kept_valid() {
    same(&format!("{G}((a) => {{}})({{ x: g() }});\n((a) => {{}})(function () {{ return g(); }}, g());\nconsole.log('n', n);\n"));
}

#[test]
fn the_value_of_the_call_is_still_undefined() {
    same(&format!("{G}const v = ((a) => {{}})(g());\nconsole.log(v, n);\nconsole.log([((a) => {{}})(g())].length, n);\n"));
}
