//! `var castRest = baseRest`: a second name for a function or for a value that nothing changes is written as the first name, and its
//! declaration goes. Each program is run in Node as written and as bundled, plain and minified, and must print the same.

use std::path::{Path, PathBuf};
use std::process::Command;

fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rkp-second-names-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (file, text) in files {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

fn run(dir: &Path, file: &str) -> String {
    let run = Command::new("node").current_dir(dir).arg(file).output().unwrap();
    assert!(run.status.success(), "{}\n{}", String::from_utf8_lossy(&run.stderr), std::fs::read_to_string(dir.join(file)).unwrap());
    String::from_utf8_lossy(&run.stdout).into_owned()
}

fn bundle(dir: &Path, entry: &str, more: &[&str]) -> String {
    let built = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(dir).args(["bundle", entry, "--format=esm", "--no-config", "--outfile", "out.mjs"]).args(more).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    std::fs::read_to_string(dir.join("out.mjs")).unwrap()
}

#[test]
fn programs_with_second_names_print_the_same() {
    // The name, the files, and whether the minified output still declares `second`.
    let cases: &[(&str, &[(&str, &str)], bool)] = &[
        ("function", &[("main.mjs", "function first(a) { return a + 1; }\nvar second = first;\nconsole.log(second(1), first(2), second === first);\n")], false),
        ("in parentheses", &[("main.mjs", "function first(a) { return a + 1; }\nconst second = /** @type {any} */ (first);\nconsole.log(second(1));\n")], false),
        ("import", &[("main.mjs", "import { first } from './a.mjs';\nconst second = first;\nconsole.log(second(1), [1, 2].map(second), Object.keys({ second }));\n"), ("a.mjs", "export function first(a) { return a + 1; }\n")], false),
        ("exported", &[("main.mjs", "import { second } from './b.mjs';\nconsole.log(second(1), `${second}`.length > 3);\n"), ("b.mjs", "import { first } from './a.mjs';\nexport const second = first;\n"), ("a.mjs", "export const first = (a) => a + 1;\n")], false),
        ("chain", &[("main.mjs", "import { third } from './b.mjs';\nconsole.log(third(1));\n"), ("b.mjs", "import { first } from './a.mjs';\nconst second = first;\nexport const third = second;\nconsole.log(second(3), third(4));\n"), ("a.mjs", "export let first = function (a) { return a + 1; };\n")], false),
        // What it is a name for is a constant, which is written as its value.
        ("of a constant", &[("main.mjs", "var first = 7;\nconst second = first;\nfunction f() { return second + first; }\nconsole.log(second, f());\n")], false),
        ("of a constant of another module", &[("main.mjs", "import { second } from './b.mjs';\nconsole.log(second + 1);\n"), ("b.mjs", "import { first } from './a.mjs';\nexport const second = first;\nexport const other = [second, first];\nconsole.log(other);\n"), ("a.mjs", "export const first = 7;\n")], false),
        // A local name that is the first name: the read must not become it.
        ("shadowed", &[("main.mjs", "function first(a) { return a + 1; }\nvar second = first;\nfunction f(first) { return second(first) + first; }\nconsole.log(f(1), ((first) => second(first))(5));\n")], true),
        ("shadowed by a class name", &[("main.mjs", "function first(a) { return a + 1; }\nvar second = first;\nconst C = class first { m() { return second(1); } };\nconsole.log(new C().m());\n")], true),
        ("shadowed in what reads it", &[("main.mjs", "import { second } from './b.mjs';\nfunction f(first) { const second$1 = 1; return second(first) + first + second$1; }\nconsole.log(f(1));\n"), ("b.mjs", "function first(a) { return a + 1; }\nexport const second = first;\n")], false),
        ("shadowed import", &[("main.mjs", "import { first } from './a.mjs';\nvar second = first;\nfunction f(first) { { let first$1 = 3; return second(first) + first + first$1; } }\nconsole.log(f(1));\n"), ("a.mjs", "export function first(a) { return a + 1; }\n")], false),
        // Read before it is set.
        ("early", &[("main.mjs", "console.log(typeof f());\nfunction first() {}\nvar second = first;\nfunction f() { return second; }\nconsole.log(typeof f());\n")], true),
        ("early by a class", &[("main.mjs", "function first() {}\nclass C { static x = typeof f(); }\nvar second = first;\nfunction f() { return second; }\nconsole.log(C.x, typeof f());\n")], true),
        // One of the two changes.
        ("first is assigned", &[("main.mjs", "let first = () => 1;\nconst second = first;\nfirst = () => 2;\nconsole.log(first(), second());\n")], true),
        ("first function is assigned", &[("main.mjs", "function first() { return 1; }\nconst second = first;\nfirst = () => 2;\nconsole.log(first(), second());\n")], true),
        ("second is assigned", &[("main.mjs", "function first() { return 1; }\nlet second = first;\nconsole.log(second());\nif (globalThis.console) second = () => 2;\nconsole.log(first(), second());\n")], true),
        ("imported first is assigned", &[("main.mjs", "import { first, change } from './a.mjs';\nconst second = first;\nchange();\nconsole.log(first, second);\n"), ("a.mjs", "export let first = 'x'.repeat(3);\nexport function change() { first = 'y'.repeat(3); }\n")], true),
        ("first is set later", &[("main.mjs", "var second = first;\nvar first = [1];\nconsole.log(second, first);\n")], true),
        ("first is set by a loop", &[("main.mjs", "for (var first = 0; first < 3; first++);\nvar second = first;\nconsole.log(second, first);\n")], true),
        ("cycle", &[("main.mjs", "import { a } from './a.mjs';\nconsole.log(a());\n"), ("a.mjs", "import { b } from './b.mjs';\nexport function a() { return b(); }\nexport const kept = 'k'.repeat(2);\n"), ("b.mjs", "import { a, kept } from './a.mjs';\nlet seen = 'none';\ntry { const second = kept; seen = second; } catch (e) { seen = e.name; }\nvar second = a;\nexport function b() { return typeof second + seen; }\n")], true),
        ("a global", &[("main.mjs", "const second = parseInt;\nglobalThis.parseInt = () => 'changed';\nconsole.log(second('12'), second === parseInt);\n")], true),
        ("a namespace", &[("main.mjs", "import * as ns from './b.mjs';\nconsole.log(Object.keys(ns), ns[['sec', 'ond'].join('')](1));\n"), ("b.mjs", "function first(a) { return a + 1; }\nexport const second = first;\n")], true),
        ("a default export", &[("main.mjs", "import d, { second } from './b.mjs';\nconsole.log(d(1), second(2));\n"), ("b.mjs", "function first(a) { return a + 1; }\nexport const second = first;\nexport default second;\n")], false),
        ("a class", &[("main.mjs", "class First { static n = 1; }\nconst second = First;\nconsole.log(new second() instanceof First, second.n);\nclass Third extends second {}\nconsole.log(Third.n);\n")], true),
        ("in a CommonJS module", &[("main.mjs", "import c from './c.cjs';\nconsole.log(c.second(1));\n"), ("c.cjs", "function first(a) { return a + 1; }\nvar second = first;\nexports.second = second;\n")], true),
        ("required", &[("main.mjs", "import c from './c.cjs';\nconsole.log(c(1));\n"), ("c.cjs", "module.exports = require('./b.mjs').second;\n"), ("b.mjs", "function first(a) { return a + 1; }\nexport const second = first;\n")], true),
    ];
    let mut unexpected = Vec::new();
    for (name, files, declared) in cases {
        // (`export {}`: a file that neither imports nor exports is not a module here.)
        let files: Vec<(&str, String)> = files.iter().map(|&(file, text)| (file, if file == "main.mjs" { format!("{text}export {{}};\n") } else { text.to_string() })).collect();
        let files: Vec<(&str, &str)> = files.iter().map(|(file, text)| (*file, text.as_str())).collect();
        let dir = folder(&name.replace(' ', "-"), &files);
        let want = run(&dir, "main.mjs");
        // (With the names as they are written, so that the declaration can be looked for.)
        for mode in [&[][..], &["--minify"][..], &["--minify-syntax", "--minify-whitespace"][..]] {
            let out = bundle(&dir, "main.mjs", mode);
            assert_eq!(run(&dir, "out.mjs"), want, "{name} {mode:?}\n{out}");
            if mode.len() == 2 {
                let declares = out.contains("second=");
                if declares != *declared {
                    unexpected.push(format!("{name}: {out}"));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    assert!(unexpected.is_empty(), "{}", unexpected.join("\n"));
}

/// A constant that several modules have is declared once, by the first that runs; not where one of them runs when it is asked for, or
/// may be called before it has run.
#[test]
fn a_constant_of_several_modules_is_declared_once() {
    let part = |name: &str| format!("const text = 'the same long constant';\nexport function {name}(v) {{ return v === text ? text : text + v + text.length; }}\n");
    let (a, b) = (part("a"), part("b").replace('\'', "\""));
    let same = "import { a } from './a.mjs';\nimport { b } from './b.mjs';\nconsole.log(a(1), b(2));\nfunction f(text) { return b(text); }\nconsole.log(f(3));\n";
    let cases: &[(&str, Vec<(&str, String)>, usize)] = &[
        ("two modules", vec![("main.mjs", same.into()), ("a.mjs", a.clone()), ("b.mjs", b.clone())], 1),
        ("a cycle", vec![("main.mjs", same.into()), ("a.mjs", format!("import {{ b }} from './b.mjs';\n{a}export const early = typeof b;\n")), ("b.mjs", format!("import {{ a }} from './a.mjs';\n{b}export const late = () => a;\n"))], 2),
        ("twice in one module, shadowed", vec![("main.mjs", "import { a } from './a.mjs';\nconsole.log(a(1));\n".into()), ("a.mjs", "const text = 'the same long constant', again = 'the same long constant';\nexport function a(v) { return [again, text, again, ((text) => again + text + again)(v), text]; }\n".into())], 2),
        ("twice in one module", vec![("main.mjs", "import { a } from './a.mjs';\nconsole.log(a(1));\n".into()), ("a.mjs", "const text = 'the same long constant', again = 'the same long constant';\nexport function a(v) { return [again, text, again, ((t) => again + t + again)(v), text]; }\n".into())], 1),
        ("loaded when asked for", vec![("main.mjs", "import { b } from './b.mjs';\nconsole.log(b(2));\nimport('./a.mjs').then((m) => console.log(m.a(1)));\n".into()), ("a.mjs", a.clone()), ("b.mjs", b.clone())], 2),
        ("imported by what is loaded when asked for", vec![("main.mjs", "import { b } from './b.mjs';\nif (globalThis.never) import('./c.mjs');\nconsole.log(b(2));\n".into()), ("c.mjs", "import { a } from './a.mjs';\nconsole.log(a(1));\n".into()), ("a.mjs", a.clone()), ("b.mjs", b.clone())], 2),
        // What nothing reads in the first is not there for the second.
        ("not used in the first", vec![("main.mjs", "import { x } from './a.mjs';\nimport { b } from './b.mjs';\nconsole.log(x(), b(2));\n".into()), ("a.mjs", format!("{a}export function x() {{ return 1; }}\n")), ("b.mjs", b.clone())], 1),
        ("not used in the first, of one declaration", vec![("main.mjs", "import { x } from './a.mjs';\nimport { b } from './b.mjs';\nconsole.log(x(), b(2));\n".into()), ("a.mjs", format!("{}export function x() {{ return y + y; }}\n", a.replace("const text", "const y = [1].length, text"))), ("b.mjs", b.clone())], 1),
    ];
    for (name, files, times) in cases {
        let files: Vec<(&str, &str)> = files.iter().map(|(file, text)| (*file, text.as_str())).collect();
        let dir = folder(&name.replace([' ', ','], "-"), &files);
        let want = run(&dir, "main.mjs");
        for mode in [&[][..], &["--minify"][..]] {
            let out = bundle(&dir, "main.mjs", mode);
            assert_eq!(run(&dir, "out.mjs"), want, "{name} {mode:?}\n{out}");
            if !mode.is_empty() {
                assert_eq!(out.matches("the same long constant").count(), *times, "{name}\n{out}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// An export of the entry is a name others read.
#[test]
fn a_second_name_that_leaves_the_bundle_stays() {
    let dir = folder("entry", &[("main.mjs", "function first(a) { return a + 1; }\nexport const second = first;\nconsole.log(second(1));\n"), ("use.mjs", "import { second } from './out.mjs';\nconsole.log(second(4));\n")]);
    for mode in [&[][..], &["--minify"][..]] {
        bundle(&dir, "main.mjs", mode);
        assert_eq!(run(&dir, "use.mjs"), "2\n5\n");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The automatic runtime's names are read by what JSX becomes, which no import in the program says.
#[test]
fn a_jsx_runtime_may_have_constants_and_second_names() {
    let runtime = "export const Fragment = \"F\";\nexport function make(t, p) { return { t: t === Fragment ? \"frag\" : t, p }; }\nexport const jsx = make, jsxs = make;\n";
    let dir = folder("jsx", &[("node_modules/rt/package.json", "{\"name\":\"rt\",\"type\":\"module\",\"exports\":{\"./jsx-runtime\":\"./jsx-runtime.js\"}}"), ("node_modules/rt/jsx-runtime.js", runtime), ("main.jsx", "console.log(JSON.stringify(<><b>x</b><i/></>));\nexport {};\n")]);
    for mode in [&[][..], &["--minify"][..]] {
        bundle(&dir, "main.jsx", &[&["--jsx", "automatic", "--jsx-import-source", "rt"], mode].concat());
        assert_eq!(run(&dir, "out.mjs"), "{\"t\":\"frag\",\"p\":{\"children\":[{\"t\":\"b\",\"p\":{\"children\":\"x\"}},{\"t\":\"i\",\"p\":{}}]}}\n");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
