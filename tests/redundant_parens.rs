//! Output that is not minified leaves out what changes nothing: parentheses, second names and line breaks.

use std::path::PathBuf;
use std::process::Command;

fn project(name: &str, main: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rkp-parens-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.js"), main).unwrap();
    dir
}

/// The bundle of `main`, without the line breaks at its ends.
fn bundled(name: &str, main: &str, arguments: &[&str]) -> String {
    let dir = project(name, main);
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--format=esm", "--no-config", "--outfile", "out.mjs"]).args(arguments).output().unwrap();
    assert!(run.status.success(), "{main}: {}", String::from_utf8_lossy(&run.stderr));
    let text = std::fs::read_to_string(dir.join("out.mjs")).unwrap();
    let check = Command::new("node").current_dir(&dir).args(["--check", "out.mjs"]).output().unwrap();
    assert!(check.status.success(), "{main} -> {text}: {}", String::from_utf8_lossy(&check.stderr));
    let _ = std::fs::remove_dir_all(&dir);
    text.trim().to_string()
}

/// What the bundle has for `statements`, which use the global object as `g`.
fn written(name: &str, statements: &str) -> String {
    let out = bundled(name, &format!("const g = globalThis;\n{statements}\nexport {{ g }};\n"), &[]);
    let body = out.split_once("const g = globalThis;").unwrap_or_else(|| panic!("{out}")).1;
    body.rsplit_once("export {").unwrap_or_else(|| panic!("{out}")).0.trim().to_string()
}

#[test]
fn parentheses_that_change_nothing_are_left_out() {
    for (n, (source, expected)) in [
        ("(g.a = 1), (g.b = 2);", "g.a = 1, g.b = 2;"),
        ("g.a = (g.b = 2);", "g.a = g.b = 2;"),
        ("var x = (g.a = 1);\ng.x = x;", "var x = g.a = 1;\ng.x = x;"),
        ("if ((g.a = 1)) g.b();", "if (g.a = 1) g.b();"),
        ("if (((g.a = 1), g.b)) g.b();", "if (g.a = 1, g.b) g.b();"),
        ("while ((g.a = g.b())) g.c();", "while (g.a = g.b()) g.c();"),
        ("g.f((g.a = 1), (g.b = 2));", "g.f(g.a = 1, g.b = 2);"),
        ("g.f((g.a = 1));", "g.f(g.a = 1);"),
        ("g.f((g.a, g.b));", "g.f((g.a, g.b));"),
        ("g.x = g.a ? (g.b = 1) : (g.c = 2);", "g.x = g.a ? g.b = 1 : g.c = 2;"),
        ("g.x = (g.a === 1) ? 2 : 3;", "g.x = g.a === 1 ? 2 : 3;"),
        ("g.x = [(g.a = 1)], g.y = { z: (g.b = 2) };", "g.x = [g.a = 1], g.y = { z: g.b = 2 };"),
        ("g.f = function (a) { return(a = 1); };", "g.f = function (a) { return a = 1 };"),
        ("g.f = function (a) { return (a = 1), a; };", "g.f = function (a) { return a = 1, a };"),
        ("g.f = function (a) { throw ((a = 1), a); };", "g.f = function (a) { throw a = 1, a };"),
        ("g.f = function (a) {\n  return (\n    g.h(a)\n  );\n};", "g.f = function (a) { return g.h(a); };"),
        ("g.f = function (a) {\n  return ( // why\n    g.h(a)\n  )\n};", "g.f = function (a) { return (g.h(a)) };"),
        ("g.f = (a) => (g.h(a));", "g.f = (a) => g.h(a);"),
        ("g.x = (g.a === 1) === g.b;", "g.x = g.a === 1 === g.b;"),
        ("g.x = (g.a + 1) - (g.b * 2);", "g.x = g.a + 1 - g.b * 2;"),
        ("(g.a =\n  1),\n  (g.b = 2);", "g.a = 1, g.b = 2;"),
        ("g.x = (\n  g.a = 1\n);", "g.x = g.a = 1;"),
    ]
    .into_iter()
    .enumerate()
    {
        let body = written(&format!("out{n}"), source);
        assert_eq!(body.split_whitespace().collect::<Vec<_>>().join(" "), expected.split_whitespace().collect::<Vec<_>>().join(" "), "{source}");
    }
}

