//! `var a = 1; function f() {} var b = 2;` where `f` is written where it is called: the two declarations stand next to each other in the result
//! and are one (`var a = 1, b = 2;`). The program must print the same minified as written.

use std::process::Command;

fn same_as_node(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-joined-across-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(dir.join("a.js"), source).unwrap();
    let node = |file: &str| {
        let out = Command::new("node").current_dir(&dir).arg(file).output().unwrap();
        assert!(out.status.success(), "{file}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let expected = node("a.js");
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "a.js", "--format=esm", "--outfile", "o.js", "--minify"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let text = std::fs::read_to_string(dir.join("o.js")).unwrap();
    assert_eq!(node("o.js"), expected, "{text}");
    let verify = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["--minify-verify", "a.js"]).output().unwrap();
    assert!(verify.status.success(), "{}{}", String::from_utf8_lossy(&verify.stdout), String::from_utf8_lossy(&verify.stderr));
    text
}

#[test]
fn declarations_either_side_of_a_function_that_moves_are_one() {
    let text = same_as_node("one", "var a = Math.min;\nfunction f(x) { var y = x + 1; return y * 2; }\nvar b = Math.max;\nconsole.log(a(1, 2), b(1, 2), b(3, 4), a(5, 6), f(3));\n");
    assert!(text.contains("Math.min,") && text.contains("=Math.max"), "{text}");
}

#[test]
fn a_function_that_stays_keeps_the_declarations_apart() {
    let text = same_as_node("stays", "var a = Math.min;\nfunction f(x) { return x + 1; }\nvar b = Math.max;\nconsole.log(a(1, 2), b(1, 2), b(3, 4), a(5, 6), f(3), f(4));\n");
    assert!(text.matches("var ").count() >= 2 || text.contains("function"), "{text}");
}

#[test]
fn several_functions_that_move_in_a_row_between_declarations() {
    let text = same_as_node("several", "var a = Math.min;\nfunction f(x) { return x * 3 + 1; }\nfunction g(x) { var z = x - 1; return z * z; }\nvar b = Math.max;\nconsole.log(a(1, 2), b(1, 2), b(3, 4), a(5, 6), f(3), g(4));\n");
    assert!(text.contains("Math.min,") && text.contains("=Math.max"), "{text}");
}
