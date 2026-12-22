//! A bundle written in pieces is looked at once more, piece by piece: what one set of rewrites leaves to do shows only in the text they made.

use std::process::Command;

fn bundle(second: bool, source: &str) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("rkp-second-look-{}-{second}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(dir.join("main.js"), source).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_rkp"));
    c.current_dir(&dir).args(["bundle", "main.js", "--format=esm", "--minify", "--outfile", "o.js"]).env("RATHKIT_FRAGMENT_BYTES", "200").env("RATHKIT_CACHE", "off");
    if !second {
        c.env("RATHKIT_SECOND_ROUND", "off");
    }
    let out = c.output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let run = |f: &str| String::from_utf8_lossy(&Command::new("node").current_dir(&dir).arg(f).output().unwrap().stdout).into_owned();
    let (a, b) = (run("main.js"), run("o.js"));
    assert_eq!(a, b);
    let text = std::fs::read_to_string(dir.join("o.js")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (text, b)
}

#[test]
fn a_constant_written_in_place_is_folded_with_what_is_around_it() {
    let mut src = String::new();
    for i in 0..12 {
        src.push_str(&format!("function f{i}(x) {{ const A = {}; const B = 3; return x * (A + B) + (A - 1); }}\nconsole.log(f{i}({i}));\n", i + 4));
    }
    let (off, _) = bundle(false, &src);
    let (on, _) = bundle(true, &src);
    assert!(on.len() < off.len(), "{} !< {}\n{on}", on.len(), off.len());
}

