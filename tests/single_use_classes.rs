//! A class declared once and named once, in `new X`, is written where it is created, without its name.
//! Each program must print the same minified as it does as written, and the minifier's own check of its trees must pass.

use std::process::Command;

/// Minifies `source` as a bundle, checks that Node prints the same and that `--minify-verify` accepts it, and returns the minified text.
fn same_as_node(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-single-use-classes-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(dir.join("a.js"), source).unwrap();
    let node = |file: &str| {
        let out = Command::new("node").current_dir(&dir).arg(file).output().unwrap();
        assert!(out.status.success(), "{file}: {}\n{}", String::from_utf8_lossy(&out.stderr), std::fs::read_to_string(dir.join(file)).unwrap());
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let expected = node("a.js");
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "a.js", "--format=esm", "--outfile", "o.js", "--minify"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let text = std::fs::read_to_string(dir.join("o.js")).unwrap();
    assert_eq!(node("o.js"), expected, "{text}");
    let verify = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["--minify-verify", "a.js"]).output().unwrap();
    let report = format!("{}{}", String::from_utf8_lossy(&verify.stdout), String::from_utf8_lossy(&verify.stderr));
    assert!(verify.status.success(), "{report}");
    text
}

#[test]
fn a_class_created_once_is_written_there() {
    let text = same_as_node("once", "class A { n = 1; get() { return this.n } }\nclass B { constructor(x) { this.x = x } }\nconst a = new A();\nconst b = new B(a.get() + 1);\nconsole.log(a.get(), b.x, a.n);\n");
    assert_eq!(text.matches("new class").count(), 2, "{text}");
    // Declarations on either side, inside a function, and one class in another's place.
    let text = same_as_node("function", "function f(k) { let q = k; class A { get() { return q } } const x = 2; const a = new A; return [a.get(), x] }\nclass C {}\nclass D { c = 3 }\nconsole.log(f(1), f(2), [typeof new C, new D().c]);\n");
    assert_eq!(text.matches("new class").count(), 3, "{text}");
}

#[test]
fn declarations_around_a_class_that_moved_are_joined() {
    let text = same_as_node("joined", "const a = 1\nclass A {}\nconst b = 2\nconsole.log(a, b)\nconst c = typeof new A\nconsole.log(c)\n");
    assert!(text.contains("new class"), "{text}");
}

#[test]
fn a_line_break_after_the_creation_still_ends_the_statement() {
    let text = same_as_node("asi", "class A { n = 1 }\nconst a = new A()\nconsole.log(a.n)\nclass B {}\nlet b\nb = new B\n;[typeof b].forEach((t) => console.log(t))\n");
    assert_eq!(text.matches("new class").count(), 2, "{text}");
}

#[test]
fn a_class_that_more_than_one_creation_or_reader_sees_keeps_its_name() {
    for (name, source) in [
        ("twice", "class A {}\nconsole.log(typeof new A(), typeof new A());\n"),
        ("arrow", "class A {}\nconst f = () => new A();\nconsole.log(f().constructor === f().constructor);\n"),
        ("loop", "class A {}\nconst all = [];\nfor (let i = 0; i < 2; i++) all.push(new A());\nconsole.log(all[0].constructor === all[1].constructor);\n"),
        ("itself", "class A { again() { return new A() } }\nconst a = new A();\nconsole.log(a.again().constructor === a.constructor);\n"),
        ("tested", "class A {}\nconst a = new A();\nconsole.log(a instanceof A);\n"),
        ("extends", "class B {}\nclass A extends B {}\nconsole.log(new A() instanceof B, typeof new B());\n"),
        ("static-field", "class A { static x = console.log('made') }\nconsole.log('between');\nconsole.log(typeof new A());\n"),
        ("static-block", "class A { static { console.log('made') } }\nconsole.log('between');\nconsole.log(typeof new A());\n"),
        ("computed", "const key = () => (console.log('made'), 'k');\nclass A { [key()]() {} }\nconsole.log('between');\nconsole.log(typeof new A());\n"),
        ("before", "function f() { try { return new A() } catch (e) { return e.name } }\nconsole.log(f());\nclass A {}\n"),
    ] {
        let text = same_as_node(name, source);
        assert!(!text.contains("new class"), "{name}: {text}");
    }
}
