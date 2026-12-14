//! A minified chunk ends with the comment that names its map; one that is not minified keeps the newline after it.

use std::process::Command;

#[test]
fn minified_output_ends_with_the_comment_that_names_its_map() {
    let dir = std::env::temp_dir().join(format!("rkp-map-comment-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.js"), "console.log(1);\n").unwrap();
    for (flags, end) in [(vec!["--minify"], ".map"), (vec![], ".map\n")] {
        let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--format=esm", "--sourcemap", "--outfile", "o.mjs"]).args(flags).output().unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        let out = std::fs::read_to_string(dir.join("o.mjs")).unwrap();
        assert!(out.ends_with(&format!("//# sourceMappingURL=o.mjs{end}")), "{out:?}");
    }
}
