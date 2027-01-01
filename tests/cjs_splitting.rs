//! `--format cjs --splitting`: files that `require` what they share, with one instance of each module.

use std::process::Command;

fn check(name: &str, files: &[(&str, &str)], entries: &[&str], program: &str, expected: &str) {
    let dir = std::env::temp_dir().join(format!("rkp-cjs-splitting-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    for flags in [&[][..], &["--minify"], &["--target=es2015"], &["--target=es5", "--minify"], &["--sourcemap"]] {
        let _ = std::fs::remove_dir_all(dir.join("out"));
        let made = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).arg("bundle").args(entries).args(["--splitting", "--format=cjs", "--outdir=out"]).args(flags).output().unwrap();
        assert!(made.status.success(), "{name} {flags:?}: {}", String::from_utf8_lossy(&made.stderr));
        let run = Command::new("node").current_dir(&dir).args(["-e", program]).output().expect("node starts");
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), expected, "{name} {flags:?}: {}", String::from_utf8_lossy(&run.stderr));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

const SHARED: (&str, &str) = ("shared.js", "let n = 0;\nexport const next = () => ++n;\n");

#[test]
fn shares_one_instance() {
    check(
        "one-instance",
        &[
            SHARED,
            ("a.js", "import { next } from './shared.js';\nexport const first = next();\nexport const later = () => import('./later.js');\n"),
            ("b.js", "import { next } from './shared.js';\nexport const second = next();\nexport const later = () => import('./later.js');\n"),
            ("later.js", "import { next } from './shared.js';\nexport default next();\nexport const again = () => next();\n"),
        ],
        &["a.js", "b.js"],
        "const a = require('./out/a.js'), b = require('./out/b.js'); Promise.all([a.later(), b.later()]).then(([x, y]) => console.log(a.first, b.second, x.default, x.again(), x === y, Object.keys(x).sort().join()));",
        "1 2 3 4 true again,default",
    );
}

#[test]
fn sees_a_value_change() {
    check(
        "live",
        &[
            ("count.js", "export let n = 0;\nexport const up = () => { n++; };\n"),
            ("a.js", "import { n, up } from './count.js';\nup();\nexport const seen = () => n;\n"),
            ("b.js", "import { up } from './count.js';\nup();\n"),
        ],
        &["a.js", "b.js"],
        "const a = require('./out/a.js'); const before = a.seen(); require('./out/b.js'); console.log(before, a.seen());",
        "1 2",
    );
}

#[test]
fn loads_commonjs_and_a_file_that_needs_the_entry() {
    check(
        "commonjs",
        &[
            ("old.js", "exports.a = 1;\nexports.name = __filename.length > 0;\n"),
            ("a.js", "globalThis.ran = (globalThis.ran ?? 0) + 1;\nexport const base = 10;\nexport const all = () => Promise.all([import('./old.js'), import('./part.js')]);\n"),
            ("part.js", "import { base } from './a.js';\nexport const sum = base + 1;\n"),
        ],
        &["a.js"],
        "require('./out/a.js').all().then(([old, part]) => console.log(old.a, old.default.a, part.sum, ran));",
        "1 1 11 1",
    );
}
