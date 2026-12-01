//! A call that nothing reads is left out when the function it calls only computes a value from its arguments: the function may be in
//! another module, and may do arithmetic on its parameters when every argument is a number or a string.

use std::process::Command;

/// Bundles `files` from `a.js` with minifying, checks that Node prints the same for the output as for the sources, and gives the output.
fn same_as_node(name: &str, files: &[(&str, &str)]) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-pure-calls-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    for (path, text) in files {
        std::fs::write(dir.join(path), text).unwrap();
    }
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "a.js", "--minify", "--format=esm", "--outfile", "o.js"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let node = |file: &str| {
        let out = Command::new("node").current_dir(&dir).arg(file).output().unwrap();
        // A program that throws must still throw, after printing the same.
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned())
    };
    assert_eq!(node("a.js"), node("o.js"));
    std::fs::read_to_string(dir.join("o.js")).unwrap()
}

#[test]
fn an_unused_call_of_an_imported_function_that_computes_from_numbers_is_gone() {
    let out = same_as_node(
        "imported",
        &[
            ("a.js", "import { used } from './b.js';\nconsole.log(used);\n"),
            ("b.js", "import { scale } from './c.js';\nexport const used = scale(2) + 1;\nexport const unused = scale(7) + scale(8);\n"),
            ("c.js", "export function scale(a) { return a * 41 + 13; }\n"),
        ],
    );
    assert!(!out.contains("(7)") && !out.contains("(8)"), "{out}");
}

#[test]
fn a_function_that_only_unused_calls_reach_goes_with_them() {
    let out = same_as_node(
        "chain",
        &[
            ("a.js", "import './b.js';\nconsole.log('end');\n"),
            ("b.js", "import { outer } from './c.js';\nimport { BASE } from './d.js';\nexport const unused = outer(BASE, 'x') + `${outer(2)}`;\n"),
            ("c.js", "import { inner } from './d.js';\nexport function outer(a, b) { return inner(a) + b; }\n"),
            ("d.js", "export const BASE = 40;\nexport function inner(n) { return n - 977; }\n"),
        ],
    );
    assert!(!out.contains("977"), "{out}");
}

#[test]
fn a_call_that_runs_code_through_its_argument_stays() {
    same_as_node(
        "value-of",
        &[
            ("a.js", "import { twice } from './b.js';\nconst o = { valueOf() { console.log('valueOf'); return 1; } };\nconst a = twice(o);\nlet n = 0;\nconst b = twice(n++);\nconsole.log(n);\n"),
            ("b.js", "export function twice(x) { return x * 2; }\n"),
        ],
    );
}

#[test]
fn a_call_that_throws_stays() {
    same_as_node("bigint", &[("a.js", "import { twice } from './b.js';\nconsole.log('before');\nconst a = twice(1n);\nconsole.log('after');\n"), ("b.js", "export function twice(x) { return x * 2; }\n")]);
    same_as_node("member", &[("a.js", "import { read } from './b.js';\nconsole.log('before');\nconst a = read(null);\nconsole.log('after');\n"), ("b.js", "export function read(x) { return x.y; }\n")]);
}

#[test]
fn a_call_of_a_function_that_does_something_stays() {
    same_as_node(
        "effects",
        &[
            ("a.js", "import { log, swapped, shadowed, defaulted, swap } from './b.js';\nconst a = log(1);\nswap();\nconst b = swapped(2);\nconst c = shadowed(3);\nconst d = defaulted();\nconsole.log('end');\n"),
            (
                "b.js",
                "export function log(x) { console.log('log', x); return x; }\nexport function swapped(x) { return x; }\nexport function swap() { swapped = (x) => console.log('swapped', x); }\nexport function shadowed(x) { var x = { valueOf() { console.log('shadow'); return 1; } }; return x * 1; }\nexport function defaulted(x = console.log('default')) { return 1; }\n",
            ),
        ],
    );
}

#[test]
fn a_call_that_never_returns_stays() {
    same_as_node("recursion", &[("a.js", "import { again } from './b.js';\nconsole.log('before');\nconst a = again(1);\nconsole.log('after');\n"), ("b.js", "export function again(x) { return again(x) + 1; }\n")]);
}

#[test]
fn a_call_of_a_function_that_eval_may_replace_stays() {
    same_as_node(
        "eval",
        &[
            ("a.js", "import { value, replace } from './b.js';\nreplace();\nconst a = value(1);\nconsole.log('end');\n"),
            ("b.js", "export function value(x) { return x; }\nexport function replace() { eval(\"value = () => console.log('replaced')\"); }\n"),
        ],
    );
}

#[test]
fn a_call_of_a_function_of_the_same_module_that_eval_may_replace_stays() {
    same_as_node("eval-here", &[("a.js", "function value(x) { return x; }\nfunction replace() { eval(\"value = () => console.log('replaced')\"); }\nreplace();\nconst a = value(1);\nconsole.log('end');\n")]);
}
