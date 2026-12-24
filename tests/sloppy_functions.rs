//! A CommonJS module without a directive of its own runs as sloppy code, where a function in a block is also a `var` of the function around it, and a
//! `var` in a `catch` can give the parameter its value. What the bundle prints is what the module prints, minified and not.

use std::process::Command;

fn same_in(formats: &[&str], name: &str, source: &str) {
    let dir = std::env::temp_dir().join(format!("rkp-sloppy-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.js"), source).unwrap();
    let run = |f: &str| {
        let out = Command::new("node").current_dir(&dir).arg(f).output().unwrap();
        assert!(out.status.success(), "{name} {f}: {}\n{}", String::from_utf8_lossy(&out.stderr), std::fs::read_to_string(dir.join(f)).unwrap());
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let expected = run("main.js");
    for format in formats {
        let file = if *format == "esm" { "o.mjs" } else { "o.cjs" };
        for minify in [None, Some("--minify"), Some("--minify-identifiers"), Some("--minify-syntax")] {
            let out = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--no-config", "--outfile", file]).arg(format!("--format={format}")).args(minify).env("RATHKIT_CACHE", "off").output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            assert_eq!(run(file), expected, "{name} {format} {minify:?}: {}", std::fs::read_to_string(dir.join(file)).unwrap());
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_function_in_a_block_is_known_around_it() {
    same_in(&["cjs", "iife", "esm"], "outside", "function t(a) { if (a) { function k() { return 'k' + a } } return typeof k === 'function' ? k() : 'none' }\nconsole.log(t(1), t(0));\n");
    same_in(&["cjs", "iife", "esm"], "var", "function t(a) { var k = 5; if (a) { function k() { return a } } return typeof k }\nconsole.log(t(1), t(0));\n");
}

#[test]
fn a_function_in_a_block_is_known_around_it_in_a_bundle_that_is_strict() {
    let formats = ["cjs", "iife", "esm"];
    same_in(&formats, "bare", "function t(a) { if (a) function k() { return 'k' + a } else function k() { return 'other' } return k() }\nconsole.log(t(1), t(0));\nfunction u(a) { if (a) function k() { return 1 } return a }\nconsole.log(u(1));\n");
    same_in(&formats, "shorthand", "const k_hoisted = 1;\nfunction t(a) { k = 3; if (a) { function k() { return typeof k } } return { k } }\nconsole.log(typeof t(1).k, t(1).k(), t(0).k, k_hoisted);\n");
    same_in(&formats, "twice", "function t(a) { switch (a) { case 1: function k() { return 'one' } break; default: { function k() { return 'other' } } } return k() }\nconsole.log(t(1), t(0));\n");
    same_in(&formats, "top", "if (typeof t === 'undefined') { function t(a) { return a ? t(a - 1) + 1 : 0 } }\nexports.t = t;\nconsole.log(t(3), (() => t(2))());\n");
}

#[test]
fn a_function_in_a_block_takes_no_name_that_is_read_around_it() {
    same_in(&["cjs", "iife", "esm"], "names", "const list = [], log = (...v) => console.log(v.join());\nfunction t(a, b) { const h = () => typeof x; log(h()); list.push(h); if (a) { log('i'); var x = a; log(b); log(k()); function k() { return typeof x } } return b }\nlog(t(1, 2)); log(list.length);\n");
}

#[test]
fn a_var_in_a_catch_gives_the_parameter_its_value() {
    same_in(&["cjs", "iife", "esm"], "caught", "function t(a) { try { throw Error('q') } catch (x) { var x = a; console.log(typeof x, x) } }\nt(1);\nfunction u(a) { try { throw Error('q') } catch (x) { { var x = 1; console.log(x) } console.log(x) } return x }\nconsole.log(u(1));\n");
}

#[test]
fn a_module_that_says_it_is_strict_is_read_as_strict() {
    same_in(&["cjs", "iife", "esm"], "strict", "'use strict';\nglobalThis.k = () => 'global';\nfunction t(a) { if (a) { function k() { return 'inner' } console.log(k()) } return k() }\nconsole.log(t(1), t(0));\n");
    same_in(&["cjs", "iife", "esm"], "strict-function", "globalThis.k = () => 'global';\nfunction t(a) { 'use strict'; if (a) { function k() { return 'inner' } console.log(k()) } return k() }\nconsole.log(t(1), t(0));\n");
}

/// Files from 64 KB on are read by several threads, a stretch of statements each.
#[test]
fn a_big_file_that_is_read_in_parts_is_read_the_same() {
    let filler: String = (0..3000).map(|i| format!("exports.a{i} = function (x) {{ return x + {i} }};\n")).collect();
    let source = format!("{filler}try {{ throw Error('q') }} catch (e) {{ var e = 1; console.log(e) }}\n{filler}if (exports.a1) {{ function k() {{ return 'k' }} }}\n{filler}console.log(k());\n");
    same_in(&["cjs", "esm"], "big", &source);
}
