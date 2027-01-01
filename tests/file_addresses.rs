//! `new URL("./file", import.meta.url)` copies the file, whatever importing it would give. Only scripts stay as they are written.
use std::process::Command;

#[test]
fn a_file_that_has_a_loader_is_copied_too() {
    let dir = std::env::temp_dir().join(format!("rkp-addresses-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let kinds = ["txt", "md", "html", "css", "json", "xml"];
    for kind in kinds {
        std::fs::write(dir.join(format!("a.{kind}")), format!("{{\"text\":\"{kind}\"}}")).unwrap();
    }
    let reads: String = kinds.iter().map(|kind| format!("console.log(readFileSync(new URL('./a.{kind}', import.meta.url), 'utf8'));\n")).collect();
    // (The same file, imported, is still a text and an object.)
    std::fs::write(dir.join("in.mjs"), format!("import {{ readFileSync }} from 'node:fs';\nimport text from './a.txt';\nimport data from './a.json';\n{reads}console.log(text, data.text);\n")).unwrap();
    for more in [&[][..], &["--minify"]] {
        let out = dir.join("out");
        let _ = std::fs::remove_dir_all(&out);
        let built = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "in.mjs", "--format", "esm", "--outdir", "out", "--out-extension:.js=.mjs"]).args(more).output().unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        let program = std::fs::read_dir(&out).unwrap().map(|file| file.unwrap().path()).find(|file| file.extension().is_some_and(|e| e == "mjs")).unwrap();
        let ran = Command::new("node").arg(&program).output().unwrap();
        let said = String::from_utf8_lossy(&ran.stdout).replace('\r', "");
        let wanted: String = kinds.iter().map(|kind| format!("{{\"text\":\"{kind}\"}}\n")).collect();
        assert_eq!(said, format!("{wanted}{{\"text\":\"txt\"}} json\n"), "{}", String::from_utf8_lossy(&ran.stderr));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
