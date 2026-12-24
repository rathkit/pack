//! `a == null ? void 0 : a.b` as `a?.b`, `a != null ? a : b` as `a ?? b`: what is written, and what must stay as it is.

use rathkit_pack::minify::{Options, minify, verify};

fn small(source: &str) -> String {
    let options = Options { whitespace: true, syntax: true, ..Options::default() };
    verify(source, &options).unwrap_or_else(|e| panic!("{source}: {e}"));
    minify(source, &options).unwrap()
}

#[track_caller]
fn check(source: &str, wanted: &str) {
    assert_eq!(small(source), wanted, "for {source}");
}

#[test]
fn a_link_after_a_check_is_optional() {
    for (value, wanted) in [
        ("a == null ? void 0 : a.b", "a?.b"),
        ("null == a ? undefined : a.b", "a?.b"),
        ("a != null ? a.b : void 0", "a?.b"),
        ("a === null || a === void 0 ? void 0 : a.b", "a?.b"),
        ("a === undefined || a === null ? void 0 : a.b", "a?.b"),
        ("a !== null && a !== void 0 ? a.b.c(1)[2] : undefined", "a?.b.c(1)[2]"),
        ("a == null ? void 0 : a[0]", "a?.[0]"),
        ("a == null ? void 0 : a(1, a)", "a?.(1,a)"),
        ("a == null ? void 0 : a.b?.c", "a?.b?.c"),
        ("(t = a.b) == null ? void 0 : t.c", "(t=a.b)?.c"),
        ("(t = a.b) === null || t === void 0 ? void 0 : t.c(t)", "(t=a.b)?.c(t)"),
    ] {
        check(&format!("function f(a, t) {{ g({value}, t) }}"), &format!("function f(a,t){{g({wanted},t)}}"));
    }
}

#[test]
fn a_value_or_another_is_two_question_marks() {
    for (value, wanted) in [
        ("a != null ? a : b", "a??b"),
        ("a == null ? b : a", "a??b"),
        ("a !== null && a !== void 0 ? a : b.c(1)", "a??b.c(1)"),
        ("a === null || a === void 0 ? 1 + b : a", "a??1+b"),
        ("(t = a.b) !== null && t !== void 0 ? t : b", "(t=a.b)??b"),
        // These do not stand beside `??`, or would take in what follows.
        ("a != null ? a : b || c", "a!=null?a:b||c"),
        ("a != null ? a : b ? 1 : 2", "a!=null?a:b?1:2"),
        ("a != null ? a : t = b", "a!=null?a:t=b"),
        ("a != null ? a : () => b", "a!=null?a:()=>b"),
    ] {
        check(&format!("function f(a, b, c, t) {{ g({value}, t) }}"), &format!("function f(a,b,c,t){{g({wanted},t)}}"));
    }
    // In what mixes with it, the parentheses stay.
    let out = small("function f(a, b, c) { return (a != null ? a : b) || c }");
    assert!(out.contains("(a??b)||c"), "{out}");
}

#[test]
fn what_means_something_else_stays() {
    for source in [
        // Called without a `this`, and with one.
        "function f(a){g((a==null?void 0:a.b)())}",
        "function f(a){g((a==null?void 0:a.b)`x`)}",
        // `delete` of a value does nothing, of a link it deletes.
        "function f(a){g(delete(a==null?void 0:a.b))}",
        // Only `null` or only `undefined` is asked for, the other branch is not `undefined`, or it is about another name.
        "function f(a){g(a===null?void 0:a.b)}",
        "function f(a){g(a==null?null:a.b)}",
        "function f(a,b){g(a==null?void 0:b.a)}",
        "function f(a){g(a==null?void 0:a)}",
        "function f(a){g(a==null?void 0:new a.b)}",
        "function f(a){g(a==null?void 0:a.b+1)}",
        "function f(a){g(a==null?void 0:(a.b).c`x`)}",
    ] {
        let out = small(source);
        assert!(!out.contains("a?."), "{source} became {out}");
    }
    // A property is read once each time it is written.
    let out = small("function f(a) { g(a.b == null ? void 0 : a.b.c) }");
    assert!(!out.contains("?."), "{out}");
}

