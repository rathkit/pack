//! A conditional whose test is a negation is written the other way round, without the negation.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNT: AtomicUsize = AtomicUsize::new(0);

fn run(source: &str) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("rkp-swap-branches-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(dir.join("main.js"), source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--format=esm", "--minify", "--outfile", "o.js"]).env("RATHKIT_CACHE", "off").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let node = |f: &str| String::from_utf8_lossy(&Command::new("node").current_dir(&dir).arg(f).output().unwrap().stdout).into_owned();
    let (a, b) = (node("main.js"), node("o.js"));
    assert_eq!(a, b);
    let text = std::fs::read_to_string(dir.join("o.js")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (text, b)
}

#[test]
fn a_negated_test_is_written_without_the_negation() {
    let (text, out) = run("function f(a, b, c) { return !a ? b() : c(); }\nconsole.log(f(0, () => 'b', () => 'c'), f(1, () => 'b', () => 'c'));\n");
    assert_eq!(out, "b c\n");
    assert!(!text.contains('!'), "{text}");
}

#[test]
fn conditionals_inside_the_branches_that_move_are_written_the_same_way() {
    let (text, out) = run("function f(a, b) { return !a ? (!b ? 'x' : 'y') : !b ? 'z' : 'w'; }\nlet s = [];\nfor (const a of [0, 1]) for (const b of [0, 1]) s.push(f(a, b));\nconsole.log(s.join(''));\n");
    assert_eq!(out, "xyzw\n");
    assert!(!text.contains('!'), "{text}");
}

#[test]
fn a_double_negation_and_a_parenthesized_branch_are_left_alone() {
    let (_, out) = run("function f(a, b) { return !!a ? 1 : (b, 2); }\nconsole.log(f(1, 0), f(0, 0));\n");
    assert_eq!(out, "1 2\n");
}
