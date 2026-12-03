//! A line break that stood for a `;` before a token that the minifier leaves out stands for it before the next thing written, unless that
//! cannot start a statement: a `;` before `)` is a syntax error. Each program is run in Node as written and minified and must print the same.

use std::process::Command;

fn same_as_node(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-asi-carry-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(dir.join("a.js"), source).unwrap();
    let node = |file: &str| {
        let out = Command::new("node").current_dir(&dir).arg(file).output().unwrap();
        assert!(out.status.success(), "{file}: {}\n{}", String::from_utf8_lossy(&out.stderr), std::fs::read_to_string(dir.join(file)).unwrap());
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let expected = node("a.js");
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "a.js", "--format=esm", "--outfile", "o.js", "--minify"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let text = std::fs::read_to_string(dir.join("o.js")).unwrap();
    assert_eq!(node("o.js"), expected, "{text}");
    text
}

#[test]
fn a_block_arrow_that_becomes_a_conditional_leaves_no_semicolon_before_the_closing_parenthesis() {
    let source = r#"
const k = (v) => JSON.parse(JSON.stringify(v));
const target = { go: (...args) => args.map((f) => typeof f === 'function' ? f(2, 3) : f) };
function wrap(node) {
  return (...args) => {
    return node.go(
      ...args.map(i => {
        if (typeof i === 'function') {
          return (child, index) => i(child + 1, index)
        } else {
          return i
        }
      })
    )
  }
}
const items = [1, [2], { v: 3 }].map(k);
console.log(JSON.stringify(wrap(target)(...items, (a, b) => a + b)));
const list = [1, 2, 3].map((n) => {
  if (n > 1) {
    return n * 2
  } else {
    return n
  }
});
console.log(list.join());
"#;
    let text = same_as_node("closing-paren", source);
    assert!(!text.contains(";)"), "{text}");
}
