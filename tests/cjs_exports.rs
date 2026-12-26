//! The exports of a CommonJS module that nothing reads are left out of the bundle; anything that is not a plain read keeps them.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNT: AtomicUsize = AtomicUsize::new(0);

/// Builds `main.mjs` of a folder with the given files, runs the source and the bundle, and returns the bundle's text.
fn run(files: &[(&str, &str)]) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-cjs-exports-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.mjs", "--format=esm", "--minify", "--outfile", "o.mjs"]).env("RATHKIT_CACHE", "off").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let node = |f: &str| String::from_utf8_lossy(&Command::new("node").current_dir(&dir).arg(f).output().unwrap().stdout).into_owned();
    let (a, b) = (node("main.mjs"), node("o.mjs"));
    assert_eq!(a, b);
    let text = std::fs::read_to_string(dir.join("o.mjs")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    text
}

const LIB: &str = "exports.keepOne = function () { return 'one'; };\nexports.dropTwoMarker = function () { return 'DROPTWO'; };\nexports.dropThree = 'DROPTHREE';\nexports.dropFour = { a: function () { return 1; } };\n";

#[test]
fn a_default_import_that_is_only_read_by_name_keeps_those_names() {
    let text = run(&[("lib.cjs", LIB), ("main.mjs", "import lib from './lib.cjs';\nconsole.log(lib.keepOne());\n")]);
    assert!(text.contains("one") && !text.contains("DROPTWO") && !text.contains("DROPTHREE"), "{text}");
}

#[test]
fn a_named_import_keeps_its_name_and_a_require_that_is_used_as_a_whole_keeps_everything() {
    let text = run(&[("lib.cjs", LIB), ("main.mjs", "import { keepOne } from './lib.cjs';\nconsole.log(keepOne());\n")]);
    assert!(text.contains("one") && !text.contains("DROPTHREE"), "{text}");
    let text = run(&[("lib.cjs", LIB), ("user.cjs", "const l = require('./lib.cjs');\nmodule.exports.go = function () { return Object.keys(l).length + l.dropThree; };\n"), ("main.mjs", "import user from './user.cjs';\nconsole.log(user.go());\n")]);
    assert!(text.contains("DROPTHREE"), "{text}");
}

#[test]
fn a_name_bound_to_require_that_is_only_read_by_name_keeps_those_names() {
    let text = run(&[("lib.cjs", LIB), ("user.cjs", "const l = require('./lib.cjs');\nmodule.exports.go = function () { return l.keepOne() + l.dropThree; };\n"), ("main.mjs", "import user from './user.cjs';\nconsole.log(user.go());\n")]);
    assert!(text.contains("DROPTHREE") && !text.contains("DROPTWO"), "{text}");
}

#[test]
fn an_object_that_is_used_as_a_whole_keeps_everything() {
    let text = run(&[("lib.cjs", LIB), ("main.mjs", "import lib from './lib.cjs';\nconsole.log(Object.keys(lib).length, lib.keepOne());\n")]);
    assert!(text.contains("DROPTWO") && text.contains("DROPTHREE"), "{text}");
    let text = run(&[("lib.cjs", LIB), ("main.mjs", "import lib from './lib.cjs';\nconst k = 'drop' + 'Three';\nconsole.log(lib[k]);\n")]);
    assert!(text.contains("DROPTHREE"), "{text}");
    let text = run(&[("lib.cjs", LIB), ("main.mjs", "import * as ns from './lib.cjs';\nconsole.log(ns.dropThree);\n")]);
    assert!(text.contains("DROPTWO"), "{text}");
}

#[test]
fn exports_that_pass_through_a_module_are_cut_with_what_is_read() {
    let text = run(&[("lib.cjs", LIB), ("index.cjs", "module.exports = require('./lib.cjs');\n"), ("main.mjs", "import lib from './index.cjs';\nconsole.log(lib.keepOne());\n")]);
    assert!(!text.contains("DROPTWO") && !text.contains("DROPTHREE"), "{text}");
}

