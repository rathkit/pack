//! `--drop`, `--drop-labels`, files that stay outside, entries that are plain scripts, and two outputs with one name.

use std::path::PathBuf;
use std::process::Command;

fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rkp-dropped-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (file, text) in files {
        std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
        std::fs::write(dir.join(file), text).unwrap();
    }
    dir
}

/// The text on the standard output, or what was wrong.
fn built(dir: &PathBuf, args: &[&str]) -> String {
    let made = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(dir).arg("bundle").args(args).arg("--no-config").output().unwrap();
    String::from_utf8_lossy(if made.status.success() { &made.stdout } else { &made.stderr }).trim().to_string()
}

/// One file by itself, with what is dropped.
fn alone(code: &str, args: &[&str]) -> String {
    let dir = folder(&format!("{:x}", code.bytes().fold(7u64, |h, b| h.wrapping_mul(31).wrapping_add(b.into()))), &[("a.js", code)]);
    let text = built(&dir, &[&["a.js", "--no-bundle", "--minify-whitespace"], args].concat());
    std::fs::remove_dir_all(dir).unwrap();
    text
}

#[test]
fn calls_of_the_console_are_left_out() {
    for (code, wanted) in [
        ("console.log(x())", ""),
        ("a = console.log(1)", "a=undefined"),
        ("a = console.log.bind(console)", "a=(()=>{})"),
        ("console?.log(x()); b()", "b()"),
        ("console.log.call(console, 1); b()", "b()"),
        ("a = console.log", "a=console.log"),
        ("if (a) console.log(1); else c()", "if(a);else c()"),
        ("if (a) console.log(1)\nelse c()", "if(a);else c()"),
        ("b\nconsole.log(1)\nc()", "b;c()"),
        ("let console; console.log(1)", "let console;console.log(1)"),
        ("globalThis.console.log(1)", "globalThis.console.log(1)"),
    ] {
        assert_eq!(alone(code, &["--drop:console"]).trim_end_matches(';').replace(";;", ";"), wanted, "{code}");
    }
}

#[test]
fn calls_by_name_and_statements_with_a_label() {
    for (code, wanted) in [("fn(x()); b()", "b()"), ("a = fn(1)", "a=0[0]"), ("fn.x(1); b()", "b()"), ("new fn(1)", "new fn(1)"), ("a.b.c(y()); a.b(1); a.c(1)", "a.c(1)"), ("function q(fn) { fn(1) }", "function q(fn){fn(1)}")] {
        assert_eq!(alone(code, &["--drop:fn", "--drop:a.b"]).trim_end_matches(';').replace(";;", ";"), wanted, "{code}");
    }
    for (code, wanted) in [("A: { x() } b()", "b()"), ("if (a) A: b(); else c()", "if(a);else c()"), ("B: A: d()", "B:"), ("A: for (;;) { break A } b()", "b()")] {
        assert_eq!(alone(code, &["--drop-labels=A"]).trim_end_matches(';').replace(";;", ";"), wanted, "{code}");
    }
}

#[test]
fn what_only_a_dropped_call_used_goes_too_and_the_map_has_the_file_as_it_is() {
    let dir = folder("unused", &[("a.js", "import { big, keep } from './big.js';\nconsole.log(big());\nglobalThis.k = keep;\n"), ("big.js", "export const big = () => 'BIG';\nexport const keep = 1;\n")]);
    let text = built(&dir, &["a.js", "--drop:console", "--sourcemap=inline"]);
    let (code, map) = text.split_once("//# sourceMappingURL=data:application/json;base64,").unwrap();
    assert!(!code.contains("BIG") && code.contains("globalThis.k"), "{code}");
    let read = Command::new("node").args(["-p", "JSON.parse(Buffer.from(process.argv[1], 'base64')).sourcesContent.join()", map.trim()]).output().unwrap();
    assert!(String::from_utf8_lossy(&read.stdout).contains("console.log(big())"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_file_that_stays_outside_is_imported_from_where_it_is() {
    let dir = folder("outside", &[("src/a.js", "import { h } from './help.js';\nimport { k } from './deep/k';\nconsole.log(h, k);\n"), ("src/help.js", "export const h = 1;\n"), ("src/deep/k.js", "import { h } from '../help.js';\nexport const k = h + 1;\n")]);
    for (external, out, wanted) in [("./src/help.js", "out/a.js", "\"../src/help.js\""), ("./src/help.js", "out/x/a.js", "\"../../src/help.js\""), ("./src/deep/*", "out/a.js", "\"../src/deep/k\""), ("./help.js", "out/a.js", "\"./help.js\"")] {
        built(&dir, &["src/a.js", "--external", external, "--outfile", out]);
        let text = std::fs::read_to_string(dir.join(out)).unwrap();
        assert!(text.contains(wanted), "{external} {out}: {text}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_entry_that_is_a_plain_script_has_no_function_around_it() {
    let dir = folder("plain", &[("a.js", "function f() { return 1 }\nconst unused = () => 2;\nconsole.log(f());\n"), ("this.js", "console.log(this === module.exports, typeof arguments);\n"), ("top.js", "console.log(typeof this);\n"), ("both.js", "import a from './a.js';\nconsole.log(typeof a);\n")]);
    for format in ["esm", "iife"] {
        let text = built(&dir, &["a.js", "--format", format, "--minify"]);
        assert!(text.contains("console.log(") && !text.contains("exports") && text.len() < 60, "{format}: {text}");
    }
    assert!(built(&dir, &["top.js"]).contains("exports"), "`this` is an object in CommonJS");
    assert!(built(&dir, &["both.js"]).contains("exports"), "a file that is imported too stays CommonJS");
    // (And it is not made strict.)
    std::fs::write(dir.join("sloppy.js"), "function f() { return this }\nconsole.log(typeof f());\n").unwrap();
    std::fs::write(dir.join("out.cjs"), built(&dir, &["sloppy.js", "--format", "iife"])).unwrap();
    let run = Command::new("node").current_dir(&dir).arg("out.cjs").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "object");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn two_files_with_one_name_are_an_error() {
    let dir = folder("names", &[("a.js", "import x from './x/i.svg';\nimport y from './y/i.svg';\nconsole.log(x, y);\n"), ("x/i.svg", "<svg/>"), ("y/i.svg", "<svg></svg>")]);
    let args = |names| ["a.js", "--outdir", "out", "--loader:.svg=file", "--asset-names", names];
    assert!(built(&dir, &args("[name]")).contains("share the same path"));
    assert!(!built(&dir, &args("[name]-[hash]")).contains("share the same path"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn names_without_a_value_are_var_in_es5() {
    for (code, wanted) in [("let a, b; [a, b] = x; y(a, b); export {}", "var a, b;"), ("const c = 1, d = x(); y(d, c, c); export {}", "var "), ("let a, unused; a = x(); y(a, () => a); export {}", "var a")] {
        let dir = folder(&format!("es5-{}", code.len()), &[("a.mjs", code)]);
        let text = built(&dir, &["a.mjs", "--target", "es5", "--format", "iife"]);
        assert!(text.contains(wanted) && !text.contains("let ") && !text.contains("const "), "{code}: {text}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
