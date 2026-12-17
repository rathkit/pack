//! `if (a) { if (b) c(); } else d();`: the braces keep the `else` with the outer `if`. When the inner `if` is written as an expression
//! (`b&&c()`) it can no longer take the `else`, so they go; when it is not, or the body ends in another `if` (inside a loop or a label),
//! they stay. Every program prints the same minified as written, for all the combinations of what it tests.

use std::process::Command;

fn same_as_node(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-else-after-{}-{name}", std::process::id()));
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
    assert!(!expected.trim().is_empty());
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "a.js", "--format=esm", "--outfile", "o.js", "--minify"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let text = std::fs::read_to_string(dir.join("o.js")).unwrap();
    assert_eq!(node("o.js"), expected, "{text}");
    let verify = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["--minify-verify", "a.js"]).output().unwrap();
    assert!(verify.status.success(), "{}{}", String::from_utf8_lossy(&verify.stdout), String::from_utf8_lossy(&verify.stderr));
    text
}

/// Calls `f(a, b)` for the four combinations and logs what happens.
fn driver(body: &str) -> String {
    format!("const log = [];\nconst c = () => log.push('c'), d = () => log.push('d'), e = () => log.push('e');\n{body}\nfor (const a of [0, 1]) for (const b of [0, 1]) {{ log.push(`${{a}}${{b}}`); f(a, b, c, d, e); }}\nconsole.log(log.join(','));\n")
}

#[test]
fn an_inner_if_written_as_an_expression_does_not_need_braces() {
    let text = same_as_node("expr", &driver("function f(a, b, c, d) { if (a) { if (b) { c(); } } else { d(); } }"));
    assert!(!text.contains("{c()}") && !text.contains("{b&&c()}"), "{text}");
}

#[test]
fn braces_stay_where_the_body_ends_in_an_if_without_else() {
    same_as_node("open", &driver("function f(a, b, c, d) { if (a) { if (b) c(); else return; if (b) c(); } else d(); }"));
    same_as_node("loop", &driver("function f(a, b, c, d) { if (a) { for (let i = 0; i < 1; i++) if (b) c(); } else d(); }"));
    same_as_node("label", &driver("function f(a, b, c, d) { if (a) { out: if (b) { c(); break out; } } else d(); }"));
    same_as_node("while", &driver("function f(a, b, c, d) { if (a) { let n = 0; while (n++ < 1) if (b) c(); } else d(); }"));
}

#[test]
fn a_lexical_declaration_or_a_statement_that_is_not_an_if_keeps_its_braces() {
    same_as_node("let", &driver("function f(a, b, c, d) { if (a) { let x = b; if (x) c(); } else d(); }"));
    same_as_node("else_if", &driver("function f(a, b, c, d, e) { if (a) { if (b) c(); else e(); } else d(); }"));
    same_as_node("chain", &driver("function f(a, b, c, d, e) { if (a) { if (b) { c(); } else if (a) { e(); } } else { d(); } }"));
}

#[test]
fn the_else_binds_to_the_right_if_when_the_inner_if_has_a_test_that_is_not_an_expression_form() {
    same_as_node("seq", &driver("function f(a, b, c, d) { if (a) { if (b) { c(), c(); } } else { d(), d(); } }"));
    same_as_node("assign", &driver("function f(a, b, c, d) { let x; if (a) { if (b) { x = c(); } } else { x = d(); } log.push(x); }"));
}
