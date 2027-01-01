//! `rkp bundle --no-bundle` and `--stdin`: a file compiled by itself, as esbuild's `transform` does it.
use std::io::Write;
use std::process::{Command, Stdio};

/// What the program writes for a text on standard input, or what it says when it fails.
fn compile(name: &str, text: &str, more: &[&str]) -> Result<String, String> {
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!("rkp-alone-{}-{}", std::process::id(), COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    // Files that must not be found.
    std::fs::create_dir_all(dir.join("parts")).unwrap();
    std::fs::write(dir.join("parts/one.js"), "export default 1;").unwrap();
    let out = dir.join("out.js");
    let mut child = Command::new(env!("CARGO_BIN_EXE_rkp"))
        .args(["bundle", "--no-bundle", "--stdin", name, "--no-config", "--outfile"])
        .arg(&out)
        .args(more)
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    let done = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&done.stderr).into_owned();
    let result = if done.status.success() { assert_eq!(said, "", "nothing to say"); Ok(std::fs::read_to_string(&out).unwrap()) } else { Err(said) };
    std::fs::remove_dir_all(&dir).unwrap();
    result
}

#[test]
fn types_and_jsx_go_and_imports_stay() {
    let code = compile("a.tsx", "import { a, type B } from './none';\nimport './side.css';\nenum C { X }\nconst unused = 1;\nexport const el = <b>{a}{C.X}</b>;\n", &[]).unwrap();
    for wanted in ["from \"./none\"", "import \"./side.css\"", "const unused = 1", "jsx"] {
        assert!(code.contains(wanted), "{wanted} in {code}");
    }
    assert!(!code.contains('B') && !code.contains("enum"), "{code}");
}

#[test]
fn a_script_keeps_its_top_level() {
    let text = "var shared = 1;\nvar self2 = this;\nfunction main(longName) { return longName + shared }\nfunction used(only) { return only }\nused(1);\n";
    for format in [&[][..], &["--format", "cjs"], &["--minify"], &["--minify", "--format", "cjs"]] {
        let code = compile("s.js", text, format).unwrap();
        for wanted in ["shared", "self2", "this", "function main(", "function used("] {
            assert!(code.contains(wanted), "{wanted} with {format:?} in {code}");
        }
        assert!(!code.contains("__cjs") && !code.contains("export") && !code.contains("use strict"), "{code}");
    }
    let code = compile("c.js", "exports.a = require('./b'); module.exports.c = typeof module; with (exports) a;", &[]).unwrap();
    assert!(code.contains("exports.a = require('./b')") || code.contains("exports.a = require(\"./b\")"), "{code}");
    assert!(code.contains("with ("), "{code}");
}

#[test]
fn a_minified_script_does_the_same() {
    // What is declared at the top is called with other arguments, changed and read by the scripts after it.
    let text = "var limit = 2; let flag = true; const list = [1, 2, 3]; var unread = 7;\nfunction add(a, b) { return a + b + limit }\nfunction once(x) { if (x === 1) { return 'one' } return 'other' }\nclass Point { constructor(x) { this.x = x } }\nvar result = add(1, 1) + once(1);\nif (flag) { var inner = add(list[0], 2) }\n";
    let code = compile("s.js", text, &["--minify"]).unwrap();
    let after = "; limit = 10; console.log(add(5, 6), once(2), new Point(4).x, result, inner, unread, list.length, flag)";
    let run = |code: &str| {
        let out = Command::new("node").args(["-e", &format!("require('vm').runInThisContext({:?})", format!("{code}{after}"))]).output().unwrap();
        assert!(out.status.success(), "{}\n{code}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(run(&code), run(text));
    assert!(code.len() < text.len() * 3 / 4, "{code}");
}

#[test]
fn a_commonjs_module_may_return() {
    let code = compile("c.js", "if (exports.done) return; exports.done = 1;\n", &["--minify"]).unwrap();
    assert!(code.contains("exports.done"), "{code}");
}

#[test]
fn files_on_the_disk_are_not_looked_for() {
    let code = compile("m.js", "const name = 'one';\nimport(`./parts/${name}.js`);\nexport const u = new URL('./parts/one.js', import.meta.url), w = new Worker(new URL('./parts/one.js', import.meta.url));\nimport('./' + name);\n", &[]).unwrap();
    assert!(code.contains("import(`./parts/${name}.js`)") && code.contains("import('./' + name)") && !code.contains("default 1") && code.matches("parts/one.js").count() == 2, "{code}");
}

#[test]
fn an_error_names_the_place_in_the_text() {
    let said = compile("bad.ts", "let fine = 1;\nconst a = ;\n", &[]).unwrap_err();
    assert!(said.contains("bad.ts:2:11: error:"), "{said}");
}
