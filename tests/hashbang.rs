//! The `#!` line of an entry says what runs the file: it stays the first line of the output.

use std::process::Command;

#[test]
fn the_first_line_of_a_program_stays() {
    let dir = std::env::temp_dir().join(format!("rkp-hashbang-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("tool.js"), "#!/usr/bin/env node\r\nimport { v } from './v.js';\nconsole.log(v);\n").unwrap();
    std::fs::write(dir.join("common.cjs"), "#!/usr/bin/env node\nconsole.log(1);\n").unwrap();
    std::fs::write(dir.join("v.js"), "#!/usr/bin/env other\nexport const v = 1;\n").unwrap();
    for (file, args) in [
        ("tool.js", &["--format=esm"][..]),
        ("tool.js", &["--format=esm", "--minify", "--sourcemap"]),
        ("tool.js", &["--format=cjs", "--minify"]),
        ("tool.js", &["--format=iife", "--banner:js=/* mine */"]),
        ("tool.js", &["--format=cjs", "--banner:js=#!/usr/bin/env node"]),
        ("common.cjs", &["--format=cjs"]),
        ("common.cjs", &["--no-bundle", "--minify"]),
    ] {
        let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", file, "--outfile", "o.mjs"]).args(args).env("RATHKIT_CACHE", "off").output().unwrap();
        assert!(run.status.success(), "{args:?}: {}", String::from_utf8_lossy(&run.stderr));
        let code = std::fs::read_to_string(dir.join("o.mjs")).unwrap();
        assert!(code.starts_with("#!/usr/bin/env node\n"), "{file} {args:?}: {code}");
        assert_eq!(code.matches("#!").count(), 1, "{file} {args:?}: {code}");
        let out = dir.join(if args[0] == "--format=cjs" { "o.cjs" } else { "o.mjs" });
        std::fs::write(&out, &code).unwrap();
        let ran = Command::new("node").arg(&out).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&ran.stdout), "1\n", "{file} {args:?}: {}\n{code}", String::from_utf8_lossy(&ran.stderr));
    }
    // A map knows of the line: `v` of `console.log(v)` is on the third line of the source.
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "tool.js", "--format=esm", "--sourcemap", "--outfile", "m.js"]).output().unwrap();
    assert!(run.status.success());
    let map = std::fs::read_to_string(dir.join("m.js.map")).unwrap();
    assert!(map.contains("\"mappings\": \";") || map.contains("\"mappings\":\";"), "{map}");
    let _ = std::fs::remove_dir_all(&dir);
}
