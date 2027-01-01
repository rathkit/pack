//! `--format umd` and `--format amd`: one file that Node, an AMD loader and a plain script can load.
use std::path::{Path, PathBuf};
use std::process::Command;

fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rkp-universal-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (file, text) in files {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

fn build(dir: &Path, args: &[&str]) {
    let out = Command::new(env!("CARGO_BIN_EXE_rkp")).arg("bundle").args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// What Node prints for a script that has the file's text as `text`.
fn says(dir: &Path, script: &str) -> String {
    let script = format!("const vm = require('vm'), text = require('fs').readFileSync('out.js', 'utf8');\n{script}");
    let out = Command::new("node").args(["-e", &script]).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

const FILES: &[(&str, &str)] = &[
    ("main.js", "import dep, { named } from 'some-dep';\nimport * as all from 'site.lib';\nconst old = require('./old.cjs');\nexport const sum = () => [dep.v ?? dep.default.v, named, all.x, old, typeof exports].join();\nexport default 'main';\n"),
    ("old.cjs", "module.exports = 'old ' + require('third').t;\n"),
    ("node_modules/some-dep/index.js", "exports.v = 1; exports.named = 'n';\n"),
    ("node_modules/site.lib/index.js", "exports.x = 2;\n"),
    ("node_modules/third/index.js", "exports.t = 3;\n"),
];
const IN_NODE: &str = "const lib = require('./out.js'); console.log(lib.sum(), lib.default)";
const WITH_AMD: &str = "const mods = { 'some-dep': { v: 1, named: 'n' }, 'site.lib': { x: 2 }, third: { t: 3 } };\nconst define = (names, make) => { const m = { exports: {} }; make(...names.map((n) => (n === 'exports' ? m.exports : n === 'module' ? m : mods[n]))); console.log(m.exports.sum(), m.exports.default); };\ndefine.amd = {};\nvm.runInNewContext(text, { define });";

#[test]
fn umd_runs_in_node_with_amd_and_as_a_script() {
    let dir = project("umd", FILES);
    for minify in [&[][..], &["--minify"]] {
        let args = ["main.js", "--outfile", "out.js", "--format", "umd", "--global-name", "My.deep.Lib", "--external", "some-dep", "--external", "site.lib", "--external", "third", "--global", "site.lib=Site.lib", "--global", "third=Third"];
        build(&dir, &[&args[..], minify].concat());
        assert_eq!(says(&dir, IN_NODE), "1,n,2,old 3,object main");
        assert_eq!(says(&dir, WITH_AMD), "1,n,2,old 3,object main");
        // (`some-dep` has no name given: it is guessed.)
        let page = "const page = { My: { kept: 1 }, some_dep: { v: 1, named: 'n' }, Site: { lib: { x: 2 } }, Third: { t: 3 } };\nvm.runInNewContext(text, page);\nconsole.log(page.My.deep.Lib.sum(), page.My.deep.Lib.default, page.My.kept)";
        assert_eq!(says(&dir, page), "1,n,2,old 3,object main 1");
    }
}

#[test]
fn amd_is_for_a_loader_only() {
    let dir = project("amd", FILES);
    build(&dir, &["main.js", "--outfile", "out.js", "--format=amd", "--external", "some-dep", "--external", "site.lib", "--external", "third"]);
    assert_eq!(says(&dir, WITH_AMD), "1,n,2,old 3,object main");
}

#[test]
fn a_map_still_points_at_the_source() {
    let dir = project("map", &[("main.js", "export function fails() {\n  throw new Error('here');\n}\n")]);
    for minify in [&[][..], &["--minify"]] {
        build(&dir, &[&["main.js", "--outfile", "out.js", "--format", "umd", "--global-name", "Lib", "--sourcemap"][..], minify].concat());
        let script = "process.setSourceMapsEnabled(true); try { require('./out.js').fails(); } catch (error) { console.log(/main\\.js:2:9/.test(error.stack)); }";
        assert_eq!(says(&dir, script), "true");
    }
}

#[test]
fn what_needs_several_files_is_refused() {
    let dir = project("refused", FILES);
    for args in [&["main.js", "--outdir", "out", "--format", "umd", "--splitting"][..], &["main.js", "--outdir", "out", "--format", "esm,umd"]] {
        let out = Command::new(env!("CARGO_BIN_EXE_rkp")).arg("bundle").args(args).current_dir(&dir).output().unwrap();
        assert!(!out.status.success());
    }
}

#[test]
fn a_global_is_not_hidden_by_a_name_of_the_file() {
    let dir = project("same-name", &[("main.js", "import * as all from 'all';\nimport react from 'react';\nexport const own = () => [all.b, react].join();\n")]);
    for minify in [&[][..], &["--minify"]] {
        build(&dir, &[&["main.js", "--outfile", "out.js", "--format", "iife", "--global-name", "Lib", "--external", "all", "--external", "react", "--global", "all=all", "--global", "react=react.deep"][..], minify].concat());
        assert_eq!(says(&dir, "const page = { all: { b: 'b' }, react: { deep: 'r' } };\nvm.runInNewContext(text + ';this.said = Lib.own()', page);\nconsole.log(page.said)"), "b,r");
    }
}

#[test]
fn a_default_export_alone_is_the_value_itself_when_asked() {
    let dir = project("default-alone", &[("main.js", "export default function own() { return 'own'; }\n")]);
    for minify in [&[][..], &["--minify"]] {
        for (format, want) in [("umd", "own own"), ("iife", "own")] {
            build(&dir, &[&["main.js", "--outfile", "out.js", "--format", format, "--global-name", "Lib", "--exports=auto"][..], minify].concat());
            let script = "const page = {}; vm.runInNewContext(text + ';this.said = Lib()', page);\nconst lib = require('./out.js'); console.log(...[page.said, typeof lib === 'function' ? lib() : ''].filter(Boolean))";
            assert_eq!(says(&dir, script), want);
        }
    }
}