#[test]
fn parentheses_that_mean_something_stay() {
    for (n, source) in [
        "g.x = (g.a, g.b);",
        "g.x = (g.a = 1) + 2;",
        "g.x = (g.a) + (g.b = 1);",
        "g.x = (g.a = 1) ? 2 : 3;",
        "g.x = (() => 1) ? 2 : 3;",
        "g.a && (g.b = 1);",
        "g.f = (a) => ({ a });",
        "g.f = (a) => (a, g.b);",
        "g.f = (a) => (a ? { a } : g.b);",
        "g.x = g.a - (g.b - 1);",
        "g.x = g.a-(-g.b*2);",
        "g.x = (g.a + 1) * 2;",
        "g.x = (-g.a) ** 2;",
        "g.x = (g.a === g.b)in g;",
        "(function () { g.a = 1; }), g.b = 2;",
        "({ a: g.a } = g), g.b = 2;",
        "(g.f || g.h)(1);",
        "for (var i = (\"a\" in g); i;) i = 0;",
        "for (g.i = 0, (g.j = \"a\" in g); g.i;) g.i = 0;",
        "for ((\"a\" in g), g.i = 0; g.i;) g.i = 0;",
        "for ((g.j = \"a\" in g), g.i = 0; g.i;) g.i = 0;",
        "g.f = function () { return ( /*! kept */\n g.a = 1 ); };",
        "g.x = (function () { g.a = 1; });",
        "g.f((() => 1), 2);",
        "g.f = function () { (\"use strict\"); return g.a; };",
    ]
    .into_iter()
    .enumerate()
    {
        let out = written(&format!("stay{n}"), source);
        assert_eq!(out.matches('(').count(), source.matches('(').count(), "{source} -> {out}");
    }
}

#[test]
fn a_condition_with_a_known_answer_does_not_start_a_statement_badly() {
    let out = bundled("known", "const g = globalThis;\n(process.env.NODE_ENV === \"production\" ? { a: 1 }.a : 2), (g.b = 2);\n(process.env.NODE_ENV === \"production\" && function () {}), (g.c = 3);\nconsole.log(g.b, g.c);\n", &["--platform=browser"]);
    assert!(out.contains("console.log(g.b, g.c)"), "{out}");
}

#[test]
fn a_property_that_says_its_name_twice_is_written_once() {
    assert_eq!(written("twice", "const a = g.f(), b = g.h();\ng.x = { a: a, b: b, c: a, \"b\": b, [a]: a };"), "const a = g.f(), b = g.h();\ng.x = { a, b, c: a, \"b\": b, [a]: a };");
    assert_eq!(written("proto", "g.f = function (__proto__) { return { __proto__: __proto__ }; };"), "g.f = function (__proto__) { return { __proto__: __proto__ } };");
    assert_eq!(written("comment", "const a = g.f();\ng.x = { a: /*! kept */ a };"), "const a = g.f();\ng.x = { a: /*! kept */ a };");
    assert_eq!(written("pattern", "g.f = function ({ a: a, b: { c: c } }) { return a + c; };"), "g.f = function ({ a, b: { c } }) { return a + c };");
}

