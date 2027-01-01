//! Files that are plain scripts (`--format iife --splitting`) have no more around them than they need.

use std::process::Command;

#[test]
fn a_script_has_no_more_around_it_than_it_needs() {
    let dir = std::env::temp_dir().join(format!("rkp-script-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("lazy.js"), "export const b = 2;\nexport default 3;\n").unwrap();
    let built = |code: &str, more: &[&str]| {
        std::fs::write(dir.join("a.js"), code).unwrap();
        let _ = std::fs::remove_dir_all(dir.join("out"));
        let made = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "a.js", "--format", "iife", "--splitting", "--outdir", "out", "--no-config", "--minify"]).args(more).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        let mut files: Vec<_> = std::fs::read_dir(dir.join("out")).unwrap().map(|file| file.unwrap().path()).collect();
        files.sort_by_key(|file| file.file_name().unwrap() != "a.js");
        files.iter().map(|file| std::fs::read_to_string(file).unwrap()).collect::<Vec<_>>()
    };
    // Nobody can read what a page's script exports.
    assert_eq!(built("export const z = 1;\nglobalThis.x = 2;", &[]), ["(()=>{\n\"use strict\";globalThis.x=2\n})();\n"]);
    assert_eq!(built("globalThis.x = 2;", &[]), ["(()=>{\nglobalThis.x=2\n})();\n"]);
    assert_eq!(built("export const z = 1;\nglobalThis.x = 2;", &["--target", "es5"]), ["(function () {\n\"use strict\";globalThis.x=2\n})();\n"]);
    // A library is read by its name, and CommonJS has its objects.
    assert!(built("export const z = 1;", &["--global-name", "Lib"])[0].contains("exports"));
    assert!(built("exports.a = 1; globalThis.x = exports.a;", &[])[0].contains("module"));
    // The function that gives the exports is in the entry once, and not in every file that is loaded later.
    let files = built("import('./lazy.js').then((m) => { globalThis.x = [m.b, m.default, m.__esModule]; });", &[]);
    assert!(files.len() == 2 && files[1].contains("require.give(exports,{") && !files[1].contains("defineProperty"), "{files:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// The code of the entry goes to another file when a lazy file reads from it. The entry still has to ask for that file, though nobody reads its exports.
#[test]
fn an_entry_runs_when_its_code_is_in_a_shared_file() {
    let dir = std::env::temp_dir().join(format!("rkp-script-entry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.js"), "console.log('entry');\nexport let state = 1;\nimport('./lazy.js').then((m) => m.read());\n").unwrap();
    std::fs::write(dir.join("lazy.js"), "import { state } from './a.js';\nexport const read = () => state;\n").unwrap();
    let made = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "a.js", "--format", "iife", "--splitting", "--outdir", "out", "--no-config"]).output().unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let shared = std::fs::read_dir(dir.join("out")).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).find(|name| name.starts_with("chunk-")).unwrap();
    let entry = std::fs::read_to_string(dir.join("out/a.js")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(entry.contains(&format!("\"{shared}\"")), "{entry}");
}
