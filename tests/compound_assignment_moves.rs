//! `var f = g(); a += 'x' + f;` is `a += 'x' + g();` when nothing but this function can reach `a`: `a` is read first either way, and the value
//! cannot change it. Where a function inside reads or writes `a`, or the value writes it, the declaration stays. The program must print the same.

use std::process::Command;

fn same_as_node(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-compound-{}-{name}", std::process::id()));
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

#[test]
fn a_value_moves_into_the_right_side_of_a_compound_assignment() {
    let text = same_as_node(
        "moves",
        "const log = [];\nfunction f(t, s) { var v = ('' + t).replace(/x/, 'y'); s += ';c=\"' + v + '\"'; return s; }\nfunction g(t, n) { let v = t.next(); n += v; return n; }\nlog.push(f('axb', 'p'), g({ next: () => 3 }, 4));\nconsole.log(JSON.stringify(log));\n",
    );
    assert!(!text.contains("var ") && !text.contains("let v"), "{text}");
}

#[test]
fn a_name_that_a_function_inside_reaches_stays_where_it_was() {
    same_as_node(
        "captured",
        "const log = [];\nfunction f(t, s) { var v = t.next(); const bump = () => { s = s + '!'; }; s += 'x' + v; bump(); return s; }\nfunction g(t, s) { const bump = () => { s = s + '?'; }; var v = (bump(), 2); s += v; return s; }\nlog.push(f({ next: () => 1 }, 'a'), g({}, 'b'));\nconsole.log(JSON.stringify(log));\n",
    );
}

#[test]
fn a_value_that_writes_the_name_stays_where_it_was() {
    same_as_node(
        "writes",
        "const log = [];\nfunction f(t, s) { var v = s++; s += 1 + v; return s; }\nfunction g(t, s) { var v = (s = 'z') + t; s += v; return s; }\nlog.push(f(0, 5), g('t', 'q'));\nconsole.log(JSON.stringify(log));\n",
    );
}
