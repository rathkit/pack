//! `export default false;`, as an environment shim writes its flags, decides branches in the modules that import it.

use std::process::Command;

#[test]
fn a_default_exported_flag_removes_the_branch_it_decides() {
    let dir = std::env::temp_dir().join(format!("rkp-default-flag-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in [
        ("package.json", "{\"type\":\"module\"}"),
        ("flag.js", "export default false;\n"),
        ("env.js", "export { default as DEV } from './flag.js';\n"),
        ("main.js", "import * as ns from './flag.js';\nimport { DEV } from './env.js';\nif (DEV) console.log('only in development');\nconsole.log(DEV ? 'x' : 'y', ns.default);\n"),
    ] {
        std::fs::write(dir.join(name), text).unwrap();
    }
    let node = |file: &str| String::from_utf8(Command::new("node").current_dir(&dir).arg(file).output().unwrap().stdout).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--format=esm", "--minify", "--no-config", "--outfile", "out.js"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let out = std::fs::read_to_string(dir.join("out.js")).unwrap();
    assert!(!out.contains("only in development"), "{out}");
    assert_eq!(node("out.js"), node("main.js"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}
