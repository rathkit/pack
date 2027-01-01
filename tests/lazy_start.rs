//! Modules that start when they are asked for, in a program of several files: what starts one may be in another file than what needs it.
use std::process::Command;

fn program(name: &str, files: &[(&str, &str)], env: Option<(&str, &str)>) -> Vec<(String, usize, String)> {
    let dir = std::env::temp_dir().join(format!("rkp-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let mut said = Vec::new();
    for format in ["esm", "cjs"] {
        for minify in [&[][..], &["--minify"]] {
            let out = dir.join(format!("out-{format}"));
            let _ = std::fs::remove_dir_all(&out);
            let ending = if format == "esm" { ".mjs" } else { ".cjs" };
            let built = Command::new(env!("CARGO_BIN_EXE_rkp"))
                .current_dir(&dir)
                .args(["bundle", "main.js", "--splitting", "--format", format, "--outdir", out.to_str().unwrap(), &format!("--out-extension:.js={ending}")])
                .args(minify)
                .envs(env)
                .output()
                .unwrap();
            assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
            let ran = Command::new("node").arg(out.join(format!("main{ending}"))).output().unwrap();
            assert!(ran.status.success(), "{format} {minify:?}: {}", String::from_utf8_lossy(&ran.stderr));
            let count = std::fs::read_dir(&out).unwrap().count();
            said.push((format!("{format} {minify:?}"), count, String::from_utf8_lossy(&ran.stdout).replace('\r', "")));
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
    said
}

#[test]
fn require_of_a_module_that_needs_one_of_another_file() {
    let files = [
        ("main.js", "import { x } from './one.js';\nconsole.log(x);\nimport('./two.js').then((m) => console.log(m.y));\n"),
        ("one.js", "export const x = require('./esm.js').v;\n"),
        ("two.js", "export const y = require('./esm.js').v + require('./other.js').o;\n"),
        ("esm.js", "import { w } from './w.js';\nexport const v = 'v' + w;\n"),
        ("other.js", "import { w } from './w.js';\nexport const o = 'o' + w;\n"),
        ("w.js", "console.log('run w');\nexport const w = 'w';\n"),
    ];
    for (how, _, said) in program("lazy-require", &files, None) {
        assert_eq!(said, "run w\nvw\nvwow\n", "{how}");
    }
}

#[test]
fn imports_that_share_a_name_share_a_file() {
    let files = [
        ("main.js", "import(/* webpackChunkName: 'both' */ './a.js').then((a) => { console.log(a.default); return import(/* webpackChunkName: 'both' */ './b.js'); }).then((b) => { console.log(b.b); return import(/* webpackMode: 'eager' */ './c.js'); }).then((c) => console.log(c.c));\nconsole.log('main');\n"),
        ("a.js", "import { d } from './d.js';\nconsole.log('run a');\nexport default 'a' + d;\n"),
        ("b.js", "import { d } from './d.js';\nconsole.log('run b');\nexport const b = 'b' + d;\n"),
        ("c.js", "console.log('run c');\nexport const c = 'c';\n"),
        ("d.js", "console.log('run d');\nexport const d = 'd';\n"),
    ];
    for (how, count, said) in program("lazy-names", &files, Some(("RATHKIT_LIBRARY", "{}"))) {
        assert_eq!((said.as_str(), count), ("main\nrun d\nrun a\nad\nrun b\nbd\nrun c\nc\n", 2), "{how}");
    }
}
