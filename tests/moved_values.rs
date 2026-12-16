//! A value declared and then read once, first thing in the next statement, is written where it is read (`let a = f(); g(a);` is `g(f());`).
//! Each program must print the same minified as it does as written, and the minifier's own check of its trees must pass.

use std::process::Command;

/// Minifies `source` as a bundle, checks that Node prints the same and that `--minify-verify` accepts it, and returns the minified text.
fn same_as_node(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-moved-values-{}-{name}", std::process::id()));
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
fn a_value_read_once_in_the_next_statement_is_written_there() {
    let source = r#"
const log = (...a) => console.log(...a);
// A value the bundler cannot know ahead of time.
const k = (v) => JSON.parse(JSON.stringify(v));
function ret(x) { const first = x.n * 2; return first + 1; }
function arg(x) { let second = String(x.n); log(second, 'k'); }
function test(x, limit) { var third = x.n; if (limit >= third) return 'small'; return 'big'; }
function chain(x) { const fourth = x.n; const fifth = fourth + 1; return [fifth]; }
function index(x, table) { let sixth = x.n; return table[sixth]; }
function thrown(x) { let seventh = new Error('boom' + x.n); throw seventh; }
function assigned(x, o) { const eighth = x.n; o.value = eighth; return o; }
function listed(x) { const ninth = x.n; return { a: 1, b: ninth }; }
function lines(x) {
  let tenth = x.n
  log(tenth)
}
function last(x) { let a = x.base || 1, eleventh = x.n; return a + eleventh; }
function built() { let made = new Date(0); return made.getTime(); }
function seq(x) { const pair = (x.n, x.n + 1); log(pair, 2); }
function member(x) { const holder = x.inner; return holder.n; }
function ternary(x) { const flag = x.n > 1; return flag ? 'y' : 'n'; }
function object(x) { const o = { n: x.n }; if (o) log('object'); }
log(ret(k({ n: 2 })), test(k({ n: 1 }), k(5)), chain(k({ n: 1 })), index(k({ n: 1 }), k(['a', 'b'])));
arg(k({ n: 3 })); lines(k({ n: 4 })); seq(k({ n: 5 })); object(k({ n: 1 }));
try { thrown(k({ n: 6 })); } catch (e) { log(e.message); }
log(assigned(k({ n: 7 }), k({})), listed(k({ n: 8 })), last(k({ n: 9 })), built(), member(k({ inner: { n: 10 } })), ternary(k({ n: 2 })));
"#;
    let text = same_as_node("moved", source);
    for gone in ["first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth", "eleventh"] {
        assert!(!text.contains(&format!("{gone}=")), "{text}");
    }
    // Names are shortened, so what shows is how many declarations are left: `k`, `log` and `a` of `last`.
    assert!(text.matches("let ").count() + text.matches("const ").count() + text.matches("var ").count() <= 3, "{text}");
}

#[test]
fn a_value_stays_where_moving_it_would_show() {
    let source = r#"
const log = (...a) => console.log(...a);
let seen = [];
const t = (v) => { seen.push(v); return v; };
const box = { get g() { seen.push('get'); return 1; }, f() { return this === box; } };
function getterFirst(x) { const a = t('init'); return [box.g, a]; }
function callFirst() { const a = t('init2'); return [t('other'), a]; }
function captured() { let n = 1; const a = (n = 2); return [n, a]; }
function changedBefore() { let n = 1; const bump = () => ++n; const a = bump(); return [n, a]; }
function changedLater() { let n = 1; const a = (() => { n = 5; return 0; })(); const r = [n, a]; n = 7; return r; }
function method() { const f = box.f; return f(); }
function named() { const fn = (function () {}); return fn.name; }
function arrowName() { const fn = () => 1; return fn.name; }
function looped() { const a = t('once'); for (let i = 0; i < 2; i++) log(a); }
function shortCircuit(x) { const a = t('and'); return x && a; }
function branch(x) { const a = t('branch'); return x ? a : 0; }
function nested() { const a = t('outer'); return [1].map(() => a); }
function shadowed() { const x = 'x'; const a = x + '!'; { const x = 'y'; return [a, x]; } }
function operator(v) { const a = t('op'); return v + a; }
function method2(o) { const a = t('arg'); return o.m(a); }
function twice() { const a = t('twice'); return [a, a]; }
function early() { const a = t('tdz'); return [later, a]; let later; }
function params(p) { const a = (arguments[0] = 9); return [p, a]; }
const v = { valueOf() { seen.push('valueOf'); return 1; } };
getterFirst(); callFirst(); // What a function is called changes when names are shortened; that it has one does not.
log(captured(), changedBefore(), changedLater(), method(), named() !== '', arrowName() !== '');
looped(); shortCircuit(0); branch(false); nested(); log(shadowed(), operator(v), method2({ get m() { seen.push('m'); return (x) => x; } }), twice());
try { early(); } catch (e) { log(e.name); }
log(params(1), seen.join());
"#;
    same_as_node("stays", source);
}

#[test]
fn an_eval_and_a_commonjs_module_big_enough_to_be_cut_still_work() {
    let mut source = String::from("function e() { const a = 1 + Number('1'); return eval('a'); }\nconsole.log(e());\n");
    for i in 0..4000 {
        source.push_str(&format!("function f{i}(x) {{ const part = x + {i}; return String(part); }}\n"));
    }
    source.push_str("console.log([f0(1), f1999(1), f3999(1)].join());\n");
    same_as_node("big", &source);
}

/// `new net.Socket()` with `net` written as a call is `new (f().Socket)()`: written without the parentheses it would be `(new f().Socket)`.
#[test]
fn a_call_moved_into_what_new_is_applied_to_keeps_its_parentheses() {
    let source = r#"
const k = (v) => JSON.parse(JSON.stringify(v));
const load = (name) => ({ Socket: class { constructor() { this.name = name; } }, make: () => ({ Inner: class { constructor() { this.tag = 'inner'; } } }) });
function direct(x) { const net = load(x.n); const s = new net.Socket(); return s.name; }
function deeper(x) { const net = load(x.n); const s = new (net.make().Inner)(); return s.tag; }
function member(x) { const lib = { net: load(x.n) }; const s = new lib.net.Socket(); return s.name; }
function called(x) { const mk = load(x.n).make; const s = new (mk()).Inner(); return s.tag; }
console.log(direct(k({ n: 'a' })), deeper(k({ n: 'b' })), member(k({ n: 'c' })), called(k({ n: 'd' })));
"#;
    same_as_node("new-callee", source);
}

/// A declaration that goes leaves nothing behind where it stood, not even an empty statement after `case x:`.
#[test]
fn a_moved_declaration_at_the_start_of_a_case_leaves_no_empty_statement() {
    let source = r#"
const k = (v) => JSON.parse(JSON.stringify(v));
function pick(x) {
  let jump;
  switch (x.kind) {
    case 'a':
      var latest = x.list.slice(-1)[0]
      jump = String(latest) + '!'
      break
    default:
      return 'none'
  }
  return jump;
}
console.log(pick(k({ kind: 'a', list: [1, 2] })), pick(k({ kind: 'z', list: [] })));
"#;
    let text = same_as_node("case-start", source);
    assert!(!text.contains(":;"), "{text}");
}

/// A value that starts with `function`, `class` or `{` and is written where a statement starts (`if (!ok) f()` is `ok || f()`) needs parentheses.
#[test]
fn a_value_that_starts_like_a_declaration_keeps_parentheses_at_the_start_of_a_statement() {
    let source = r#"
const k = (v) => JSON.parse(JSON.stringify(v));
function call(x) { var ok = (function () { return x.n > 1; }(1, 2)); if (!ok) { x.log.push('call-no'); } return x.log.join(); }
function literal(x) { const o = ({ v: x.n }).v; if (o) x.log.push('literal'); return x.log.join(); }
function klass(x) { let c = (class { static n = 4; }).n; if (!c) x.log.push('class-no'); else x.log.push('class-' + c); return x.log.join(); }
function arrowed(x) { const t = (() => x.n)(); if (t > 1) x.log.push('arrow-big'); return x.log.join(); }
console.log(call(k({ n: 1, log: [] })), call(k({ n: 3, log: [] })), literal(k({ n: 5, log: [] })), klass(k({ n: 1, log: [] })), arrowed(k({ n: 2, log: [] })));
"#;
    same_as_node("statement-start", source);
}

#[test]
fn declarations_in_a_row_move_into_the_one_statement_that_reads_them_in_order() {
    // `a` and `b` are read once, in the order they are declared: both are written in the call. In the other order they are not (it would swap the two calls).
    let source = r#"
const log = [];
const note = (s) => (log.push(s), s);
function f(...a) { return a.join('+'); }
function inOrder(o) { const a = o.x(); const b = o.y(); return f(a, b); }
function swapped(o) { const a = o.x(); const b = o.y(); return f(b, a); }
function between(o) { const a = o.x(); const b = o.y(); o.z(); return f(a, b); }
const o = { x: () => note('x'), y: () => note('y'), z: () => note('z') };
console.log(inOrder(o), swapped(o), between(o), log.join());
"#;
    let out = same_as_node("chain", source);
    assert!(out.contains(".x(),") && out.contains(".y())"), "{out}");
}

#[test]
fn a_chain_where_the_second_reads_the_first_still_moves_all_the_way() {
    // `r` is read in the initializer of `p`, which is read in the return: the value of `r` is written there and `p` is written after it.
    let source = r#"
function s(x) { return [x]; }
function a(...x) { return x.join('|'); }
function chain(n) { const r = n(); const p = s(r); return a(p, 1); }
console.log(chain(() => 'v'));
"#;
    let out = same_as_node("chain-reads", source);
    assert!(!out.contains("let "), "{out}");
}
