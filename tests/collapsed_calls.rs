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
    assert_eq!(small(source), "class r{constructor(e){this.x=e}}export let api={one(e){return this.check(new r({type:\"a\",...e}))}};export let keep=[r,r]");
}

#[test]
fn a_function_that_is_only_called_where_it_is_written_is_an_arrow_function() {
    assert_eq!(small("export function f(a, g) { (function () { g(1); g(2) })(); }"), "export function f(e,t){(()=>{t(1);t(2)})()}");
    assert_eq!(small("export const v = !function (p, q) { p.x = q; return p.y }(1, 2)"), "export let v=!((e,t)=>(e.x=t,e.y))(1,2)");
    assert_eq!(small("export const w = (async function (z) { await z; return 1 })(g())"), "export let w=(async e=>(await e,1))(g())");
}

#[test]
fn a_function_that_reads_this_or_arguments_stays_a_function() {
    for source in [
        "export function f() { return (function () { return this })() }",
        "export function f() { return (function () { return arguments.length })() }",
        "export function f() { return (function () { return new.target })() }",
        "export function* f() { yield (function () { return this.x })() }",
        "export function f() { return function () { 'use strict'; return 1 }() }",
    ] {
        assert!(small(source).contains("function"), "{source}");
    }
}

/// A statement that does nothing is left out, but not when it is what stands where its function was called: `a && ` had nothing after it.
#[test]
fn a_call_whose_function_does_nothing_leaves_an_expression() {
    for (source, wanted) in [
        ("export function g(a) { a && (() => { 1; })(); return a }", "export function g(e){e&&1;return e}"),
        ("export function g(a) { a && ((v) => { null?.(v); })(a); return a }", "export function g(e){e&&void 0;return e}"),
        ("export function g(a) { if (a) (() => { null; })(); return a }", "export function g(e){e&&null;return e}"),
    ] {
        let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
        assert_eq!(minify(source, &options).unwrap().trim_end(), wanted, "{source}");
    }
    // One that is called in a row of statements, in a list of expressions, and twice.
    for source in [
        "let hook = null; function f(v) { hook?.(v) } export function g(a) { a.x = 1; f(a); a.y = 2; return a }",
        "let hook = null; function f(v) { hook?.(v) } export function g(a) { a.x = 1, f(a), a.y = 2; return a }",
        "let hook = null; function f(v) { hook?.(v) } export function g(a) { if (a) f(a); else a.b(); return a }",
        "let hook = null; function f(v) { hook?.(v) } export function g(a) { for (const b of a) f(b); return [a, f(a)] }",
    ] {
        // (`verify` does not know `null?.(v)` as `void 0`. Minified again, the output has to parse; what it does is for tools/run-bindings.mjs.)
        let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
        let once = minify(source, &options).unwrap();
        minify(&once, &options).unwrap_or_else(|e| panic!("{source}: {once}: {e}"));
    }
}
