//! Parentheses are written where the place a value lands needs them, not where it came from.

use rathkit_pack::minify::{Options, minify, verify};

fn small(source: &str) -> String {
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    verify(source, &options).unwrap_or_else(|e| panic!("{source}: {e}"));
    minify(source, &options).unwrap().trim_end().to_string()
}

#[test]
fn a_value_moved_to_an_argument_or_a_template_needs_none() {
    assert_eq!(small("export function f(a, g) { let o = { k: a }; g(o) }"), "export function f(e,t){t({k:e})}");
    assert_eq!(small("export function f(a, g) { let s = a + 1; return g(s) }"), "export function f(e,t){return t(e+1)}");
    assert_eq!(small("export function f(a) { let s = a + 1; return `x${s}` }"), "export function f(e){return`x${e+1}`}");
}

#[test]
fn a_value_moved_beside_a_tighter_operator_keeps_them() {
    assert_eq!(small("export function f(a) { let s = a + 1; return s * 2 }"), "export function f(e){return(e+1)*2}");
    assert_eq!(small("export function f(a) { let s = a ? 1 : 2; return s + 3 }"), "export function f(e){return(e?1:2)+3}");
    assert_eq!(small("export function f(a) { let s = -a; return -s }"), "export function f(e){return-(-e)}");
    assert_eq!(small("export function f(a, g) { let s = a + 1; return new s }"), "export function f(e,t){return new(e+1)}");
}

#[test]
fn a_negated_test_that_became_a_left_operand_loses_its_parentheses() {
    assert_eq!(small("export function f(e, g) { if (!('x' in e)) g(e) }"), "export function f(e,t){\"x\"in e||t(e)}");
    assert_eq!(small("export function f(e, g) { if (!(e instanceof g)) g() }"), "export function f(e,t){e instanceof t||t()}");
}
