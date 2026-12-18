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

#[test]
fn guards_that_do_the_same_thing_and_leave_are_one_condition() {
    assert_eq!(small("export function f(e, r, s) { for (const x of e) { if (x.a) { s(x); continue } if (x.b) { s(x); continue } r(x) } }"), "export function f(e,t,n){for(let r of e){if(r.a||r.b){n(r);continue}t(r)}}");
    assert_eq!(small("export function f(a, b, c, d) { if (a) throw new Error('x'); if (b) throw new Error('x'); if (c) throw new Error('x'); d() }"), "export function f(e,t,n,r){if(e||t||n)throw Error(\"x\");r()}");
    // Bodies that differ, or that do not leave, are not merged.
    let out = small("export function f(a, b, c) { if (a) throw new Error('x'); if (b) throw new Error('y'); c() }");
    assert!(out.contains("if(e)throw") && out.contains("if(t)throw"), "{out}");
    let out = small("export function f(a, b, c) { if (a) c(); if (b) c(); return 5 }");
    assert!(out.contains("e&&r()") || out.contains("a&&c()") || out.contains("&&"), "{out}");
}

#[test]
fn a_block_written_as_a_return_does_not_leave_a_semicolon_after_it() {
    // Declarations that are left out sit between the brace and the first statement on a line of their own: the line break stood for no `;`.
    let source = "export function f(a, b) { let r = ''; if (b) { r += 'q'; } else { if (a) { r += 'y'; } else if (true) {\n var v1 = ((a === 1) === (b || a))\n var v2 = (class { static n = 4; }).n;\n if (!!v2) r += 'z';\n return g(b);\n } } return r; }";
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    verify(source, &options).unwrap();
    let out = minify(source, &options).unwrap();
    assert!(!out.contains("return;!"), "{out}");
}

#[test]
fn a_line_break_after_a_left_out_statement_is_not_a_semicolon_behind_a_decided_else() {
    // The `else` before the block is left out with its decided `if`, so the body keeps the `if` that holds it, and the line break between the
    // two declarations (the first one is gone) must not become the `;` that ends that `if`.
    let out = small("export function f(a) {\n  if (a) if (false) g(); else {\n    var x = typeof true\n    var y = h()\n  }\n  return 0\n}\n");
    assert_eq!(out, "export function f(e){if(e)var n=h();return 0}");
}

#[test]
fn a_declaration_left_out_after_a_sequence_does_not_take_its_closing_parenthesis() {
    // The `;` of `var v = 5` is kept when the `else` body is written as a sequence, and the declaration is left out afterwards.
    let out = small("export function f(a, b, r) { if (a) { r += 1 } else { r += 2; r += g(b); var v = 5; } return r }");
    assert_eq!(out, "export function f(e,t,n){e?n+=1:(n+=2,n+=g(t));return n}");
}
