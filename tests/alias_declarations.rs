//! `let n = t;` where `t` is never assigned: the declaration goes and the reads are `t`, one read or more. Every program prints
//! the same minified as written, for each shape where that must not happen too.

use std::process::Command;

fn same_as_node(name: &str, source: &str, format: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-alias-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (input, output) = if format == "cjs" { ("a.cjs", "o.cjs") } else { std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap(); ("a.js", "o.js") };
    std::fs::write(dir.join(input), source).unwrap();
    let node = |file: &str| {
        let out = Command::new("node").current_dir(&dir).arg(file).output().unwrap();
        assert!(out.status.success(), "{file}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let expected = node(input);
    assert!(!expected.trim().is_empty());
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", input, &format!("--format={format}"), "--outfile", output, "--minify"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let text = std::fs::read_to_string(dir.join(output)).unwrap();
    assert_eq!(node(output), expected, "{text}");
    if format != "cjs" {
        let verify = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["--minify-verify", input]).output().unwrap();
        assert!(verify.status.success(), "{}{}", String::from_utf8_lossy(&verify.stdout), String::from_utf8_lossy(&verify.stderr));
    }
    text
}

fn esm(name: &str, body: &str) -> String {
    same_as_node(name, &format!("const log = [];\n{body}\nconsole.log(JSON.stringify(log));\n"), "esm")
}

#[test]
fn an_alias_of_a_parameter_is_the_parameter() {
    let text = esm("param", "function f(a, b) { const c = a; const d = b; return [c, c, d, d, c + d]; }\nlog.push(f(1, 2), f('x', 'y'));");
    assert!(!text.contains("const") && text.matches("let ").count() == 1, "{text}");
}

#[test]
fn an_alias_of_a_const_is_the_const() {
    let text = esm("const", "function f(a) { const o = { v: a }; let p = o; return [p.v, p.v, p]; }\nlog.push(f(1), f(2));");
    assert!(!text.contains("=n"), "{text}");
}

#[test]
fn a_source_that_is_assigned_later_keeps_its_alias() {
    esm("assigned_param", "function f(a) { var k = a; a = 5; return [k, k, a]; }\nlog.push(f(1));");
    esm("assigned_after", "function f(a) { let k = a; a++; return [k, k, a]; }\nlog.push(f(1));");
    esm("assigned_in_closure", "function f(a) { const k = a; const g = () => { a = 9; }; g(); return [k, k, a]; }\nlog.push(f(1));");
    esm("let_source", "function f(a) { let s = a; const k = s; s = 7; return [k, k, s]; }\nlog.push(f(1));");
    esm("loop_source", "function f() { const out = []; for (let i = 0; i < 3; i++) { const k = i; out.push(k, k); } return out; }\nlog.push(f());");
}

#[test]
fn an_alias_that_is_assigned_keeps_its_declaration() {
    esm("alias_assigned", "function f(a) { let k = a; k = 3; return [k, k, a]; }\nlog.push(f(1));");
    esm("alias_incremented", "function f(a) { let k = a; k++; return [k, k, a]; }\nlog.push(f(1));");
}

#[test]
fn a_shadowing_name_between_the_two_keeps_the_alias() {
    esm("shadow_block", "function f(a) { const k = a; { const a = 3; return [k, k, a]; } }\nlog.push(f(1));");
    esm("shadow_fn", "function f(a) { const k = a; return [k, k, ((a) => [k, k, a])(8)]; }\nlog.push(f(1));");
    esm("shadow_param_default", "function f(a) { const k = a; return [k, ((b = k, a) => [b, k, a])(undefined, 4)]; }\nlog.push(f(1));");
}

#[test]
fn closures_that_run_later_see_the_same_value() {
    esm("closure", "function f(a) { const k = a; return [() => k, () => k + 1, k]; }\nlog.push(f(1).map((x) => typeof x === 'function' ? x() : x));");
    esm("loop_closure", "function f() { const fs = []; for (const v of [1, 2, 3]) { const k = v; fs.push(() => k * 2, () => k + 1); } return fs.map((g) => g()); }\nlog.push(f());");
}

#[test]
fn names_that_stay_in_the_text_are_not_mixed_up() {
    // The two names end up as one, so every other name in the function must still be told apart from it.
    esm("many", "function f(a, b, c, d) { const e = a; const g = b; let h = c; h += 1; const i = e + g + h + d; return [e, e, g, g, h, i, a, b]; }\nlog.push(f(1, 2, 3, 4));");
    esm("shorthand", "function f(a) { const k = a; return { k, k2: k, a }; }\nlog.push(f(1));");
    esm("destructured", "function f({ x, y }) { const k = x; const m = y; return [k, k, m, m]; }\nlog.push(f({ x: 1, y: 2 }));");
}

#[test]
fn a_var_read_by_a_function_that_runs_first_keeps_its_alias() {
    esm("var_hoisted", "function f(a) { function early() { return k; } const before = early(); var k = a; return [before, k, k, early()]; }\nlog.push(f(1));");
    esm("var_branch", "function f(a, c) { if (c) { var k = a; } return [k, k, a]; }\nlog.push(f(1, true), f(1, false));");
}

#[test]
fn eval_keeps_the_names_it_can_see() {
    esm("eval", "function f(a) { var k = a; eval('a = 4'); return [k, k, a]; }\nlog.push(f(1));");
}

#[test]
fn a_constant_that_is_written_where_it_is_read_leaves_nothing_to_take_a_name_from() {
    esm("const_literal", "function f() { const o = 5; const p = o; return [p, p, o]; }\nlog.push(f());");
    esm("const_object", "function f(a) { const o = { v: a }; const p = o; return [p.v, p.v, p]; }\nlog.push(f(1));");
    esm("const_chain", "function f(a) { const o = a; const p = o; const q = p; return [q, q, p, p, o]; }\nlog.push(f(1));");
}

#[test]
fn without_renaming_the_declaration_stays() {
    let dir = std::env::temp_dir().join(format!("rkp-alias-syntax-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.mjs"), "function f(a) { const k = a; return [k, k]; }\nconsole.log(JSON.stringify(f(3)));\n").unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "a.mjs", "--format=esm", "--minify-syntax", "--outfile", "o.mjs"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let out = Command::new("node").current_dir(&dir).arg("o.mjs").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "[3,3]\n", "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn a_source_that_is_only_read_through_aliases_is_kept() {
    let text = esm(
        "only-aliases",
        "function w() { const MAP = 'ABC'; function a(d) { const m = MAP; let n = 0; for (let i = 0; i < d.length; i++) { if (m.indexOf(d[i]) >= 0 && m.length) n++; } return n; } function b(d) { const m = MAP; return d.filter((x) => m[x] && m.length).length; } return [a, b]; }\nconst [a, b] = w();\nlog.push(a('AB'), b([0, 1, 7]));",
    );
    assert!(text.contains("ABC"), "{text}");
}

#[test]
fn an_alias_that_is_read_once_is_the_source_even_when_the_read_is_far_off() {
    let text = esm(
        "once",
        "function f(a, b) { const c = a; const d = b; let n = 0; n += d; log.push(n); const g = (x) => x + c; return [g(1), n]; }\nlog.push(f(1, 2), f(5, 7));\nfunction h(a) { const c = a; a = a + 1; return [c, a]; }\nlog.push(h(3));\nfunction k(a, fn) { const m = fn; return a.map((v) => m(v)); }\nlog.push(k([1, 2], (v) => v * 2));",
    );
    assert!(!text.contains("const"), "{text}");
}

#[test]
fn a_var_that_is_declared_twice_keeps_its_alias() {
    let text = esm(
        "twice",
        "function f(k, extra) { var kw; var d = extra ? 1 : 2; var kw = k; var other = k; return [kw || 'x', d, other, kw]; }\nlog.push(f('a', 0), f('b', 1));\nfunction g(k) { var kw = k; var kw = k; return [kw, kw]; }\nlog.push(g(3));",
    );
    assert!(!text.is_empty());
}

/// `let x;` that is assigned in one place: what was read before that is not what it holds after. (tools/run-bindings.mjs has the combinations.)
#[test]
fn what_a_name_held_before_its_one_assignment_is_kept() {
    let text = esm(
        "before",
        "let x; function set(i) { const p = x; x = i; return p; }\nlog.push(String(set(1)), set(2), x);\nfunction own() { let y; return { set(i) { const p = y; y = i; return [p, p]; } }; }\nconst o = own();\no.set(3);\nlog.push(o.set(4));\nlet z; function swap(i) { const { a } = { a: 1 }, p = z; z = a + i; return () => p; }\nswap(5);\nlog.push(swap(6)());",
    );
    assert!(!text.is_empty());
}
