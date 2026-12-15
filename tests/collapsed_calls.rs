//! A call of a function that is only its returned value is written as that value.

use rathkit_pack::minify::{Options, minify, verify};

fn small(source: &str) -> String {
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    verify(source, &options).unwrap_or_else(|e| panic!("{source}: {e}"));
    minify(source, &options).unwrap().trim_end().to_string()
}

#[test]
fn a_function_that_returns_a_value_is_called_by_writing_the_value() {
    assert_eq!(small("export function f(a, g) { return (function (x, y) { return g(x, y, 1) })(a, g) }"), "export function f(e,t){return t(e,t,1)}");
    assert_eq!(small("export function f(a) { return function () { return a.b }() + 1 }"), "export function f(e){return e.b+1}");
    assert_eq!(small("export function f(a) { return (e => e.length)(a) + 2 }"), "export function f(e){return e.length+2}");
}

#[test]
fn a_call_stays_where_the_value_would_change_meaning() {
    // A sequence, a closure (its names could be taken), `this`, a value that is read twice from an argument that is not a name, a call that is a callee.
    let kept = [
        "export function f(a) { return (function (z) { return a, z })(a) }",
        "export function f(a) { return (function () { return function () { return a } })() }",
        "export function f(a) { return (function () { return this.x })() }",
        "export function f(a) { return (function (z) { return z + z })(a.b) }",
        "export function f(a) { return (function () { return a.b })()() }",
        "export function f(a) { return delete (function () { return a.b })() }",
        "export function f(a) { return (function (z) { z = 1; return z })(a) }",
    ];
    for source in kept {
        assert!(small(source).contains("function"), "{source}");
    }
}

#[test]
fn an_argument_that_is_not_used_is_still_evaluated() {
    assert!(small("export function f() { const v = ((x) => { return 1 })(v) ?? 2; return v }").contains("=>"));
}

#[test]
fn a_function_called_once_that_is_only_its_value_is_written_as_the_value_with_the_arguments() {
    let source = "class A { constructor(x) { this.x = x } } function mk(C, p) { return new C({ type: 'a', ...p }) } export const api = { one(p) { return this.check(mk(A, p)) } }; export const keep = [A, A];";
    assert_eq!(small(source), "class e{constructor(e){this.x=e}}export let api={one(n){return this.check(new e({type:\"a\",...n}))}};export let keep=[e,e]");
}
