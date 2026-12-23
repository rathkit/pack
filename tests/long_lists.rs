//! The statements of a long list (a program, the body of a big function) are scanned side by side, and so is what the minifier decides
//! about them; a big file is parsed that way. What is written must be what one thread writes.

use std::process::Command;

/// Bundles `files` (the first is the entry) with and without the lists cut; checks that both are the same text and that Node prints for it what
/// it prints for the source.
fn same(name: &str, files: &[(&str, &str)]) {
    let dir = std::env::temp_dir().join(format!("rkp-long-lists-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (f, text) in files {
        std::fs::write(dir.join(f), text).unwrap();
    }
    let node = |file: &str| {
        let out = Command::new("node").current_dir(&dir).arg(file).output().unwrap();
        assert!(out.status.success(), "{file}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let expected = node(files[0].0);
    for minify in [false, true] {
        let mut texts = Vec::new();
        for bytes in ["0", "60"] {
            let mut c = Command::new(env!("CARGO_BIN_EXE_rkp"));
            c.current_dir(&dir).args(["bundle", files[0].0, "--format=esm", "--platform=node", "--outfile", "out.mjs", "--define", "MODE=\"fast\""]);
            c.args(minify.then_some("--minify")).env("RATHKIT_AHEAD_BYTES", bytes).env("RATHKIT_SCAN_BYTES", if bytes == "0" { "999999999" } else { bytes });
            c.env("RATHKIT_PLAN_BYTES", if bytes == "0" { "999999999" } else { bytes });
            let r = c.output().unwrap();
            assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
            assert_eq!(node("out.mjs"), expected, "cut: {bytes}, minified: {minify}");
            texts.push(std::fs::read_to_string(dir.join("out.mjs")).unwrap());
        }
        assert!(texts[0] == texts[1], "minified: {minify}\n{}\n----\n{}", texts[0], texts[1]);
    }
}

const OTHER: &str = "export const tag = 'a', kind = 'b';\nexport let count = 0;\nexport function more(by) { count += by; return count; }\nexport default class Box { constructor(v) { this.v = v } }\n";

#[test]
fn every_part_of_a_module_is_scanned() {
    // `tag` and `kind` are declared here as well, in functions, so that the imports get other names in the output.
    let main = "globalThis.MODE ??= 'fast';\nimport Box, { tag as t, kind, count, more } from './other.mjs';\nimport * as all from './other.mjs';\nfunction pick(value) {\n  const tag = 'mine';\n  switch (value) {\n    case t: { const kind = 1; return [tag, kind]; }\n    case kind: more(2); return [count, all.count];\n    default: { if (MODE === 'slow') { more(100); } return { kind, t, more: more(3) }; }\n  }\n}\nfunction outer() {\n  const kind = 'inner';\n  function first() { return new Box(kind).v + t; }\n  const second = () => { for (const k of [1, 2]) { more(k); } return count; };\n  { let t = 5; more(t); }\n  class Local extends Box { get() { return this.v + all.tag; } }\n  return [first(), second(), new Local(7).get()];\n}\nconsole.log(pick('a'), pick('b'), pick('c'));\nconsole.log(outer(), count);\n";
    same("module", &[("main.mjs", main), ("other.mjs", OTHER)]);
}

#[test]
fn a_commonjs_module_keeps_what_it_requires() {
    let big = "'use strict';\nconst path = require('node:path');\nfunction load(name) {\n  const own = require('./small.cjs');\n  if (name === 'dir') { return typeof __dirname; }\n  function inner() { return typeof require + own.value; }\n  return inner();\n}\nexports.load = load;\nexports.join = function () { return path.posix.join('a', 'b') + (this === exports); };\nexports.last = MODE => { switch (MODE) { case require('./small.cjs').value: return 'found'; } return 'not found' };\n";
    same("commonjs", &[("main.mjs", "import big from './big.cjs';\nconsole.log(big.load('dir'), big.load('x'), big.join(), big.last(4), big.last(5));\n"), ("big.cjs", big), ("small.cjs", "exports.value = 4;\n")]);
}
