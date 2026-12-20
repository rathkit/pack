//! An arrow function without parameters that is called at once, whose body is one call or name, is its body.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNT: AtomicUsize = AtomicUsize::new(0);

fn run(source: &str) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("rkp-bare-arrow-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(dir.join("main.js"), source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--format=esm", "--minify", "--outfile", "o.js"]).env("RATHKIT_CACHE", "off").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let node = |f: &str| String::from_utf8_lossy(&Command::new("node").current_dir(&dir).arg(f).output().unwrap().stdout).into_owned();
    let (a, b) = (node("main.js"), node("o.js"));
    assert_eq!(a, b);
    let text = std::fs::read_to_string(dir.join("o.js")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (text, b)
}

#[test]
fn a_called_arrow_with_one_call_is_the_call() {
    let (text, out) = run("const o = { f(n) { return n + 1; }, g() { return this.f(1); } };\nconst k = (a) => (() => a.f(2))() + 1;\nconsole.log(k(o), (() => o.g())());\n");
    assert_eq!(out, "4 2\n");
    assert!(!text.contains("=>(") || !text.contains(")()"), "{text}");
}

#[test]
fn a_member_that_is_called_keeps_its_arrow() {
    let (text, out) = run("const o = { f() { return this === undefined ? 'no' : 'yes'; } };\nconsole.log((() => o.f)()());\n");
    assert_eq!(out, "no\n");
    assert!(text.contains("=>"), "{text}");
}

#[test]
fn a_called_arrow_with_an_operation_is_it_where_a_condition_or_value_stands() {
    let (text, out) = run("const a = process.argv.length;\nif ((() => !!a)()) console.log('yes');\nfunction f(x) { return (() => x + 1)(); }\nconst v = (() => a > 100)();\nconsole.log(f(1), v, 2 * (() => a)());\n");
    assert_eq!(out, "yes\n2 false 4\n");
    assert!(!text.contains("=>!!"), "{text}");
}
