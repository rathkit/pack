//! A function, object or array declared once and named once is written where the name stands.

use rathkit_pack::minify::{Options, minify, verify};

fn small(source: &str) -> String {
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    verify(source, &options).unwrap_or_else(|e| panic!("{source}: {e}"));
    minify(source, &options).unwrap().trim_end().to_string()
}

#[test]
fn a_function_an_object_and_an_array_move_to_their_one_read() {
    let out = small("export const r = 1; function big(a) { return a > 1; } const table = { x: [1, 2], y: null }; const list = [3]; console.log([1, 2].filter(big), { t: table }, list);");
    assert_eq!(out, "export let r=1;console.log([1,2].filter(function(e){return e>1}),{t:{x:[1,2],y:null}},[3])");
}

#[test]
fn a_value_stays_when_it_would_be_made_again_or_read_too_early() {
    for (source, kept) in [
        // Read in a loop, where it would be a new value each time.
        ("export {}; const o = {}; for (const a of [1, 2]) console.log(o);", "={}"),
        // Read in a function.
        ("export {}; const o = []; export const f = () => o;", "=[]"),
        // Read before the declaration.
        ("export {}; console.log(late); function late() {}", "function "),
        // Called twice: it keeps its name.
        ("export {}; function f() { return 1; } console.log(f(), f());", "function r("),
        // Declared twice.
        ("export function g() { function f() { return 1; } function f() { return 2; } return [f]; }", "return["),
        // What it reads can change before the read.
        ("export {}; let n = 1; const o = [n]; n = 2; console.log(o, n);", "=[r]"),
        // Its one write comes later.
        ("export {}; let x; const o = [x]; x = 7; console.log(o, x);", "=[r]"),
        // An import is a live binding.
        ("import { x, bump } from 'm'; const o = [x]; bump(); console.log(o);", "=[r]"),
        // Making it runs something.
        ("export {}; import { g, h } from 'x'; const o = [g()]; h(); console.log(o);", "=[r()]"),
    ] {
        let out = small(source);
        assert!(out.contains(kept), "{source}: {out}");
    }
}

#[test]
fn a_shorthand_property_keeps_its_key_and_literals_that_run_nothing_move() {
    let out = small("export {}; const era = [/^b/i, -1, `t`, void 0]; function ordinal(n) { return n; } console.log({ ordinal, era });");
    assert!(out.contains("console.log({ordinal:function("), "{out}");
    assert!(out.contains(",era:[/^b/i,-1,\"t\",void 0]})"), "{out}");
}

#[test]
fn a_value_moves_into_a_branch_or_an_operand_and_an_unread_name_goes() {
    let out = small("export {}; const tail = \"a long tail\"; function other(x) { return x; } console.log(Math.random() < 2 ? other : null, \"head \" + tail, function unread() {});");
    assert!(out.contains("?function("), "{out}");
    assert!(out.contains("\"head \"+\"a long tail\",function(){}"), "{out}");
}

#[test]
fn the_self_check_follows_an_operator_with_a_constant_left_side() {
    // `small` verifies what it minifies.
    let out = small("export {}; const a = [1]; function main() { var none = null; console.log([null ?? none], 0 || a, null ?? 2); } main();");
    assert!(out.contains("[null]"), "{out}");
}

#[test]
fn a_value_read_by_the_next_declarator_moves_into_it() {
    let out = small("export {}; var p = Object.prototype, has = p.hasOwnProperty; console.log(has, has);");
    assert_eq!(out, "export{};var i=Object.prototype.hasOwnProperty;console.log(i,i)");
    // Neighbors that move leave one comma between those that stay, wherever they are in the list.
    for source in [
        "export function f(x) { let k = x.k, a = x.a, b = a.text, i = b.index, s = i.size; return [k, k, s, s]; }",
        "export function f(x) { let k = x.k, a = x.a, b = a.text; return b.index + k + k; }",
        "export function f(x) { let a = x.a, b = a.text, k = x.k, c = x.c; return c.d + k + k + b + b; }",
        "export {}; const k = Math, a = k.max, b = a.call(k, 1, 2); console.log(b, b);",
        "export {}; let a = Math, b = a.max, c = b.length; console.log(c);",
    ] {
        small(source);
    }
}

#[test]
fn a_function_called_once_is_written_where_it_is_called_with_its_names_kept_apart() {
    let out = small("let v = 1, w = 2; function f() { v += 1; return v + w } export function g(p, q, r) { return f() + p + q + r }; export function s() { v++; w++ }");
    assert!(out.contains("(()=>(r+=1,r+i))()"), "{out}");
    // At the start of a statement it needs parentheses.
    let out = small("export function g(x) { function f(a) { a.k = 2; return a } f(x); }");
    assert!(out.contains("{(()=>"), "{out}");
    // Two that call each other stay.
    let out = small("function a(x) { return b(x) } function b(x) { return a(x) } export const z = () => 1; export const y = [a];");
    assert!(out.contains("function"), "{out}");
    // A `new` of it is not a call.
    let out = small("function F() { this.x = 1 } export const o = new F();");
    assert!(out.contains("new "), "{out}");
}

#[test]
fn the_arguments_of_a_function_inside_belong_to_it_and_do_not_keep_the_outer_function_in_place_of_its_call() {
    // `arguments` is the inner function's own: the outer one can be written where it is called.
    let out = small("function wrap(fn) { return function () { return fn.apply(this, arguments); }; } export function g(f) { return wrap(f); }");
    assert!(!out.contains("function r(") && out.contains("=>"), "{out}");
    // Read by the function itself, it would be the arguments of the function it is written in: it stays.
    let out = small("function count() { return arguments.length; } export function g(a, b) { return count(a, b); }");
    assert!(out.contains("arguments"), "{out}");
}

#[test]
fn a_function_stays_where_what_is_written_in_it_would_read_another_name() {
    // `m` is written in `f`, and reads `total`. In `g` that is a parameter, so `f` stays where it is.
    let rest = "export const add = (n) => { total += n; }; function m(x) { x.push(total); return x.length * total; } function f(y) { y.push(1); return m(y) + 1; }";
    let out = small(&format!("let total = 5; {rest} export function g(total, z) {{ total++; return f(z) + total + total; }}"));
    assert!(out.contains("function a(e){e.push(1);") && out.contains("return a(t)+e+e"), "{out}");
    assert!(!out.contains("function i("), "{out}");
    // With another name for the parameter it goes.
    let out = small(&format!("let total = 5; {rest} export function g(sum, z) {{ sum++; return f(z) + sum + sum; }}"));
    assert!(!out.contains("function a(") && out.contains("t.push(r)") && out.contains("t.length*r"), "{out}");
    // So it does where the name is declared around all three: it is the same one.
    let out = small("export function g(total, z) { total++; function m(x) { x.push(total); return x.length * total; } function f(y) { y.push(1); return m(y) + 1; } return f(z) + total + total; }");
    assert!(!out.contains("function a(") && out.contains("t.push(e)") && out.contains("t.length*e"), "{out}");
}
