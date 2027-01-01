//! `--loader:.ext=copy`: the file is copied to the output, and what imports it imports the copy. And the export names of a CommonJS file, which Node reads
//! without running it.

use std::path::PathBuf;
use std::process::Command;

fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rkp-copy-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (file, text) in files {
        std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
        std::fs::write(dir.join(file), text).unwrap();
    }
    dir
}

fn build(dir: &PathBuf, args: &[&str]) {
    let _ = std::fs::remove_dir_all(dir.join("out"));
    let made = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(dir).arg("bundle").args(args).args(["--splitting", "--outdir=out"]).output().unwrap();
    assert!(made.status.success(), "{args:?}: {}", String::from_utf8_lossy(&made.stderr));
}

fn run(dir: &PathBuf, program: &str) -> String {
    let run = Command::new("node").current_dir(dir).args(["--input-type=module", "-e", program]).output().expect("node starts");
    format!("{}{}", String::from_utf8_lossy(&run.stdout).trim(), String::from_utf8_lossy(&run.stderr))
}

#[test]
fn imports_lead_to_the_copy() {
    let dir = folder(
        "leads",
        &[
            ("src/data.own.cjs", "module.exports = { value: 7 };\n"),
            ("src/index.js", "import data from './data.own.cjs';\nexport const taken = data.value;\nexport const required = require('./data.own.cjs').value;\nexport const lazy = () => import('./data.own.cjs');\n"),
        ],
    );
    for format in ["--format=cjs", "--format=esm"] {
        for flags in [&[][..], &["--minify"], &["--sourcemap"]] {
            build(&dir, &[&["src/index.js", format, "--entry-names=deep/[name]", "--loader:.cjs=copy"][..], flags].concat());
            let copies: Vec<String> = std::fs::read_dir(dir.join("out")).unwrap().map(|one| one.unwrap().file_name().to_string_lossy().into_owned()).filter(|name| name.ends_with(".cjs")).collect();
            assert_eq!(copies.len(), 1, "{format} {flags:?}");
            let text = std::fs::read_to_string(dir.join("out/deep/index.js")).unwrap();
            assert_eq!(text.matches(&format!("\"../{}\"", copies[0])).count(), 3, "{format} {flags:?}: {text}");
            std::fs::write(dir.join("out/package.json"), if format.ends_with("esm") { "{ \"type\": \"module\" }" } else { "{}" }).unwrap();
            assert!(!text.contains("rkp_copy"), "the folder is in a name: {text}");
            // (What was copied is what runs: the sources are out of the way.)
            std::fs::rename(dir.join("src"), dir.join("away")).unwrap();
            assert_eq!(run(&dir, "const { taken, required, lazy } = await import('./out/deep/index.js'); console.log(taken, required, (await lazy()).default.value);"), "7 7 7", "{format} {flags:?}: {text}");
            std::fs::rename(dir.join("away"), dir.join("src")).unwrap();
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn names_of_a_commonjs_file_can_be_imported() {
    let dir = folder("names", &[("index.js", "export const first = 1;\nexport function second() { return 2; }\nexport default 3;\n")]);
    for flags in [&[][..], &["--minify"], &["--minify", "--sourcemap"], &["--minify-identifiers"], &["--exports=auto", "--minify"], &["--target=es5", "--minify"]] {
        build(&dir, &[&["index.js", "--format=cjs"][..], flags].concat());
        assert_eq!(run(&dir, "import { first, second } from './out/index.js'; console.log(first, second());"), "1 2", "{flags:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
