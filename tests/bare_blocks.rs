//! A block that stands as a statement is written without its braces unless it declares something scoped to it (`let`, `const`, a class, a
//! function) or is labeled. Every program prints the same minified as written.

use std::process::Command;

fn same_as_node(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-bare-blocks-{}-{name}", std::process::id()));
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

fn wrap(body: &str) -> String {
    format!("const log = [];\nconst f = (...a) => log.push(a.join('-')), g = () => log.push('g');\nfunction t(a, b) {{\n{body}\n}}\nt(1, 2); t(0, 3);\nconsole.log(log.join(','));\n")
}

#[test]
fn a_block_of_plain_statements_loses_its_braces() {
    let text = same_as_node("plain", &wrap("f(a); { f(b); f(a + b); } f(0); return a;"));
    assert!(!text.contains("{f("), "{text}");
}

#[test]
fn nested_empty_and_var_blocks_lose_theirs() {
    same_as_node("nested", &wrap("{ { f(a); } { } { var q = b; f(q); } } f(q); return 1;"));
}

#[test]
fn a_block_that_declares_something_scoped_keeps_its_braces() {
    same_as_node("let", &wrap("{ let a = 5; f(a); } f(a);"));
    same_as_node("const", &wrap("{ const b = 7; f(b); } f(b);"));
    same_as_node("class", &wrap("{ class a { static x = 3; } f(a.x); } f(typeof a);"));
    same_as_node("function", &wrap("{ function h() { return 9; } f(h()); } f(typeof h);"));
    same_as_node("function_once", &wrap("f(a); { function h(x) { return x + 1; } f(h(b)); } f(a);"));
}

#[test]
fn a_labeled_block_keeps_its_braces_and_break_still_works() {
    same_as_node("label", &wrap("out: { f(a); if (a) break out; f(b); } f(0);"));
    same_as_node("loop", &wrap("for (let i = 0; i < 3; i++) { { if (i === 1) continue; f(i); } if (i === 2) break; }"));
}

#[test]
fn a_block_after_a_statement_without_a_semicolon_does_not_join_the_next_line() {
    // `x = a` then a block then `(g)()`: written without the braces the `(` must not continue the statement before it.
    same_as_node("asi", &wrap("let x = a\n{ f(x) }\n;(g)()\nreturn x"));
    same_as_node("asi2", &wrap("let x = a\n{ x = b }\n;[g][0]()\nreturn x"));
}

#[test]
fn blocks_in_a_switch_case_and_before_a_return() {
    same_as_node("switch", &wrap("switch (a) { case 1: { f('one'); break; } case 0: { f('zero'); } default: { f('d'); } } return 1;"));
    same_as_node("return", &wrap("{ f(a); } { f(b); return a + b; }"));
}
