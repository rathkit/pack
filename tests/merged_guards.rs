//! Guards that do the same are made one (`if (a || b) return 0;`), and returns are joined into one: not both with the same `if`.

use std::process::Command;

#[test]
fn a_guard_that_was_made_one_with_the_next_keeps_its_value() {
    let guards = ["if (a === 0) return 0;", "if (a === 0) { return 0 }", "if (b > a) return 0;", "if (b > a) { return 0\n}", "if (c) return 1;", "if (c) return;", "if (a) { r.push(1); return 0 }", "r.push(2);"];
    let ends = ["return c;", "if (c > 0) return a; else return b;", "if (c > 0) { return a + b } else { return b }", "if (c > 0) return 0; else if (b) return 3; else return b;", "if (c) return 0;", "r.push(3);", "if (c) { r.push(4) } else return 5;"];
    let mut source = String::from("const all = [];\nlet r = [];\n");
    for x in guards {
        for y in guards {
            for z in ["", "if (a === 0) return 0;", "if (b) { return 0 }", "r.push(6);"] {
                for end in ends {
                    source.push_str(&format!("all.push(function (a, b, c) {{ {x} {y} {z} {end} }});\n"));
                }
            }
        }
    }
    source.push_str("all.forEach((f, i) => { for (const a of [0, 1, 2]) for (const b of [0, 3]) for (const c of [0, 1]) { r = []; const v = f(a, b, c); console.log(i, String(v), r.join()); } });\n");
    let dir = std::env::temp_dir().join(format!("rkp-merged-guards-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.mjs"), &source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.mjs", "--format=esm", "--minify", "--outfile", "o.mjs"]).env("RATHKIT_CACHE", "off").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let run = |f: &str| {
        let out = Command::new("node").current_dir(&dir).arg(f).output().unwrap();
        assert!(out.status.success(), "{f}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let (a, b) = (run("main.mjs"), run("o.mjs"));
    let _ = std::fs::remove_dir_all(&dir);
    if let Some((x, y)) = a.lines().zip(b.lines()).find(|(x, y)| x != y) {
        panic!("prints {x}, and minified {y}");
    }
    assert_eq!(a.lines().count(), b.lines().count());
}