#[test]
fn a_property_whose_value_has_another_name_in_the_bundle_keeps_its_own() {
    let dir = project("renamed", "import { a as other } from \"./other.js\";\nconst a = globalThis.f();\nconst mode = process.env.MODE;\nexport default { a: a, other: other, mode: mode };\n");
    std::fs::write(dir.join("other.js"), "const a = globalThis.h();\nconst other = { a: a };\nexport { a, other };\n").unwrap();
    std::fs::write(dir.join("run.mjs"), "let n = 0;\nglobalThis.f = () => ++n; globalThis.h = () => ++n;\nconsole.log(JSON.stringify((await import(\"./out.mjs\")).default));\n").unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--format=esm", "--no-config", "--outfile", "out.mjs", "--define", "process.env.MODE=\"on\""]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let ran = Command::new("node").current_dir(&dir).arg("run.mjs").output().unwrap();
    let text = std::fs::read_to_string(dir.join("out.mjs")).unwrap();
    assert_eq!(String::from_utf8_lossy(&ran.stdout).trim(), "{\"a\":2,\"other\":1,\"mode\":\"on\"}", "{text}{}", String::from_utf8_lossy(&ran.stderr));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn what_fits_on_one_line_is_written_on_one() {
    for (n, (source, expected)) in [
        ("g.x = {\n  a: 1,\n  b: {\n    c: 2\n  }\n};", "g.x = { a: 1, b: { c: 2 } };"),
        ("g.x = {\n  a: 1,\n};", "g.x = { a: 1 };"),
        ("g.x = [\n  1,\n  ,\n];", "g.x = [1, , ];"),
        ("g.x = [\n  g.f(\n    1,\n  ),\n];", "g.x = [g.f(1)];"),
        ("var p = 1,\n  q = 2;\ng.x = p + q;", "var p = 1, q = 2;\ng.x = p + q;"),
        ("if (g.a)\n  g.b();\nelse\n  g.c();", "if (g.a) g.b();\nelse\n\tg.c();"),
        ("for (;g.a();)\n  g.b();", "for (;g.a();) g.b();"),
        ("g.f = function ({\n  a,\n  b\n}) { return a + b; };", "g.f = function ({ a, b }) { return a + b };"),
        ("g.f = function (a) { return a; };", "g.f = function (a) { return a };"),
        ("g.f = (a) => { g.b(); throw a; };", "g.f = (a) => { g.b(); throw a };"),
        ("g.f = function (a) { g.b(); };", "g.f = function (a) { g.b(); };"),
        ("g.f = function (a) { if (a) { return a; } g.b(); };", "g.f = function (a) { if (a) { return a; } g.b(); };"),
        ("g.f = function (a) { return a;\n};", "g.f = function (a) { return a;\n};"),
        ("g.f = function (a) { return a; /*! kept */ };", "g.f = function (a) { return a; /*! kept */ };"),
        // A line of its own that has to stay keeps those around it.
        ("g.x = {\n  a: 1,\n  f() {\n    g.b();\n  }\n};", "g.x = {\n\ta: 1,\n\tf() {\n\t\tg.b();\n\t}\n};"),
        ("g.x = {\n  a: 1, /*! kept */\n  b: 2\n};", "g.x = {\n\ta: 1, /*! kept */\n\tb: 2\n};"),
        ("g.x = {\n  a: `1\n2`,\n  b: 2\n};", "g.x = {\n\ta: `1\n2`,\n\tb: 2\n};"),
        // (And parentheses beside a line break that stays go, both of them.)
        ("g.x = {\n  a: (function () {\n    g.b();\n  }())\n};", "g.x = {\n\ta: function () {\n\t\tg.b();\n\t}()\n};"),
        ("g.x = {\n  a: (g.a = 1),\n  b: (g.b = 2),\n  f() {\n    g.b();\n  }\n};", "g.x = {\n\ta: g.a = 1,\n\tb: g.b = 2,\n\tf() {\n\t\tg.b();\n\t}\n};"),
        ("var p = 1,\n  q = (\n    g.a = 2\n  ),\n  r = (function () {\n    g.b();\n  }());\ng.x = p + q + r;", ""),
        ("g.x = {\n  a: (g.a = 1),\n  b: (\n    g.b = 2\n  )\n};", "g.x = { a: g.a = 1, b: g.b = 2 };"),
        ("g.x = {\n  y: { a: 1,\n    b: 2 },\n  f() {\n    g.b();\n  }\n};", "g.x = {\n\ty: { a: 1, b: 2 },\n\tf() {\n\t\tg.b();\n\t}\n};"),
    ]
    .into_iter()
    .enumerate()
    {
        let out = written(&format!("line{n}"), source);
        // (`written` has checked that it parses.)
        assert!(expected.is_empty() || out == expected, "{source}\n -> {out}");
    }
}

#[test]
fn an_attribute_that_says_its_name_twice_is_written_once() {
    let dir = project("jsx", "");
    std::fs::write(dir.join("other.js"), "const todo = globalThis.f();\nexport const first = todo;\n").unwrap();
    std::fs::write(dir.join("main.jsx"), "import { first } from \"./other.js\";\nconst h = (tag, props) => props, todo = first + 1, done = 3;\nconsole.log(JSON.stringify(<p todo={todo} done={done} also={done} />));\n").unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.jsx", "--format=esm", "--no-config", "--jsx=classic", "--jsx-factory=h", "--outfile", "out.mjs"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let text = std::fs::read_to_string(dir.join("out.mjs")).unwrap();
    assert!(text.contains(" done, also: done }"), "{text}");
    std::fs::write(dir.join("run.mjs"), "globalThis.f = () => 1;\nawait import(\"./out.mjs\");\n").unwrap();
    let ran = Command::new("node").current_dir(&dir).arg("run.mjs").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&ran.stdout).trim(), "{\"todo\":2,\"done\":3,\"also\":3}", "{text}{}", String::from_utf8_lossy(&ran.stderr));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A long file is worked through in stretches that begin with a statement; what is around them has to come out as if it were not.
