//! A template with nothing in it is a string where that is no longer.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNT: AtomicUsize = AtomicUsize::new(0);

fn run(source: &str) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("rkp-template-string-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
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
fn a_template_with_nothing_in_it_is_a_string() {
    let (text, out) = run("const a = `hello`;\nfunction f() { return `ok`; }\nconsole.log(a, f(), [`x`].join(), String(`y`));\n");
    assert_eq!(out, "hello ok x y\n");
    assert!(!text.contains('`'), "{text}");
}

#[test]
fn a_template_that_needs_more_bytes_as_a_string_stays_a_template() {
    let (text, out) = run("const a = `two\nlines`;\nconsole.log(a.length, [`it's \"quoted\"`][0]);\n");
    assert_eq!(out, "9 it's \"quoted\"\n");
    assert!(text.contains('`'), "{text}");
}

#[test]
fn escapes_in_a_template_mean_the_same_in_a_string() {
    let (_, out) = run("console.log([`a\\`b`, `c\\${d}`, `tab\\there`, `\\x41\\u0042`, `\\\\`].join('|'));\n");
    assert_eq!(out, "a`b|c${d}|tab\there|AB|\\\n");
}

#[test]
fn a_template_that_stands_where_a_directive_could_is_left_alone() {
    let (_, out) = run("function f() { `use strict`; return this === undefined; }\nconsole.log(f());\n");
    assert_eq!(out, "true\n");
}
