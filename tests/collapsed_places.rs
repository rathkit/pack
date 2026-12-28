//! A call that is written as the value its function returns binds as that value does, wherever the call stands or its value moves to, and whatever
//! the code around it is rewritten to.

use rathkit_pack::minify::{Options, minify, verify};

fn small(source: &str) -> Result<String, String> {
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    verify(source, &options)?;
    Ok(minify(source, &options).unwrap().trim_end().to_string())
}

#[test]
fn a_condition_does_not_take_in_part_of_the_value() {
    let source = "function or(p) { return g(p) || h(p) } export function run(a, b) { if (a) or(b) }";
    assert_eq!(small(source).unwrap(), "export function run(e,t){if(e)g(t)||h(t)}");
    let source = "function sum(p) { return g(p) + h(p) } export function run(b) { let x = sum(b); return -x }";
    assert!(!small(source).unwrap().contains("-g("));
}

/// Every kind of value in every kind of place.
#[test]
fn every_value_in_every_place() {
    let values = [
        "g(p) || h(p)", "g(p) && h(p)", "g(p) ?? h(p)", "g(p) ? h(p) : k(p)", "g(p) < h(p)", "g(p) + h(p)", "z.y = g(p)", "q => g(p + q)", "(g(p), h(p))", "{ x: g(p) }",
        "function (q) { return g(p + q) }", "!g(p)", "-g(p)", "g(p + 'c')", "new Array(g(p))", "new Array", "z?.x", "p.length", "p * 2", "'s'", "z.w++", "typeof p", "p.length ** 2", "undefined", "void 0", "p",
    ];
    let places = [
        "if (a) f(b);", "if (a) f(b); else g('e');", "if (!a) f(b);", "if (a) g('t'); else f(b);", "if (a) return f(b); return g('k')", "if (a) return 5; return f(b)", "if (a) return; f(b)",
        "if (a) throw f(b)", "if (f(b)) g('in');", "if (!f(b)) g('in');", "if (f(b)) return 1; return 2", "if (f(b)) if (a) g('in')", "if (f(b)) g('i'); else g('j')",
        "let x = f(b); return 1 + x", "let x = f(b); if (x) return 7; g('u')", "let x = f(b); return a && x", "let x = f(b); return x ? 1 : 2", "let x = f(b); return -x", "let x = f(b); g(x + 1)",
        "let x = f(b); return x.length", "let x = f(b); return (x) ** 2", "let x = f(b); let y = x; return y * 3", "return 1 + f(b)", "return f(b) * 2", "return (f(b)) ** 2", "return !f(b)", "return - f(b)",
        "return f(b).x", "f(b).x; g(3)", "f(b).toString(); g(3)", "return a && f(b)", "return a || f(b)", "return (a || null) ?? f(b)", "return f(b) ?? a", "return f(b) || a", "return a ? f(b) : g('c')",
        "return a ? f(b) : !0", "return a ? !1 : f(b)", "return f(b) ? a : 7", "let y = a || null; return y == null ? f(b) : y", "while (f(b)) g('w')", "for (; f(b);) g('w')", "switch (f(b)) { case 1: g('one') }",
        "return `${f(b)}!`", "return g([f(b)])", "return g({ f: f(b) })", "void f(b)", "return typeof f(b)", "f(b); g(9)", "g(9); f(b)", "let r; r = f(b); g(r); return r", "let r = 1; r += f(b); return r",
        "return g(1), f(b)", "return f(b) instanceof Array", "for (let i = f(b); i;) i = g(i)", "return b.map(q => f(b))",
    ];
    let mut wrong = Vec::new();
    for value in values {
        // Called once, through a second function, and given to one.
        let ways = [
            (format!("function f(p) {{ return {value} }}"), "f(b)"),
            (format!("function m(p) {{ return {value} }} function f(p) {{ return m(p) }}"), "f(b)"),
            (format!("function m(p) {{ return {value} }} const f = p => m(p);"), "f(b)"),
            (format!("function m(p) {{ return {value} }} function f(x) {{ return x }}"), "f(m(b))"),
        ];
        for (functions, call) in &ways {
            for place in places {
                let source = format!("{functions}\nexport function run(a, b) {{ {} }}", place.replace("f(b)", call));
                if let Err(e) = small(&source) {
                    wrong.push(format!("{source}\n    {e}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong, such as {}", wrong.len(), wrong[..wrong.len().min(3)].join("\n"));
}

#[test]
fn a_returned_undefined_is_written_where_the_function_is_called() {
    assert_eq!(small("function f() { return undefined } export const run = () => f()").unwrap(), "export let run=()=>void 0");
    assert_eq!(small("function f() { return void 0 } export function run(a) { return a ? f() : 1 }").unwrap(), "export function run(e){return e?void 0:1}");
    assert_eq!(small("export function run(a) { return [(function () { return undefined })(), a] }").unwrap(), "export function run(e){return[void 0,e]}");
}

#[test]
fn a_name_that_has_no_value_yet_is_given_to_the_function() {
    let kept = small("function f(p, q) { return g(p) && q } export function run(a) { const r = () => f(a, c); r(); const c = 4; return [c, r] }").unwrap();
    assert!(kept.contains("=>e(") || kept.contains("(e,t)=>"), "{kept}");
}

#[test]
fn undefined_and_infinity_keep_together() {
    for name in ["undefined", "Infinity"] {
        for place in ["f() ** 2", "2 ** f()", "2 / f()", "f() / 2", "f() * 0", "-f()", "typeof f()", "f() + 1", "1 - f()", "f() === f()", "f() ?? 1", "f() || 3", "[f(), a]", "a ? f() : 1", "(() => { try { return f().length } catch (e) { return e.name } })()", "g(4)", "h(4)"] {
            let source = format!("function f() {{ return {name} }} function g(p) {{ return 2 / k(p) }} function k(p) {{ return {name} }} function h(q) {{ return m({name}) }} function m(p) {{ return p ** 2 }} export function run(a) {{ return {place} }}");
            let made = small(&source).unwrap_or_else(|e| panic!("{source}\n{e}"));
            // The same value when it runs.
            let value = |text: &str| {
                let program = format!("{}; console.log(run(1));", text.replace("export ", ""));
                let run = std::process::Command::new("node").args(["-e", &program]).output().expect("node starts");
                assert!(run.status.success(), "{program}\n{}", String::from_utf8_lossy(&run.stderr));
                String::from_utf8_lossy(&run.stdout).into_owned()
            };
            assert_eq!(value(&made), value(&source), "{source}\n{made}");
        }
    }
}
