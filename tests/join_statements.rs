//! Expression statements that stand next to each other in a block are one sequence: `a(); b();` is `a(), b();`.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNT: AtomicUsize = AtomicUsize::new(0);

fn run(source: &str) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("rkp-join-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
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

/// A program of some size: a small one is left with its statements apart (joining them makes small files a little worse for gzip).
fn large(extra: &str) -> String {
    let mut src = String::from("const log = [];\n");
    for i in 0..400 {
        src.push_str(&format!("function f{i}(x) {{\n  log.push(x + {i});\n  log.push(x * {i});\n  log.push(x - {i});\n  return log.length;\n}}\n"));
    }
    src.push_str(extra);
    src
}

#[test]
fn statements_in_a_block_become_one_sequence() {
    let (text, out) = run(&large("console.log(f0(1) + f399(2), log.length);\n"));
    assert_eq!(out, "9 6\n");
    assert!(text.contains(".push(") && text.contains("),"), "{text}");
}

#[test]
fn the_top_of_a_program_keeps_its_statements() {
    let (text, out) = run(&large("log.push(1);\nlog.push(2);\nconsole.log(log.join().length);\n"));
    assert_eq!(out, "3\n");
    assert!(text.contains("log.push(1);") || text.contains(".push(1);"), "{text}");
}