#[test]
fn a_module_that_reads_its_own_exports_or_uses_this_keeps_everything() {
    let text = run(&[("lib.cjs", "exports.a = function () { return this.b(); };\nexports.b = function () { return 'BMARK'; };\n"), ("main.mjs", "import lib from './lib.cjs';\nconsole.log(lib.a());\n")]);
    assert!(text.contains("BMARK"), "{text}");
    let text = run(&[("lib.cjs", "exports.a = 1;\nexports.b = 'BMARK';\nconsole.log(Object.keys(exports).length);\n"), ("main.mjs", "import lib from './lib.cjs';\nconsole.log(lib.a);\n")]);
    assert!(text.contains("BMARK"), "{text}");
}

#[test]
fn a_value_that_does_something_is_not_cut() {
    let text = run(&[("lib.cjs", "exports.a = 1;\nexports.b = (console.log('side'), 2);\n"), ("main.mjs", "import lib from './lib.cjs';\nconsole.log(lib.a);\n")]);
    assert!(text.contains("side"), "{text}");
}

#[test]
fn an_es_module_marker_keeps_the_exports_a_default_import_reads() {
    let text = run(&[("lib.cjs", "Object.defineProperty(exports, '__esModule', { value: true });\nexports.default = { go: function () { return 'GOMARK'; }, other: 'OTHERMARK' };\nexports.named = 'NAMEDMARK';\n"), ("main.mjs", "import lib from './lib.cjs';\nconsole.log(lib.go());\n")]);
    assert!(text.contains("GOMARK") && text.contains("OTHERMARK"), "{text}");
}

#[test]
fn what_jsx_calls_is_kept_though_no_import_names_it() {
    let runtime = "'use strict';\nif (process.env.NODE_ENV === 'production') {\n  module.exports = require('./cjs/production.js');\n} else {\n  module.exports = require('./cjs/production.js');\n}\n";
    let made = "function make(type, props) { return type + ':' + JSON.stringify(props); }\nexports.Fragment = 'FRAGMENT';\nexports.jsx = make;\nexports.jsxs = make;\nexports.unread = 'UNREADMARK';\n";
    let dir = std::env::temp_dir().join(format!("rkp-cjs-jsx-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("node_modules/react/cjs")).unwrap();
    for (name, text) in [("node_modules/react/package.json", "{\"name\":\"react\",\"version\":\"19.0.0\"}"), ("node_modules/react/jsx-runtime.js", runtime), ("node_modules/react/cjs/production.js", made)] {
        std::fs::write(dir.join(name), text).unwrap();
    }
    // With an import of its own, and with a default import beside it (they are looked at in different ways).
    std::fs::write(dir.join("other.cjs"), "exports.name = 'n';\n").unwrap();
    for source in ["console.log(<><a b=\"1\">x</a><i /></>, <p>t</p>);\n", "import other from './other.cjs';\nconsole.log(<><a b=\"1\">x</a><i /></>, <p>t</p>, other.name);\n"] {
        std::fs::write(dir.join("main.jsx"), source).unwrap();
        let mut said = Vec::new();
        for minify in [false, true] {
            let mut command = Command::new(env!("CARGO_BIN_EXE_rkp"));
            command.current_dir(&dir).args(["bundle", "main.jsx", "--format=esm", "--define", "process.env.NODE_ENV=\"production\"", "--outfile", "o.mjs"]).env("RATHKIT_CACHE", "off");
            if minify {
                command.arg("--minify");
            }
            let out = command.output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            let ran = Command::new("node").current_dir(&dir).arg("o.mjs").output().unwrap();
            assert!(ran.status.success(), "{source}: {}", String::from_utf8_lossy(&ran.stderr));
            said.push(String::from_utf8_lossy(&ran.stdout).into_owned());
        }
        assert!(said[0].contains("FRAGMENT") && said[0] == said[1], "{said:?}");
        assert!(!std::fs::read_to_string(dir.join("o.mjs")).unwrap().contains("UNREADMARK"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}