/// A value moves to where its name is read: it may be called there.
#[test]
fn a_moved_value_is_not_given_a_this() {
    for source in [
        "function f(a) { const m = a == null ? void 0 : a.b; return m() }",
        "function f(a) { const m = a == null ? void 0 : a.b; return m(1) }",
        "function f(a, b) { return (b, a == null ? void 0 : a.b)() }",
        "function f(a) { return (0, a == null ? void 0 : a.b)() }",
        "function f(a, b) { return (b && (a == null ? void 0 : a.b))() }",
        "function f(a) { return (true && (a == null ? void 0 : a.b))() }",
        "function f(a) { return (() => a == null ? void 0 : a.b)()() }",
        "function f(a) { function m(o) { return o == null ? void 0 : o.b } return m(a)() }",
        "function f(a) { return ((m) => m())(a == null ? void 0 : a.b) }",
        "function f(a) { let m; m = a == null ? void 0 : a.b; return m() }",
    ] {
        let mut text = source.to_string();
        // Again on what was written, as the bundler does.
        for _ in 0..3 {
            text = small(&text);
            // (What a function returns has no `this`: `(()=>a?.b)()()` is right.)
            assert!(!["(a?.b)(", "(o?.b)(", "a?.b(", "o?.b("].iter().any(|bad| text.contains(bad)), "{source} became {text}");
        }
    }
}

#[test]
fn an_older_target_gets_neither() {
    let options = Options { whitespace: true, syntax: true, old_null: true, ..Options::default() };
    let source = "function f(a,b){g(a==null?void 0:a.b,a!=null?a:b)}";
    assert_eq!(minify(source, &options).unwrap(), source);
}

/// What the bundled program does, for each kind of value and each place: the order of what runs, `this`, and what is thrown.
#[test]
fn a_bundle_does_the_same() {
    let dir = std::env::temp_dir().join(format!("rkp-null-checks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    let tests = ["X == null", "null != X", "X === null || X === void 0", "X !== undefined && X !== null", "X === null", "X === undefined"];
    let places = ["V", "(V)()", "(V)`a`", "delete (V)", "typeof (V)", "!(V)", "(V)?.c", "(0, V)()", "(b && (V))()", "[V, b]", "(V) || b", "b && (V)", "(V) == 1", "h(V)", "(V) ? 1 : 2", "(() => V)()()"];
    let mut main = String::from("const log = [];\nconst h = (v) => (log.push(typeof v), v);\nconst values = [null, undefined, 0, '', false, { b: 1 }, { b() { log.push(this === undefined ? 'no this' : 'this'); return 1 } }, { get b() { log.push('get'); return () => 2 } }];\nconst fs = [\n");
    for test in tests {
        let first = test.contains("==") && !test.contains('!');
        for (x, name) in [("a", "a"), ("(t = h(a))", "t")] {
            // The second reading of a name that was just assigned is of the name.
            let written = test.replacen('X', x, 1).replace('X', name);
            for value in [format!("{name}.b"), format!("{name}.b()"), format!("{name}[(log.push('key'), 'b')]"), format!("{name}")] {
                for nothing in ["void 0", "b", "null"] {
                    let v = if first { format!("{written} ? {nothing} : {value}") } else { format!("{written} ? {value} : {nothing}") };
                    for place in places {
                        main.push_str(&format!("function (a, b, t) {{ const r = {}; return [r, t === a] }},\n", place.replace('V', &v)));
                    }
                    main.push_str(&format!("function (a, b, t) {{ const m = {v}; return m() }},\nfunction (a, b, t) {{ if ({v}) h(1); else h(''); return b }},\n"));
                }
            }
        }
    }
    main.push_str("];\nfs.forEach((f, i) => values.forEach((a, j) => { log.length = 0; let r; try { r = f(a, j % 2 ? undefined : { b: 3 }); r = JSON.stringify(r, (k, v) => typeof v === 'function' ? 'f' : v) } catch (e) { r = e.name } console.log(i, j, r, log.join()) }));\n");
    std::fs::write(dir.join("main.js"), main).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--format=esm", "--minify", "--outfile", "o.js"]).env("RATHKIT_CACHE", "off").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let run = |f: &str| {
        let out = std::process::Command::new("node").current_dir(&dir).arg(f).output().unwrap();
        assert!(out.status.success(), "{f}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let (a, b) = (run("main.js"), run("o.js"));
    let text = std::fs::read_to_string(dir.join("o.js")).unwrap();
    assert!(text.matches("?.").count() > 200 && text.matches("??").count() > 50, "{} and {}", text.matches("?.").count(), text.matches("??").count());
    if let Some((x, y)) = a.lines().zip(b.lines()).find(|(x, y)| x != y) {
        let i: usize = x.split(' ').next().unwrap().parse().unwrap();
        panic!("{x}\n{y}\n{}", std::fs::read_to_string(dir.join("main.js")).unwrap().lines().skip(4).nth(i).unwrap());
    }
    assert_eq!(a.lines().count(), b.lines().count());
    let _ = std::fs::remove_dir_all(&dir);
}
