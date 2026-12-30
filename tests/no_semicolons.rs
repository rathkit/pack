//! Code written without semicolons means the same once Pack has changed the text around the ends of its lines.

use std::path::{Path, PathBuf};
use std::process::Command;

fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rkp-no-semicolons-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (path, text) in files {
        let at = dir.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    }
    dir
}

/// What the bundle of `main` prints, written plainly and minified.
fn printed(dir: &Path, main: &str) -> String {
    let mut prints = Vec::new();
    for more in [&[][..], &["--minify"][..]] {
        let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(dir).args(["bundle", main, "--external", "outside", "--outfile", "out.mjs"]).args(more).output().unwrap();
        assert!(run.status.success(), "{main} {more:?}: {}", String::from_utf8_lossy(&run.stderr));
        let out = Command::new("node").current_dir(dir).arg("out.mjs").output().unwrap();
        assert!(out.status.success(), "{main} {more:?}: {}", String::from_utf8_lossy(&out.stderr));
        prints.push(String::from_utf8_lossy(&out.stdout).trim().to_string());
    }
    assert_eq!(prints[0], prints[1]);
    prints.remove(0)
}

#[test]
fn a_class_field_with_the_name_of_a_modifier() {
    let source = "class A {\n  get!: number\n  post!: number\n  set?: string // a setter\n  other = 1\n  static!: { a: number }\n  last: number\n  get\n}\nexport {}\nconsole.log(Object.keys(new A()).join())\n";
    let dir = project("fields", &[("main.ts", source)]);
    assert_eq!(printed(&dir, "main.ts"), "get,post,set,other,static,last");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_call_on_the_line_after_jsx_a_comment_or_a_type() {
    let source = "/* a call of an imported function is written `(0, x.y)(...)` */\nimport say from './say.cjs'\nconst log = []\nlet a = <b/>\nsay.it(log, 1)\nlet b = log\n// a comment;\nsay.it(log, 2)\nlet c = log /* one\n more; */\n/* and more */ say.it(log, 3)\nlet d = log\ntype T = string;\nsay.it(log, 4)\nfunction f() {\n  let e = log\n  // in a function\n  say.it(log, 5)\n  switch (1) {\n    case 1:\n      say.it(log, 6)\n      let g = log // here\n      say.it(log, 7)\n  }\n}\nf()\nconsole.log(log.join())\n";
    let files = [
        ("main.tsx", source),
        ("say.cjs", "exports.it = function (log, n) { log.push(n) }\n"),
        ("node_modules/react/package.json", "{\"name\":\"react\",\"type\":\"module\"}"),
        ("node_modules/react/jsx-runtime.js", "export const jsx = (t) => t\nexport const jsxs = jsx\n"),
    ];
    let dir = project("calls", &files);
    assert_eq!(printed(&dir, "main.tsx"), "1,2,3,4,5,6,7");
    let _ = std::fs::remove_dir_all(&dir);
}