#[test]
fn a_bundle_that_is_not_cut_is_looked_at_again_as_a_whole() {
    // Small enough to be written in one piece: the constants of the top level are read only here.
    let src = "const A = 7;\nconst B = 3;\nfunction f(x) { const C = 5; return x * (C + B) + (A - 1); }\nconsole.log(f(2));\n";
    let dir = std::env::temp_dir().join(format!("rkp-second-look-whole-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(dir.join("main.js"), src).unwrap();
    let run = |off: bool| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_rkp"));
        c.current_dir(&dir).args(["bundle", "main.js", "--format=esm", "--minify", "--outfile", "o.js"]).env("RATHKIT_CACHE", "off");
        if off {
            c.env("RATHKIT_SECOND_ROUND", "off");
        }
        assert!(c.output().unwrap().status.success());
        let node = Command::new("node").current_dir(&dir).arg("o.js").output().unwrap();
        (std::fs::read_to_string(dir.join("o.js")).unwrap(), String::from_utf8_lossy(&node.stdout).into_owned())
    };
    let ((off, off_out), (on, on_out)) = (run(true), run(false));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(off_out, on_out);
    assert!(on.len() <= off.len(), "{on} / {off}");
}

/// A line that throws, after text the second look changed: the stack trace of the minified file, read through its map, names the source line.
fn throws_at_the_right_line(fragment_bytes: Option<&str>) {
    let mut src = String::new();
    for i in 0..10 {
        src.push_str(&format!("function f{i}(x) {{\n  const A = {};\n  const B = 3;\n  return x * (A + B) + (A - 1);\n}}\nconsole.log(f{i}({i}));\n", i + 4));
    }
    let boom = src.lines().count() + 5;
    src.push_str("function boom(v) {\n  const A = 5;\n  const B = 6;\n  if (v > A + B - 1) {\n    throw new Error('late');\n  }\n}\n");
    src.push_str("boom(100);\n");
    let dir = std::env::temp_dir().join(format!("rkp-second-look-map-{}-{}", std::process::id(), fragment_bytes.is_some()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(dir.join("main.js"), &src).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_rkp"));
    c.current_dir(&dir).args(["bundle", "main.js", "--format=esm", "--minify", "--sourcemap", "--outfile", "o.js"]).env("RATHKIT_CACHE", "off");
    if let Some(bytes) = fragment_bytes {
        c.env("RATHKIT_FRAGMENT_BYTES", bytes);
    }
    let out = c.output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let run = Command::new("node").current_dir(&dir).args(["--enable-source-maps", "o.js"]).output().unwrap();
    let stderr = String::from_utf8_lossy(&run.stderr).into_owned();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(stderr.contains(&format!("main.js:{boom}")), "expected main.js:{boom} in\n{stderr}");
}

#[test]
fn the_map_still_points_at_the_source_after_the_second_look() {
    throws_at_the_right_line(None);
    throws_at_the_right_line(Some("200"));
}

/// Bundles `source` in pieces of `piece` bytes, the big function of each cut in parts of `bytes`, and checks it prints what the source does.
fn in_stretches(name: &str, piece: &str, bytes: &str, source: &str) {
    let dir = std::env::temp_dir().join(format!("rkp-stretches-{}-{name}-{piece}-{bytes}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(dir.join("main.js"), source).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_rkp"));
    c.current_dir(&dir).args(["bundle", "main.js", "--format=esm", "--minify", "--outfile", "o.js"]);
    c.env("RATHKIT_FRAGMENT_BYTES", piece).env("RATHKIT_FRAGMENTS", "strict").env("RATHKIT_CACHE", "off").env("RATHKIT_STRETCH_BYTES", bytes);
    let out = c.output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let run = |f: &str| {
        let out = Command::new("node").current_dir(&dir).arg(f).output().unwrap();
        assert!(out.status.success(), "{f}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert_eq!(run("main.js"), run("o.js"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A long function among others, whose statements read and write the same names.
fn long_function(first: &str) -> String {
    let mut src = String::from("function before(x) { if (x > 2) { console.log('before', x); console.log(x); } }\n");
    src.push_str(&format!("function long(p, q) {{\n{first}\n  var total = 0;\n  let last;\n"));
    for i in 0..14 {
        src.push_str(&format!("  function step{i}(x) {{ const A = {}; const B = 3; total += x * (A + B) + (A - 1); last = 's{i}'; return total; }}\n", i + 4));
        src.push_str(&format!("  if (p > {i}) {{ step{i}(q); console.log(last, total); }}\n  var v{i} = step{i}({i})\n"));
    }
    src.push_str("  if (q) { return [total, last, v3]; }\n  return null;\n}\n");
    src.push_str("var after = function (x) { return x + 1; };\nbefore(1); before(5);\nconsole.log(long(6, 2), long(9, 0), after(1));\n");
    src
}

#[test]
fn a_long_function_looked_at_in_parts_runs_as_before() {
    let src = long_function("  'use strict';\n  console.log(this === undefined, arguments.length);");
    for bytes in ["1", "150", "600"] {
        in_stretches("long", "200", bytes, &src);
    }
}

#[test]
fn the_text_after_a_function_that_was_cut_starts_a_statement_of_its_own() {
    // A piece of a function and what follows it, which ends in a `;`, and then another piece.
    let mut src = String::new();
    for i in 0..30 {
        src.push_str(&format!("function g{i}(x) {{ if (x > 3) {{ console.log('g{i}', x); console.log(x + 1); }} if (x > 5) console.log('big'); return x + {i}; }}\nvar w{i} = [g{i}({i}), g{i}(4)];\n"));
    }
    src.push_str("console.log(");
    src.push_str(&(0..30).map(|i| format!("w{i}[0], w{i}[1]")).collect::<Vec<_>>().join(", "));
    src.push_str(");\n");
    for piece in ["150", "300", "900"] {
        for bytes in ["1", "60"] {
            in_stretches("after", piece, bytes, &src);
        }
    }
}

#[test]
fn a_function_with_eval_is_not_cut() {
    let src = long_function("  var Math = { max: function (a) { console.log('own max', a); return a; } };\n  Math.max(3);\n  console.log(eval('Math.max(4)'));");
    in_stretches("eval", "200", "1", &src);
}
