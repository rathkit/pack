//! A bundle in the `cjs` or `iife` format is strict only where its modules are: a CommonJS module with no directive of its own keeps
//! running in sloppy mode, one with a directive keeps it, and the file has no directive at its top when it holds a sloppy module.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNT: AtomicUsize = AtomicUsize::new(0);

/// Bundles `main` of a folder in each format, with and without minifying, and checks that Node prints the same as for the source.
fn same(files: &[(&str, &str)], main: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-cjs-sloppy-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap();
    }
    let node = |f: &str| {
        let out = Command::new("node").current_dir(&dir).arg(f).output().unwrap();
        format!("{}{}", out.status.success(), String::from_utf8_lossy(&out.stdout))
    };
    let want = node(main);
    let mut first = String::new();
    for format in ["cjs", "iife"] {
        for minify in [false, true] {
            let mut args = vec!["bundle", main, "--outfile", "o.js"];
            let flag = format!("--format={format}");
            args.push(&flag);
            if minify {
                args.push("--minify");
            }
            let out = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(&args).env("RATHKIT_CACHE", "off").output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            assert_eq!(node("o.js"), want, "{format} minify={minify}");
            if first.is_empty() {
                first = std::fs::read_to_string(dir.join("o.js")).unwrap();
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    first
}

#[test]
fn arguments_stay_tied_to_the_parameters() {
    same(&[("main.js", "function f(a){ arguments[0] = 9; return a; } console.log(f(1));\n")], "main.js");
}

#[test]
fn this_in_a_plain_call_is_the_global_object() {
    same(&[("main.js", "var m = { f: function(){ return this === undefined ? 'undef' : typeof this; } }; var g = m.f; console.log(g());\n")], "main.js");
}

#[test]
fn a_with_statement_still_loads() {
    same(&[("main.js", "var o = {x:1}; with (o) { console.log(x); }\n")], "main.js");
}

#[test]
fn a_module_with_its_own_directive_stays_strict() {
    let strict = "'use strict';\nmodule.exports = (function () { return this === undefined ? 'undef' : 'obj'; })();\n";
    let sloppy = "module.exports = (function () { return this === undefined ? 'undef' : 'obj'; })();\n";
    same(&[("strict.js", strict), ("sloppy.js", sloppy), ("main.js", "console.log(require('./strict.js'), require('./sloppy.js'));\n")], "main.js");
}

#[test]
fn an_es_module_next_to_a_sloppy_one_stays_strict() {
    let main = "import v from './w.cjs';\nfunction f() { return this; }\nconsole.log('v', v, f() === undefined);\n";
    let text = same(&[("w.cjs", "module.exports = 5;\n"), ("main.mjs", main)], "main.mjs");
    assert!(text.starts_with("\"use strict\""), "{text}");
}

#[test]
fn a_source_with_comments_before_its_directive_is_strict() {
    let strict = "// header\n/* more */\n'use strict'\nmodule.exports = (function () { return this === undefined ? 'undef' : 'obj'; })();\n";
    let text = same(&[("s.js", strict), ("main.js", "'use strict';\nconsole.log(require('./s.js'));\n")], "main.js");
    assert!(text.starts_with("\"use strict\""), "{text}");
}

#[test]
fn a_bundle_of_es_modules_alone_keeps_its_directive() {
    let text = same(&[("main.mjs", "export const a = 1;\nconsole.log(a);\n")], "main.mjs");
    assert!(text.starts_with("\"use strict\""), "{text}");
}
