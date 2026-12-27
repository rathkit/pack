//! Constants that are written as their values, in a build of several files.

use std::process::Command;

/// Every file of the output, by name.
fn build(name: &str, files: &[(&str, &str)], entries: &[&str]) -> Vec<(String, String)> {
    let dir = std::env::temp_dir().join(format!("rkp-split-constants-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in files.iter().chain([&("package.json", "{ \"type\": \"module\" }")]) {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).arg("bundle").args(entries).args(["--splitting", "--minify", "--outdir", "out"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    for entry in entries {
        // What runs from the output is what runs from the sources, in a build of any number of files.
        let said = |file: std::path::PathBuf| String::from_utf8_lossy(&Command::new("node").arg(file).output().expect("node starts").stdout).into_owned();
        assert_eq!(said(dir.join("out").join(entry)), said(dir.join(entry)), "{entry}");
    }
    let out = std::fs::read_dir(dir.join("out")).unwrap().map(|e| e.unwrap().path()).map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&p).unwrap())).collect();
    let _ = std::fs::remove_dir_all(&dir);
    out
}

/// A flag another file declares decides what is left in each file that reads it (Svelte's `DEV` is one).
#[test]
fn a_flag_is_decided_in_every_file() {
    let files = [
        ("false.js", "export default false;\n"),
        ("env.js", "export { default as DEV } from './false.js';\n"),
        ("flag.js", "export const FLAG = false; export const NUM = 3;\n"),
        ("lib.js", "import { DEV } from './env.js'; import { FLAG, NUM } from './flag.js'; export function warn(x) { if (DEV) console.log('DEV TEXT', x); if (FLAG) console.log('FLAG TEXT', x); return x * NUM; }\n"),
        ("a.js", "import { warn } from './lib.js'; import { DEV } from './env.js'; console.log(warn(1)); if (DEV) console.log('ENTRY TEXT'); import('./lazy.js');\n"),
        ("b.js", "import { warn } from './lib.js'; console.log('b', warn(3)); import('./lazy.js');\n"),
        ("lazy.js", "import { warn } from './lib.js'; import { DEV } from './env.js'; if (DEV) console.log('LAZY TEXT'); console.log('lazy', warn(2));\n"),
    ];
    let out = build("flag", &files, &["a.js", "b.js"]);
    assert!(out.len() > 2);
    for (name, text) in &out {
        assert!(!text.contains("TEXT"), "{name}: {text}");
    }
}

/// What stays a name: a constant read before it is there (a cycle), one that a lazy module's object holds, and equal ones of modules that do not
/// load each other, each of which stays in the file that needs it.
#[test]
fn what_is_read_early_or_from_outside_stays() {
    let long = "a constant that is too long to be written wherever it is read, so it keeps its name in each file";
    let one = format!("export const text = '{long}'; export const one = () => text + text.length;\n");
    let two = format!("export const text = '{long}'; export const two = () => text.length + text;\n");
    let files = [
        ("one.js", one.as_str()),
        ("two.js", two.as_str()),
        ("cycle.js", "import { early } from './cycle2.js'; export var LIMIT = 42; export const late = () => LIMIT; console.log(early);\n"),
        ("cycle2.js", "import { LIMIT, late } from './cycle.js'; export const early = String(LIMIT) + typeof late;\n"),
        ("a.js", "import { one } from './one.js'; console.log(one()); import('./space.js').then((all) => console.log(all.KEPT, Object.keys(all).join()));\n"),
        ("b.js", "import { two } from './two.js'; console.log(two()); import('./space.js').then((all) => console.log(all.KEPT));\n"),
        ("space.js", "export const KEPT = 7; export const also = () => KEPT;\n"),
    ];
    let out = build("stay", &files, &["a.js", "b.js"]);
    let entry = |name: &str| &out.iter().find(|(n, _)| n == name).unwrap().1;
    assert!(entry("a.js").contains(long) && entry("b.js").contains(long));
    assert!(!entry("b.js").contains("from"), "b.js loads a file it did not need: {}", entry("b.js"));
}
