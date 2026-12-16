//! A bit operation with a number in it, compared with zero, is `!` of it.

use rathkit_pack::minify::{Options, minify, verify};

fn small(source: &str) -> String {
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    verify(source, &options).unwrap_or_else(|e| panic!("{source}: {e}"));
    minify(source, &options).unwrap().trim_end().to_string()
}

#[test]
fn a_mask_compared_with_zero_is_not() {
    assert_eq!(small("export function f(a) { if ((a.flags & 16) === 0) return 1; return 0 === (a.x | 4) }"), "export function f(e){return!(e.flags&16)?1:!(e.x|4)}");
    assert_eq!(small("export function f(a) { return [(a & 2) == 0, (a ^ 3) === 0 ? 1 : 2] }"), "export function f(e){return[!(e&2),!(e^3)?1:2]}");
}

#[test]
fn what_is_not_a_mask_with_a_number_is_left_alone() {
    // Two names may hold big integers, where `0n` is not `0`; `!==` stays a comparison; a shift needs no parentheses and has its own.
    for (source, kept) in [
        ("export function f(a, b) { return (a & b) === 0 }", "(e&t)===0"),
        ("export function f(a) { return (a & 4) !== 0 }", "(e&4)!==0"),
        ("export function f(a) { return [(a & 4) !== 0] }", "(e&4)!==0"),
        ("export function f(a) { return (a >>> 2) === 0 }", "e>>>2===0"),
    ] {
        assert!(small(source).contains(kept), "{source}: {}", small(source));
    }
}

#[test]
fn a_mask_that_is_only_tested_is_the_mask() {
    assert_eq!(small("export function f(a, b) { if ((a & 4) !== 0) return 1; while ((a & 2) != 0 && b) a--; return (a & 1) !== 0 && b || (a | 2) !== 0 ? 1 : 2 }"), "export function f(e,t){if(e&4)return 1;while(e&2&&t)e--;return e&1&&t||e|2?1:2}");
}

#[test]
fn a_guard_that_is_a_mask_test_joins_the_guard_before_it() {
    let source = "export function check(returnValue, created, name, promise, parent) { if (returnValue === undefined && created !== null && wFR) { if (parent !== undefined && parent._r()) return; if ((promise._bitField & 65535) === 0) return; if (name) name = name + ' '; warn(name) } }";
    assert_eq!(small(source), "export function check(e,t,n,r,i){if(e===void 0&&t!==null&&wFR){if(i!==void 0&&i._r()||!(r._bitField&65535))return;n&&(n=n+\" \");warn(n)}}");
}
