//! Parentheses that only repeat what the syntax around them says are not written, and an if/else whose branch is a sequence is a conditional.

use rathkit_pack::minify::{Options, minify, verify};

fn small(source: &str) -> String {
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    verify(source, &options).unwrap_or_else(|e| panic!("{source}: {e}"));
    minify(source, &options).unwrap().trim_end().to_string()
}

#[test]
fn a_condition_in_extra_parentheses_loses_them() {
    assert_eq!(small("export function f(a, g) { if ((a.b?.c)) g(1); while ((a)) a--; do { a-- } while ((a)); switch ((a)) { case 1: g() } }"), "export function f(e,t){if(e.b?.c)t(1);while(e)e--;do e--;while(e);switch(e){case 1:t()}}");
    // The parentheses of a chain that is followed by a member stay: `(a?.b).c` is not `a?.b.c`.
    assert_eq!(small("export function f(a, g) { if ((a?.b).c) g() }"), "export function f(e,t){(e?.b).c&&t()}");
}

#[test]
fn a_returned_value_in_parentheses_loses_them_unless_it_starts_like_a_block() {
    assert_eq!(small("export function f(a) { return (a.b && a.c) }"), "export function f(e){return e.b&&e.c}");
    assert_eq!(small("export function f(a) { return ({ k: a }) }"), "export function f(e){return({k:e})}");
    assert_eq!(small("export function f(a) { return ((a) => { return ({ k: a, 'x-y': a }) })(1) }"), "export function f(e){return(e=>({k:e,\"x-y\":e}))(1)}");
    assert_eq!(small("export function f(a, g) { return (a, g()) }"), "export function f(e,t){return(e,t())}");
}

#[test]
fn an_if_else_with_a_sequence_in_a_branch_is_a_conditional() {
    assert_eq!(small("export function f(a, b, c, d) { if (a) b(), c(); else d() }"), "export function f(e,t,n,r){e?(t(),n()):r()}");
    assert_eq!(small("export function f(a, b, c, d) { if (a) b(); else c(), d(); }"), "export function f(e,t,n,r){e?t():(n(),r())}");
    assert_eq!(small("export function f(a, b, c, d) { if (a) b(), c(); else if (c) d(), b(); else b.x = 1 }"), "export function f(e,t,n,r){e?(t(),n()):n?(r(),t()):t.x=1}");
}
