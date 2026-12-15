//! `'use strict'` in a function says nothing when all of the output is strict.

use rathkit_pack::minify::{Options, minify, verify};

fn small(source: &str, strict: bool) -> String {
    let options = Options { whitespace: true, identifiers: true, syntax: true, strict, ..Options::default() };
    verify(source, &options).unwrap_or_else(|e| panic!("{source}: {e}"));
    minify(source, &options).unwrap().trim_end().to_string()
}

#[test]
fn the_directive_goes_when_the_output_is_strict() {
    assert_eq!(small("export function f(a) { 'use strict'; return a + 1 }", true), "export function f(e){return e+1}");
    assert_eq!(small("export function f(a) { 'use strict'; 'use asm'; return a + 1 }", true), "export function f(e){'use asm';return e+1}");
    assert_eq!(small("export const g = () => { 'use strict'; h() }; function h() { h() }", true), "export let g=()=>{e()};function e(){e()}");
}

#[test]
fn the_directive_stays_otherwise() {
    assert_eq!(small("export function f(a) { 'use strict'; return a + 1 }", false), "export function f(e){'use strict';return e+1}");
    // An escape is not the directive; a string that is not first is not a directive at all.
    let out = small("export function f(a) { 'use stric\\u0074'; return a + 1 }", true);
    assert!(out.contains("stric"), "{out}");
}
