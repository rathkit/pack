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
