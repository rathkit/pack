//! `--css-module-names`: what the classes of CSS modules are called in the page.

use std::process::{Command, Output};

fn build(name: &str, pattern: &str) -> (Output, String, String) {
    let dir = std::env::temp_dir().join(format!("rkp-cssnames-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.js"), "import a from './my card.module.css'; console.log(a.box);").unwrap();
    std::fs::write(dir.join("my card.module.css"), ".box { composes: base from './base.module.css'; composes: box from global; animation: turn 1s }\n@keyframes turn { to { top: 0 } }").unwrap();
    std::fs::write(dir.join("base.module.css"), ".base { top: 0 }").unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "a.js", "--minify", "--outdir", "out", "--css-module-names", pattern]).output().unwrap();
    let read = |file: &str| std::fs::read_to_string(dir.join("out").join(file)).unwrap_or_default().trim().to_string();
    let answer = (run, read("a.js"), read("a.css"));
    let answer = if answer.1.is_empty() { (answer.0, read("bundle.js"), read("bundle.css")) } else { answer };
    let _ = std::fs::remove_dir_all(&dir);
    answer
}

#[test]
fn a_pattern_names_the_classes() {
    let (run, js, css) = build("pattern", "[name]__[local]");
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    assert!(js.contains("my_card__box base__base box"), "{js}");
    assert_eq!(css, ".base__base{top:0}.my_card__box{animation:my_card__turn 1s}@keyframes my_card__turn{to{top:0}}");
}

#[test]
fn keyframes_are_exported() {
    let (_, js, _) = build("frames", "[name]__[local]");
    assert!(js.contains("turn:\"my_card__turn\""), "{js}");
}

#[test]
fn files_are_told_apart_by_the_hash() {
    let (_, js, css) = build("hash", "x-[local]-[hash]");
    let name = css.split(['{', '.']).find(|part| part.starts_with("x-box-")).expect("the class").to_string();
    assert!(name.len() > "x-box-".len() && js.contains(&name), "{css} {js}");
}

#[test]
fn a_pattern_without_the_class_is_an_error() {
    let (run, ..) = build("wrong", "[name]-[hash]");
    assert_eq!(run.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&run.stderr).contains("needs [local]"));
}
