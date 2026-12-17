//! `c ? false : y` is `!c && y` and `c ? y : true` is `!c || y`. The values the program computes must be the same for every kind of value
//! the operands can have (falsy, truthy, objects, `NaN`, strings), in every position the conditional can stand in.

use std::process::Command;

fn same_as_node(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-boolean-cond-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(dir.join("a.js"), source).unwrap();
    let node = |file: &str| {
        let out = Command::new("node").current_dir(&dir).arg(file).output().unwrap();
        assert!(out.status.success(), "{file}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let expected = node("a.js");
    assert!(!expected.trim().is_empty());
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "a.js", "--format=esm", "--outfile", "o.js", "--minify"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let text = std::fs::read_to_string(dir.join("o.js")).unwrap();
    assert_eq!(node("o.js"), expected, "{text}");
    let verify = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["--minify-verify", "a.js"]).output().unwrap();
    assert!(verify.status.success(), "{}{}", String::from_utf8_lossy(&verify.stdout), String::from_utf8_lossy(&verify.stderr));
    text
}

/// Calls each function with every pair of values and prints what came back, with its type.
fn table(functions: &str, names: &[&str]) -> String {
    let list = names.join(", ");
    format!("{functions}\nconst values = [0, 1, '', 'x', null, undefined, NaN, {{}}, [], [0], -0, 2n];\nconst show = (v) => typeof v + ':' + (typeof v === 'bigint' ? v + 'n' : Object.is(v, -0) ? '-0' : typeof v === 'object' && v ? JSON.stringify(v) : String(v));\nconst out = [];\nfor (const f of [{list}]) for (const a of values) for (const b of values) {{ try {{ out.push(show(f(a, b))); }} catch (e) {{ out.push('throws'); }} }}\nconsole.log(out.join('|'));\n")
}

#[test]
fn a_false_branch_becomes_not_and() {
    let text = same_as_node("false", &table("const f1 = (a, b) => (a ? false : b), f2 = (a, b) => (!a ? false : b), f3 = (a, b) => (a ? !1 : b | 1), f4 = (a, b) => (a ? false : typeof b);", &["f1", "f2", "f3", "f4"]));
    assert!(text.contains("&&"), "{text}");
}

#[test]
fn a_true_branch_becomes_not_or() {
    let text = same_as_node("true", &table("const g1 = (a, b) => (a ? b : true), g2 = (a, b) => (!a ? b : !0), g3 = (a, b) => (a.x ? b : true);", &["g1", "g2", "g3"]));
    assert!(text.contains("||"), "{text}");
}

#[test]
fn the_other_branch_keeps_its_own_precedence() {
    // `y` that is a `||`, `&&`, `??`, an assignment or a conditional would change shape beside the new operator.
    same_as_node("prec", &table("const h1 = (a, b) => (a ? false : b || 3), h2 = (a, b) => (a ? false : b && 3), h3 = (a, b) => (a ? false : b ?? 3), h4 = (a, b) => (a ? false : (b || 3)), h5 = (a, b) => (a ? b || 3 : true), h6 = (a, b) => (a ? b && 3 : true), h7 = (a, b) => (a ? b ?? 3 : true), h8 = (a, b) => (a ? false : b ? 3 : 4), h9 = (a, b) => (a ? (b ? 3 : 4) : true);", &["h1", "h2", "h3", "h4", "h5", "h6", "h7", "h8", "h9"]));
}

#[test]
fn the_conditional_stands_in_any_position() {
    same_as_node("position", &table("const p1 = (a, b) => 1 + (a ? false : b | 1), p2 = (a, b) => [a ? false : b][0], p3 = (a, b) => ({ v: a ? false : b }).v, p4 = (a, b) => `${a ? false : b}`, p5 = (a, b) => (a ? false : b) ?? 'n', p6 = (a, b) => (a ? b : true) || 'z', p7 = (a, b) => (a ? false : b) && 'q', p8 = (a, b) => typeof (a ? b : true), p9 = (a, b) => !(a ? false : b), p10 = (a, b) => (a ? false : b)?.length, p11 = (a, b) => ((a ? b : true), 5), p12 = (a, b) => { let r; r = a ? false : b; return r; };", &["p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8", "p9", "p10", "p11", "p12"]));
}

#[test]
fn a_test_that_is_not_a_plain_operand_is_left_alone() {
    same_as_node("tests", &table("const t1 = (a, b) => (a + 1 ? false : b), t2 = (a, b) => (a || b ? false : b), t3 = (a, b) => ((a, b) ? false : a), t4 = (a, b) => (a = b ? false : a), t5 = (a, b) => (a === b ? false : a), t6 = (a, b) => ((a) ? false : b), t7 = (a, b) => (a?.length ? false : b), t8 = (a, b) => (a?.x?.y ? b : true);", &["t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8"]));
}

#[test]
fn chains_nest() {
    same_as_node("chain", &table("const c1 = (a, b) => (a ? false : b ? false : a), c2 = (a, b) => (a ? (b ? false : true) : true), c3 = (a, b) => (a ? (b ? true : false) : true);", &["c1", "c2", "c3"]));
}

#[test]
fn a_test_that_is_a_value_moved_into_place_is_not_negated_by_its_first_token() {
    // `looks` is read once, so its value is written where it is read; a `!` in front of the name would only reach the start of that value.
    same_as_node("moved", &table("const m1 = (a, b) => { const k = a || b; return k ? false : null; }, m2 = (a, b) => { const k = a || b; return k ? b : true; }, m3 = (a, b) => { const k = a !== 0 && !b; return k ? false : 'y'; };", &["m1", "m2", "m3"]));
}
