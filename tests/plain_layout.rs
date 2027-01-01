//! Text written as it was read is indented with one tab for each level, and what is inside a string stays as it was.

use std::process::Command;

fn bundle(name: &str, source: &str) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("rkp-layout-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.js"), source).unwrap();
    let out = dir.join("out.mjs");
    let made = Command::new(env!("CARGO_BIN_EXE_rkp")).arg("bundle").arg(dir.join("main.js")).arg("--outfile").arg(&out).arg("--no-config").output().unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let text = std::fs::read_to_string(&out).unwrap();
    let ran = Command::new("node").arg(&out).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    std::fs::remove_dir_all(&dir).unwrap();
    (text, ran)
}

const SOURCE: &str = "function outer(a) {
    if (a) {
        const t = `one
    two ${a}
        three`;

        console.log(JSON.stringify(t), \"con\\
      tinued\", String.raw`x
      y`);
    }
}
outer(1);
";

#[test]
fn indentation_is_one_tab_per_level_and_strings_are_untouched() {
    let (text, ran) = bundle("tabs", SOURCE);
    assert!(text.contains("\n\tif (a) {\n\t\tconst t = `one\n    two ${a}\n        three`;\n"), "{text:?}");
    assert!(text.contains("\n\n\t\tconsole.log("), "{text:?}");
    assert!(text.contains("\"con\\\n      tinued\""), "{text:?}");
    assert!(text.contains("`x\n      y`);\n\t}\n}\n"), "{text:?}");
    if !ran.is_empty() {
        assert_eq!(ran, "\"one\\n    two 1\\n        three\" con      tinued x\n      y\n");
    }
}

const WRAPPED: &str = "function f(a, b) {
  return (
    a +
    b
  );
}
const x = 1
const list = [
  f(1,
    2),
  'a,',
  /[(]/.source, // kept apart: not joined across
];
const object = {
  one: 1,
  two: x
    ? 'yes'
    : 'no',
};
function g() {
  return
  x
}
const n = x
++globalThis.count
const s = 'abc'
  .toUpperCase()
  .length
const value = 1
  .toString()
console.log(
  list,
  object, g(), n, s, value,
  object.two ===
    'yes' &&
    !x
);
";

#[test]
fn wrapped_lines_are_joined_where_the_break_means_nothing() {
    let (text, ran) = bundle("joins", WRAPPED);
    assert!(text.contains("\treturn a + b;\n"), "{text:?}");
    assert!(text.contains("[f(1, 2), 'a,', /[(]/.source];"), "{text:?}");
    assert!(text.contains("{ one: 1, two: x ? 'yes' : 'no' };"), "{text:?}");
    assert!(text.contains("'abc'.toUpperCase().length;\n"), "{text:?}");
    // (What stands after the `return` never runs.)
    assert!(text.contains("\treturn\n}") && !text.contains("return x"), "{text:?}");
    assert!(text.contains("const n = x;\n++globalThis.count;\n"), "{text:?}");
    assert!(text.contains("= 1\n\t.toString()"), "{text:?}");
    if !ran.is_empty() {
        assert!(ran.contains("'a,'") && ran.contains("two: 'yes'"), "{ran}");
    }
}
