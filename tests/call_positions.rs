//! A call written `(0, x.y)(...)` is, in a stack read with the source map, where the name of the function is.

use std::process::Command;

#[test]
fn a_call_through_a_module_is_where_its_name_is() {
    let dir = std::env::temp_dir().join(format!("rkp-call-positions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("fail.cjs"), "exports.fail = function () { throw new Error('on purpose') }\n").unwrap();
    std::fs::write(dir.join("main.js"), "import { fail } from './fail.cjs';\nfunction go() {\n  return [1].map(() => fail(1));\n}\ntry { go(); } catch (e) { console.log(e.stack); }\n").unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--outfile", "out.mjs", "--sourcemap"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    assert!(std::fs::read_to_string(dir.join("out.mjs")).unwrap().contains(".fail)(1)"));
    let out = Command::new("node").current_dir(&dir).args(["--enable-source-maps", "out.mjs"]).output().unwrap();
    let stack = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(stack.contains("main.js:3:24"), "{stack}{}", String::from_utf8_lossy(&out.stderr));
    let _ = std::fs::remove_dir_all(&dir);
}
