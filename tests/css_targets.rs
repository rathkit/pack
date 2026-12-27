//! The CSS shorthands that older browsers do not have (`inset`, `gap`, `margin-inline`, two-value `overflow`) are written only when the
//! target names browsers that all have them.

use std::process::Command;

const SHEET: &str = ".a{top:0;right:0;bottom:0;left:0;row-gap:1px;column-gap:1px;margin-inline-start:2px;margin-inline-end:2px;overflow-x:hidden;overflow-y:hidden}\n";

fn build(name: &str, target: Option<&str>) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-csstarget-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.css"), SHEET).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rkp"));
    cmd.current_dir(&dir).args(["bundle", "a.css", "--minify", "--outfile", "out.css"]);
    if let Some(t) = target {
        cmd.arg(format!("--target={t}"));
    }
    let run = cmd.output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    by_name(std::fs::read_to_string(dir.join("out.css")).unwrap().trim())
}

/// The one rule of `css` with its declarations by name: which order they are written in is chosen by size, and is not what is asked here.
fn by_name(css: &str) -> String {
    let inner = css.strip_prefix(".a{").and_then(|c| c.strip_suffix('}')).expect("one rule");
    let mut list: Vec<&str> = inner.split(';').collect();
    list.sort_unstable();
    format!(".a{{{}}}", list.join(";"))
}

#[test]
fn with_no_browsers_named_the_longhands_stay() {
    let written = by_name(SHEET.trim());
    for (name, target) in [("none", None), ("esnext", Some("esnext")), ("year", Some("es2020")), ("node", Some("node20")), ("ie", Some("ie11"))] {
        assert_eq!(build(name, target), written, "{name}");
    }
}

#[test]
fn browsers_that_all_have_them_get_the_shorthands() {
    assert_eq!(build("new", Some("chrome100,safari15,firefox100")), by_name(".a{inset:0;gap:1px;margin-inline:2px;overflow:hidden}"));
}

#[test]
fn one_older_browser_keeps_back_what_it_lacks() {
    // Safari 13.1 has the two-value overflow, and none of the other three.
    assert_eq!(build("old", Some("chrome100,safari13.1")), by_name(".a{top:0;right:0;bottom:0;left:0;row-gap:1px;column-gap:1px;margin-inline-start:2px;margin-inline-end:2px;overflow:hidden}"));
    // Safari 14 (not 14.1) is the same: 14.1 is where inset, the logical shorthands and flex gap came in.
    assert_eq!(build("safari14", Some("safari14")), build("old", Some("chrome100,safari13.1")));
    assert_eq!(build("safari141", Some("safari14.1")), by_name(".a{inset:0;gap:1px;margin-inline:2px;overflow:hidden}"));
}

/// No line break after a statement, at the end and before the next sheet.
#[test]
fn a_sheet_that_ends_with_a_statement_has_no_line_break_after_it() {
    let dir = std::env::temp_dir().join(format!("rkp-cssend-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("one.css"), "@tailwind utilities;\n").unwrap();
    std::fs::write(dir.join("two.css"), "@import './one.css';\n.a { color: red }\n").unwrap();
    for (entry, wanted) in [("one.css", "@tailwind utilities;"), ("two.css", "@tailwind utilities;.a{color:red}")] {
        let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", entry, "--minify", "--no-config", "--outfile", "out.css"]).output().unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        assert_eq!(std::fs::read_to_string(dir.join("out.css")).unwrap(), wanted);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
