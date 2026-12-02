//! A `return;` that ends a function body does what falling off the end does, and is not written. A `return;` anywhere else, or with a value,
//! stays. Each program is run in Node as written and minified and must print the same.

use std::process::Command;

fn same_as_node(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-trailing-return-{}-{name}", std::process::id()));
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
    let verify = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["--minify-verify", "a.js"]).output().unwrap();
    let report = format!("{}{}", String::from_utf8_lossy(&verify.stdout), String::from_utf8_lossy(&verify.stderr));
    assert!(verify.status.success(), "{report}");
    text
}

#[test]
fn a_return_at_the_end_of_a_function_body_is_not_written() {
    let source = r#"
const k = (v) => JSON.parse(JSON.stringify(v));
const log = [];
function plain(x) { log.push('plain' + x.n); return; }
function afterLoop(x) { for (let i = 0; i < x.n; i++) { if (i === 5) return i; } return; }
const arrow = (x) => { log.push('arrow' + x.n); return; };
const object = { method(x) { log.push('method' + x.n); return; }, get g() { log.push('get'); return; } };
class C { run(x) { log.push('class' + x.n); return; } static make() { log.push('make'); return; } }
function* gen(x) { yield x.n; return; }
async function wait(x) { log.push('async' + x.n); return; }
function viaTry(x) { try { log.push('try' + x.n); } finally { log.push('finally'); } return; }
function nested(x) { function inner() { log.push('inner'); return; } inner(); return; }
function onlyReturn() { return; }
function nothingA(x) { log.push('a' + x.n); return undefined; }
function nothingB(x) { log.push('b' + x.n); return void 0; }
function nothingC(x) { for (const i of x.list) { if (i < 0) return undefined; } return undefined; }
const arrowNothing = () => { return undefined; };
const arrowTwo = (x) => { log.push('t' + x.n); return undefined; };
function lineBreaks(x) {
  log.push('lines' + x.n)
  return
}
plain(k({ n: 1 })); afterLoop(k({ n: 9 })); afterLoop(k({ n: 2 })); arrow(k({ n: 3 })); object.method(k({ n: 4 })); object.g; new C().run(k({ n: 5 })); C.make();
lineBreaks(k({ n: 11 })); nothingA(k({ n: 1 })); nothingB(k({ n: 2 })); nothingC(k({ list: [1, -1] })); arrowTwo(k({ n: 3 }));
console.log(arrowNothing(), nothingA(k({ n: 12 })), [...gen(k({ n: 6 }))].join(), plain(k({ n: 7 })), afterLoop(k({ n: 8 })), onlyReturn(), nested(k({ n: 0 })));
wait(k({ n: 9 })).then(() => console.log(log.join(), viaTry(k({ n: 10 })), log.length));
"#;
    let text = same_as_node("end", source);
    assert!(!text.contains("return;"), "{text}");
    assert!(!text.contains(";}"), "a `;` before a closing brace: {text}");
    // What stays: `return i` of afterLoop, the early `return` of nothingC (written `return`), and nothing else.
    assert_eq!(text.matches("return").count(), 2, "{text}");
}

#[test]
fn a_return_anywhere_else_stays() {
    let source = r#"
const k = (v) => JSON.parse(JSON.stringify(v));
function early(x) { if (x.n > 1) return; return x.n; }
function inLoop(x) { for (const i of x.list) { if (i < 0) return; } return 'end'; }
function inCase(x) { switch (x.n) { case 1: return; default: return 'd'; } }
function value(x) { return x.n; }
function guarded(x) { if (x.n) { return; } }
function both(x) { if (x.n) { return 'a'; } else { return; } }
function shadow(undefined) { return undefined; }
function shadowLate(undefined, x) { x.push('s'); return undefined; }
function notNothing(x) { x.push('n'); return void 1; }
const arrowValue = (x) => { return x.n; };
console.log(early(k({ n: 2 })), early(k({ n: 1 })), inLoop(k({ list: [1, -1] })), inLoop(k({ list: [1] })), inCase(k({ n: 1 })), inCase(k({ n: 2 })), value(k({ n: 3 })), guarded(k({ n: 1 })), both(k({ n: 0 })), both(k({ n: 1 })), arrowValue(k({ n: 4 })), shadow(5), shadowLate(6, []), notNothing([]));
"#;
    same_as_node("stays", source);
}
