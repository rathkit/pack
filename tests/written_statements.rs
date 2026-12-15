//! A body whose other statements were moved or left out is the one statement that is written: it loses its braces, joins conditions and sequences.

use rathkit_pack::minify::{Options, minify, verify};

fn small(source: &str) -> String {
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    verify(source, &options).unwrap_or_else(|e| panic!("{source}: {e}"));
    minify(source, &options).unwrap().trim_end().to_string()
}

#[test]
fn a_body_with_one_statement_left_loses_its_braces() {
    assert_eq!(small("export function f(a, g) { if (a) { let n = g(); g(n) } return 1 }"), "export function f(e,t){e&&t(t());return 1}");
    assert_eq!(small("export function f(a) { if (a) { let unused = 1; return a.x } return 2 }"), "export function f(e){return e?e.x:2}");
    assert_eq!(small("export function f(a, g) { for (const x of a) { let o = { k: x }; g(o) } }"), "export function f(e,t){for(let n of e)t({k:n})}");
}

#[test]
fn an_else_stays_with_its_own_if() {
    // The loop's body is one `if` once the constant is written where it is read, and the `else` belongs to the outer `if`.
    let out = small("export function f(b, i) { if (b) { while (true) { const o = i(); if (o === 0) { return } } } else { while (true) { const o = i(); if (o === 0) { return } i(1) } } }");
    assert!(out.contains("}else"), "{out}");
}

#[test]
fn a_line_break_after_a_left_out_statement_is_not_a_semicolon() {
    // Written without semicolons: the line break after `const t = ...` stood for one, and the statement that follows is now the body.
    let out = small("export function f(a, l, o) {\n  while (l.n) {\n    if (a === 'x') {\n      const t = new Date(l)\n\n      o.e = t\n    } else if (a === 'y') {\n      o.m = 1\n    }\n  }\n}\n");
    assert!(!out.contains(");"), "{out}");
    let out = small("export function f(m, g, o) {\n  for (const k in m) {\n    const v = m[k]\n    if (g(v)) {\n      o.push(k)\n    }\n  }\n}\n");
    assert!(!out.contains(");"), "{out}");
}

#[test]
fn a_guard_and_the_return_after_it_in_a_body_are_one_return() {
    assert_eq!(small("export function f(a, r, u) { for (;;) { if (a) { if (r >= u) return a; return a * 2 } } }"), "export function f(e,t,n){for(;;)if(e)return t>=n?e:e*2}");
    assert_eq!(small("export function f(a, r, u) { if (a) { if (r >= u) return a; return a * 2 } return 5 }"), "export function f(e,t,n){if(e)return t>=n?e:e*2;return 5}");
}
