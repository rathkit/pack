//! An optional chain whose base is `undefined` or `null` is `undefined`: the branch it decides is the other one.

use rathkit_pack::minify::{Options, minify, verify};

fn small(source: &str) -> String {
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    verify(source, &options).unwrap_or_else(|e| panic!("{source}: {e}"));
    minify(source, &options).unwrap().trim_end().to_string()
}

#[test]
fn a_chain_on_undefined_decides_an_if() {
    assert_eq!(small("export function f(c) { const o = undefined; if (o?.i) return g(c, 1); else return 2; }"), "export function f(e){return 2}");
}

#[test]
fn a_chain_on_a_value_is_left_alone() {
    let out = small("export function f(c, o) { if (o?.i) return g(c); return 2 }");
    assert!(out.contains("?.i"), "{out}");
}