#[test]
fn a_long_file_is_laid_out_as_a_short_one() {
    let part = "  g.x = {\n    a: 1,\n    b: [\n      2,\n      3,\n    ],\n  };\n  if (g.x)\n    (g.a = 1), (g.b = 2);\n";
    let source = |n: usize| format!("g.f(function () {{\n{}}},\n  g.a,\n  {{\n    c: 1,\n    d() {{\n      g.b();\n    }}\n  }},\n  g.c);", part.repeat(n));
    let (short, long) = (written("short", &source(1)), written("long", &source(3000)));
    let one = "\tg.x = { a: 1, b: [2, 3] };\n\tif (g.x) g.a = 1, g.b = 2;\n";
    assert!(short.contains(one) && short.contains("}, g.a, {\n"), "{short}");
    assert!(long == short.replace(one, &one.repeat(3000)), "{}", &long[long.len() - 300..]);
}

#[test]
fn types_leave_no_white_space_behind() {
    let dir = project("types", "");
    std::fs::write(dir.join("main.ts"), "interface I { a: number }\nenum E { A, B = 2 }\nclass C<T> implements I {\n  constructor(private readonly x: T, public  a: number = 1) {}\n  get(): T { return this.x as T; }\n}\nconsole.log(new C(3).get(), new C(3).a, E);\n").unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.ts", "--format=esm", "--no-config", "--outfile", "out.mjs"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let text = std::fs::read_to_string(dir.join("out.mjs")).unwrap();
    assert!(text.contains("constructor(x, a = 1) {") && text.contains("class C {") && text.contains("\n\tE[E[\"A\"] = 0] = \"A\";\n"), "{text}");
    let ran = Command::new("node").current_dir(&dir).arg("out.mjs").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&ran.stdout).trim(), "3 1 { '0': 'A', '2': 'B', A: 0, B: 2 }", "{text}{}", String::from_utf8_lossy(&ran.stderr));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parentheses_at_the_end_of_a_file_go_in_pairs() {
    for (n, end) in ["", "\n", "\n// end", ";", "\n;\n"].into_iter().enumerate() {
        let out = bundled(&format!("end{n}"), &format!("export const a =\n  /** @type {{const}} */\n  (\n    globalThis.f({{\n      b: 1\n    }})\n  ){end}"), &[]);
        assert!(out.contains("const a = globalThis.f({ b: 1 })") && !out.contains("\t)"), "{out}");
    }
}

/// The end of a stretch is the end of a statement, which may be such a parenthesis (see `a_long_file_is_laid_out_as_a_short_one`).
#[test]
fn parentheses_at_the_end_of_a_stretch_go_in_pairs() {
    let source = "g.x = (\n  g.a\n)\ng.y = (function () {\n  g.b()\n}())\n".repeat(6000);
    let out = written("stretches", &source);
    assert!(out == "g.x = g.a;\ng.y = function () {\n\tg.b()\n}();\n".repeat(6000).trim_end(), "{}", &out[..400]);
}

/// The half of a condition that does not run is left out by an edit of its own, which may end between two parentheses.
#[test]
fn parentheses_beside_the_dropped_half_of_a_condition_go_in_pairs() {
    let (yes, no) = ("process.env.NODE_ENV === 'production'", "process.env.NODE_ENV !== 'production'");
    let folds = [format!("{no} ? g.dead() : (g.b)"), format!("{yes} ? (g.b) : g.dead()"), format!("{yes} && ((g.b))"), format!("{no}\n  ? g.dead()\n  : (\n    g.b\n  )")];
    let uses = ["g.f = () => { return (@) }", "g.f = () => { return (@)\n}", "g.f = () => { return (\n@\n)\n}", "g.x = (@)\ng.y = 1", "g.x = { a: (@),\n b: ((@)) }", "g.f((@),\n(@))", "g.x = [(@)\n]"];
    for (n, fold) in folds.iter().enumerate() {
        for (m, place) in uses.iter().enumerate() {
            let out = bundled(&format!("half{n}-{m}"), &place.replace('@', fold), &["--define", "process.env.NODE_ENV=\"production\""]);
            assert!(!out.contains("dead"), "{out}");
        }
    }
}
