//! What a call gives to a function that is only its returned value is written where the parameters were, when nothing can tell the difference.

use rathkit_pack::minify::{Options, minify, verify};

fn small(source: &str) -> String {
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    verify(source, &options).unwrap_or_else(|e| panic!("{source}: {e}"));
    minify(source, &options).unwrap().trim_end().to_string()
}

const PAIR: &str = "function f(p, q) { return g(p, q, 1) } ";

#[test]
fn a_local_that_only_its_own_function_writes_is_named_in_the_value() {
    assert_eq!(small(&format!("{PAIR}export function run(a, b) {{ a = a + b; return f(a, b) }}")), "export function run(e,t){e=e+t;return g(e,t,1)}");
    // Another function writes it, and may do so before it is read.
    let kept = small("function f(p) { return g() + p } export function run() { let c = 1; h(() => c++); return f(c) }");
    assert!(kept.contains("=>g()+"), "{kept}");
    // The function that is returned would see what is written to it later.
    let kept = small("function f(p) { return () => p } export function run() { let c = 1; const r = f(c); c = 2; return [r, c] }");
    assert!(kept.contains("=>()=>"), "{kept}");
}

#[test]
fn a_value_that_is_read_once_is_written_there() {
    assert_eq!(small("import { g } from 'm'; function f(p, q) { return g(p, q, 1) } export function run(a, b) { return f(a.b, b) }"), "import{g as r}from'm';export function run(e,t){return r(e.b,t,1)}");
    assert_eq!(small("function f(p) { return p * 2 } export function run(a) { return f(a + 1) }"), "export function run(e){return(e+1)*2}");
    assert_eq!(small("function f(p, q) { return { p: p, q: q } } export function run(a) { return f('x', a) }"), "export function run(e){return{p:\"x\",q:e}}");
    // Something else would run before it, or could throw (a name that nothing here declares).
    assert!(small(&format!("{PAIR}export function run(a, b) {{ return f(a.b, b) }}")).contains("=>g("));
    let kept = small("function f(p) { return g(h(), p) } export function run(a) { return f(a()) }");
    assert!(kept.contains("=>g(h(),"), "{kept}");
}

#[test]
fn this_is_the_same_in_the_value() {
    assert_eq!(small("function f(p, q) { return new C({ a: p, b: q }) } export class D { m(a) { return f(this, a) } }"), "export class D{m(e){return new C({a:this,b:e})}}");
    let kept = small("function f(p) { return function () { return p } } export class D { m() { return f(this) } }");
    assert!(kept.contains("(this)"), "{kept}");
    // Handed on to a function that is written there too.
    let kept = small("function m(x) { return x + '/' + x } function f(p) { return m(p) } export class D { m() { return f(this) } }");
    assert!(kept.contains("(this)"), "{kept}");
}

#[test]
fn a_parameter_that_gets_nothing_is_undefined() {
    assert_eq!(small("function f(p, q) { return g(p, { r: q }) } export function run(a) { return f(a) }"), "export function run(e){return g(e,{r:void 0})}");
}

#[test]
fn a_value_that_binds_less_tightly_gets_parentheses() {
    assert_eq!(small("function f(p) { return p == null } export function run(a) { return !f(a) }"), "export function run(e){return!(e==null)}");
    assert_eq!(small("function f(p) { return g(p), h(p) } export function run(a) { return f(a) }"), "export function run(e){return g(e),h(e)}");
    assert_eq!(small("function f(p) { return g(p), h(p) } export function run(a) { return 1 + f(a) }"), "export function run(e){return 1+(g(e),h(e))}");
}

/// Every kind of value with every kind of argument, against the source.
#[test]
fn every_value_with_every_argument() {
    let values = [
        "g(p) + g(q)", "g(q) + g(p)", "[p, q]", "({ p, q })", "({ a: q, get b() { return p } })", "() => [p, q]", "function () { return p + q }", "p && q", "p ? q : g('no')", "g(3) && p + q", "p + p + q",
        "`${q}-${p}`", "p + g(1) + q", "p.length + q", "z.v + p + q", "g(z.g, p) + q", "new Array(p, q)", "(x => x + p)(q)", "(x => () => x + q)(p)", "(x => () => x)(p)", "p == null || q", "-p + q", "(p, q)",
        "[...[p], q]", "void p", "q", "p",
    ];
    let calls = [
        "return f(a, b)", "return f(b, a)", "return f(a, a)", "let c = a; c++; return f(c, b)", "let c = 1; const r = f(c, b); c = 9; return [r, c]", "let c = 1; const k = () => { c++ }; const r = f(c, b); k(); return [r, c]",
        "return f(k('1'), b)", "return f(a, k('2'))", "return f(k('1'), k('2'))", "return f(z.g, b)", "return f(1, b)", "return f('s', 2)", "return f([], b)", "return f({ z: 1 }, b)", "return f(() => a, b)", "return f(a)",
        "return f()", "let i = 0; const r = f(i, i++); return [r, i]", "let i = 5; const r = f(i, (i = 7, b)); return [r, i]", "let l = []; for (let k = 0; k < 2; k++) { l.push(f(k, b)) } return l", "return f(a ? a : b, b)",
        "return f(a, b || 8)", "return f(-a, b)", "arguments[0] = 'A'; return f(a, b)", "return f(null, b)", "return f(void 0, b)", "return f(...[a, b])",
    ];
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    let mut wrong = Vec::new();
    for value in values {
        for call in calls {
            let source = format!("function f(p, q) {{ return {value} }}\nexport function run(a, b) {{ {call} }}");
            if let Err(e) = verify(&source, &options) {
                wrong.push(format!("{source}\n    {e}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong, such as {}", wrong.len(), wrong[..wrong.len().min(3)].join("\n"));
}
