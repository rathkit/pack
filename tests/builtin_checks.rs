//! The tests a library makes for a built-in of ES2015 before it uses a polyfill are settled, and the polyfill goes.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNT: AtomicUsize = AtomicUsize::new(0);

fn run(source: &str) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("rkp-builtin-checks-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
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
fn a_polyfill_for_a_built_in_of_es2015_is_not_written() {
    let (text, out) = run("function polyfill(a, b) { return a === b ? a !== 0 || 1 / a === 1 / b : a !== a && b !== b; }\nconst is = typeof Object.is === 'function' ? Object.is : polyfill;\nconst clz = Math.clz32 ? Math.clz32 : (x) => 31 - Math.floor(Math.log(x) / Math.LN2);\nconsole.log(is(NaN, NaN), is(0, -0), clz(8), typeof Symbol === 'function' && typeof Symbol.for, typeof Promise !== 'undefined');\n");
    assert_eq!(out, "true false 28 function true\n");
    assert!(!text.contains("polyfill") && !text.contains("LN2") && !text.contains("typeof"), "{text}");
}

#[test]
fn a_name_that_is_declared_is_not_the_built_in() {
    let (text, out) = run("function f(Object) { return typeof Object.is === 'function' ? 'yes' : 'no'; }\nconst Math = { clz32: 0 };\nconsole.log(f({}), Math.clz32 ? 'has' : 'lacks');\n");
    assert_eq!(out, "no lacks\n");
    assert!(text.contains("typeof") || text.contains("\"no\""), "{text}");
}

#[test]
fn a_built_in_after_es2015_is_still_tested() {
    let (text, _) = run("console.log(typeof Object.fromEntries === 'function', typeof Array.prototype.flat === 'function');\n");
    assert!(text.contains("fromEntries"), "{text}");
}

#[test]
fn objects_and_symbols_of_es2015_are_what_typeof_says() {
    let (text, out) = run("const a = typeof Reflect === 'object' ? 'r' : 'no';\nconst b = typeof Symbol.iterator === 'symbol' ? 's' : 'no';\nconst c = typeof Uint8Array !== 'undefined' ? 'u' : 'no';\nconsole.log(a, b, c, typeof JSON, typeof Math);\n");
    assert_eq!(out, "r s u object object\n");
    assert!(!text.contains("typeof"), "{text}");
}
