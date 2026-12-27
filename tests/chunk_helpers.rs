//! Each file of a build of several files has the helper functions it uses and no others.

use std::process::Command;

#[test]
fn a_file_has_only_the_helpers_it_uses() {
    let dir = std::env::temp_dir().join(format!("rkp-chunk-helpers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in [
        ("package.json", "{ \"type\": \"module\" }"),
        ("old.cjs", "exports.v = 1;\n"),
        ("space.js", "export const x = 5; export const y = [x, 6];\n"),
        ("a.js", "import * as all from './space.js'; import old from './old.cjs'; console.log(Object.entries(all).join(), old.v); import('./lazy.js').then((l) => console.log(l.z));\n"),
        ("b.js", "console.log('b');\n\nfunction fail(text) {\n  throw new Error(text);\n}\ntry { fail('here'); } catch (e) { console.log(/b\\.js:4:\\d+/.test(e.stack)); }\nimport('./lazy.js').then((l) => console.log(l.z));\n"),
        ("lazy.js", "export const z = 9;\n"),
    ] {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let said = |file: &str| {
        let run = Command::new("node").current_dir(&dir).args(["--enable-source-maps", file]).output().expect("node starts");
        assert!(run.status.success(), "{file}: {}", String::from_utf8_lossy(&run.stderr));
        String::from_utf8_lossy(&run.stdout).into_owned()
    };
    for flags in [&[][..], &["--minify"], &["--sourcemap"], &["--sourcemap", "--minify"], &["--sourcemap=inline"]] {
        let _ = std::fs::remove_dir_all(dir.join("out"));
        let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "a.js", "b.js", "--splitting", "--outdir", "out"]).args(flags).output().unwrap();
        assert!(run.status.success(), "{flags:?}: {}", String::from_utf8_lossy(&run.stderr));
        assert_eq!(said("out/a.js"), said("a.js"), "{flags:?}");
        if flags.iter().any(|f| f.starts_with("--sourcemap")) {
            assert_eq!(said("out/b.js"), said("b.js"), "{flags:?}");
        }
        for entry in std::fs::read_dir(dir.join("out")).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if name.ends_with(".js") {
                let text = std::fs::read_to_string(&path).unwrap();
                assert_eq!(text.contains("toStringTag") || text.contains("exports:"), name == "a.js", "{name}: {text}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
