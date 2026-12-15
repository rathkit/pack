//! `{__proto__}` makes a property of that name. Written out after a rename it must still do that, not set the prototype.

use std::process::Command;

#[test]
fn a_renamed_proto_shorthand_is_still_a_property() {
    let dir = std::env::temp_dir().join(format!("rkp-proto-shorthand-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(dir.join("m.js"), "const __proto__ = 1; export const o = { __proto__ };\nexport function f() { var __proto__ = 2; return { __proto__ }; }\nexport function g({ __proto__ }) { return typeof __proto__; }\n").unwrap();
    std::fs::write(dir.join("a.js"), "import { o, f, g } from './m.js';\nconsole.log(Object.keys(o), Object.keys(f()), g({}));\n").unwrap();
    let node = |file: &str| String::from_utf8(Command::new("node").current_dir(&dir).arg(file).output().unwrap().stdout).unwrap();
    let expected = node("a.js");
    for (out, extra) in [("plain.js", None), ("min.js", Some("--minify"))] {
        let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "a.js", "--format=esm", "--no-config", "--outfile", out]).args(extra).output().unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        assert_eq!(node(out), expected, "{}", std::fs::read_to_string(dir.join(out)).unwrap());
    }
    let verify = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["--minify-verify", "m.js"]).output().unwrap();
    assert!(verify.status.success(), "{}{}", String::from_utf8_lossy(&verify.stdout), String::from_utf8_lossy(&verify.stderr));
    let _ = std::fs::remove_dir_all(&dir);
}
