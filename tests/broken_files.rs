//! A file with an error is reported once: what other files import from it is not called missing.
use std::process::Command;

#[test]
fn imports_of_a_file_with_an_error_are_not_reported() {
    let dir = std::env::temp_dir().join(format!("rathkit-broken-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in [
        ("a.js", "import { b } from './b.js';\nimport { c } from './through.js';\nimport { d } from './stars.js';\nimport { no } from './fine.js';\nconsole.log(b, c, d, no);\n"),
        ("b.js", "export const b = ;\n"),
        ("through.js", "export { b as c } from './b.js';\n"),
        ("stars.js", "export * from './b.js';\nexport * from './fine.js';\n"),
        ("fine.js", "export const fine = 1;\n"),
    ] {
        std::fs::write(dir.join(name), text).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_rkp")).args(["bundle", "a.js", "--outfile", "o.js", "--no-config"]).current_dir(&dir).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(!out.status.success());
    let errors: Vec<&str> = said.lines().filter(|line| line.contains("error:")).collect();
    assert_eq!(errors.len(), 2, "{said}");
    assert!(errors.iter().any(|line| line.starts_with("b.js:1:18:")), "{said}");
    assert!(errors.iter().any(|line| line.contains("'./fine.js' for import 'no'")), "{said}");
}
