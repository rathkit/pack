//! A module with a direct `eval` keeps what the `eval` can see: tree shaking leaves out none of its declarations or imports, and its
//! names are not the ones changed when two modules declare the same name.

use std::process::Command;

/// Bundles `files` from `a.js`, plain and minified, and checks that Node prints the same for each output as for the sources.
fn same_as_node(name: &str, files: &[(&str, &str)]) {
    let dir = std::env::temp_dir().join(format!("rkp-direct-eval-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    for (path, text) in files {
        std::fs::write(dir.join(path), text).unwrap();
    }
    let node = |file: &str| {
        let out = Command::new("node").current_dir(&dir).arg(file).output().unwrap();
        assert!(out.status.success(), "{file}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let expected = node("a.js");
    for flags in [&[][..], &["--minify"][..]] {
        let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "a.js", "--format=esm", "--outfile", "o.js"]).args(flags).output().unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        assert_eq!(node("o.js"), expected, "{flags:?}: {}", std::fs::read_to_string(dir.join("o.js")).unwrap());
    }
}

#[test]
fn declarations_only_an_eval_refers_to_stay() {
    same_as_node(
        "declarations",
        &[("a.js", "const secret = 41;\nlet other = 1;\nclass K {}\nconst { d } = { d: 4 };\nvar v = 2;\nfunction f() { return 3; }\nconst o = {};\no.p = 5;\nconsole.log(eval('[secret, other, typeof K, d, v, f(), o.p].join()'));\n")],
    );
}

#[test]
fn a_name_an_eval_inside_a_function_refers_to_stays() {
    same_as_node("nested", &[("a.js", "function g() { const inner = 7; return eval('inner + outer'); }\nconst outer = 1;\nconsole.log(g());\n")]);
}

#[test]
fn an_eval_may_assign_a_name_nothing_else_mentions() {
    same_as_node("assign", &[("a.js", "function value() {}\nfunction replace() { eval('value = 1'); }\nreplace();\nconsole.log('ok');\n")]);
}

#[test]
fn imports_only_an_eval_refers_to_stay() {
    same_as_node("imports", &[("a.js", "import { lib, unused } from './b.js';\nconsole.log(eval('[lib, unused].join()'));\n"), ("b.js", "export const lib = 'L';\nexport const unused = 'U';\n")]);
}

#[test]
fn the_module_with_the_eval_keeps_its_names_when_another_declares_the_same() {
    same_as_node(
        "collision",
        &[("a.js", "import { get } from './b.js';\nconst hidden = 'a';\nconsole.log(get(), hidden);\n"), ("b.js", "const hidden = 'b';\nexport function get() { return eval('hidden'); }\n")],
    );
}
