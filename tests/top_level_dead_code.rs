//! What only a branch that folded away used goes from the top level of a module too.

use rathkit_pack::minify::{Options, minify, verify};

fn small(source: &str) -> String {
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    verify(source, &options).unwrap_or_else(|e| panic!("{source}: {e}"));
    minify(source, &options).unwrap().trim_end().to_string()
}

#[test]
fn a_function_only_dead_code_called_is_left_out() {
    assert_eq!(small("function helper() { return 1 } export function f() { if (false) helper(); return 2 }"), "export function f(){return 2}");
    assert_eq!(small("function helper() { return 1 } export function f() { let no = false; return no ? helper() : 2 }"), "export function f(){return 2}");
}

#[test]
fn what_is_exported_or_could_be_read_by_name_stays() {
    for (source, name) in [
        ("export default function a() {}", "function"),
        ("function c() {} export { c };", "export{"),
        ("function h() {} export default h;", "export default"),
        ("function i() {} export {}; eval('i');", "function i"),
    ] {
        let out = small(source);
        assert!(out.contains(name), "{source}: {out}");
    }
}
