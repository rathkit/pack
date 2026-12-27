//! A constant of the top level is written as its value where it is read (`const tag = '[object Null]'` and `x === tag`), and its
//! declaration goes. Each program is run in Node as written and as bundled and minified and must print the same lines. The hazard cases
//! read the constant before its declaration has run (a hoisted function called early, by a plain call, a getter, `valueOf`, a method added
//! to a prototype, a cycle of imports): there the read must stay a read, and the output says `undefined` as the source does.
//! `declared` says for a string whether the output still declares a name with it (`var e="text"`): not where the read was written as the
//! value, yes where the read stays a read.

use std::process::Command;

struct Case {
    name: &'static str,
    files: &'static [(&'static str, &'static str)],
    declared: &'static [(&'static str, bool)],
}

const CASES: &[Case] = &[
    Case {
        name: "a constant read in a function declaration that is called after it",
        files: &[("main.mjs", "const tag = 'LONG_TAG_a';\nfunction check(x) { return x === tag; }\nconsole.log(check(1), check('b'));\n")],
        declared: &[("LONG_TAG_a", false)],
    },
    Case {
        name: "a constant of another module",
        files: &[("main.mjs", "import { LABEL } from './b.mjs';\nfunction show() { return LABEL + '!'; }\nconsole.log(show());\n"), ("b.mjs", "export const LABEL = 'LONG_LABEL_b';\n")],
        declared: &[("LONG_LABEL_b", false)],
    },
    Case {
        name: "a function declaration called before the declaration has run",
        files: &[("main.mjs", "console.log(String(f()));\nvar K = 'LONG_K_c';\nfunction f() { return K; }\nconsole.log(f());\n")],
        declared: &[("LONG_K_c", true)],
    },
    Case {
        name: "an initializer that calls the function",
        files: &[("main.mjs", "var early = f();\nvar K = 'LONG_K_d';\nfunction f() { return K; }\nconsole.log(String(early), f());\n")],
        declared: &[("LONG_K_d", true)],
    },
    Case {
        name: "a getter that reaches the function",
        files: &[("main.mjs", "var o = { get p() { return f(); } };\nvar early = o.p;\nvar K = 'LONG_K_e';\nfunction f() { return K; }\nconsole.log(String(early), f());\n")],
        declared: &[("LONG_K_e", true)],
    },
    Case {
        name: "a valueOf that reaches the function",
        files: &[("main.mjs", "var o = { valueOf() { return f(); } };\nvar early = o + '';\nvar K = 'LONG_K_f';\nfunction f() { return K; }\nconsole.log(early, f());\n")],
        declared: &[("LONG_K_f", true)],
    },
    Case {
        name: "a getter defined by a call and then read",
        files: &[("main.mjs", "var o = {};\nObject.defineProperty(o, 'p', { get() { return f(); } });\nvar early = o.p;\nvar K = 'LONG_K_g';\nfunction f() { return K; }\nconsole.log(String(early), f());\n")],
        declared: &[("LONG_K_g", true)],
    },
    Case {
        name: "a method added to a prototype and called before the declaration",
        files: &[("main.mjs", "function X() {}\nX.prototype.m = function () { return f(); };\nvar early = new X().m();\nvar K = 'LONG_K_h';\nfunction f() { return K; }\nconsole.log(String(early), f());\n")],
        declared: &[("LONG_K_h", true)],
    },
    Case {
        name: "a class whose method reaches the function",
        files: &[("main.mjs", "class C { m() { return f(); } }\nvar early = new C().m();\nvar K = 'LONG_K_i';\nfunction f() { return K; }\nconsole.log(String(early), f());\n")],
        declared: &[("LONG_K_i", true)],
    },
    Case {
        name: "a callback given to a call that runs it at once",
        files: &[("main.mjs", "var early = [1].map(() => f())[0];\nvar K = 'LONG_K_j';\nfunction f() { return K; }\nconsole.log(String(early), f());\n")],
        declared: &[("LONG_K_j", true)],
    },
    Case {
        name: "a cycle of imports: the other module runs first and calls a function that reads the constant",
        files: &[
            ("main.mjs", "import { run } from './a.mjs';\nconsole.log(run());\n"),
            ("a.mjs", "import './b.mjs';\nexport var K = 'LONG_K_k';\nexport function get() { return K; }\nexport function run() { return String(get()); }\n"),
            ("b.mjs", "import { get } from './a.mjs';\nglobalThis.seen = String(get());\nconsole.log('b saw', globalThis.seen);\n"),
        ],
        declared: &[("LONG_K_k", true)],
    },
    Case {
        name: "a number read as a member",
        files: &[("main.mjs", "const N = 5.5;\nconsole.log(N.toFixed(1), N + 1);\n")],
        declared: &[],
    },
    Case {
        name: "a name as a shorthand property and in a template",
        files: &[("main.mjs", "const label = 'LONG_label_l';\nfunction make() { return { label, text: `${label}!` }; }\nconsole.log(JSON.stringify(make()));\n")],
        declared: &[],
    },
    Case {
        name: "a constant that is the default export",
        files: &[("main.mjs", "import value from './b.mjs';\nconsole.log(value);\n"), ("b.mjs", "const K = 'LONG_K_m';\nexport default K;\n")],
        declared: &[],
    },
    Case {
        name: "a constant read in a loop, in a class, and by `typeof`",
        files: &[("main.mjs", "const LIMIT = 3;\nconst NAME = 'LONG_NAME_n';\nclass Box { static n = LIMIT; get name() { return NAME; } }\nlet total = 0;\nfor (let i = 0; i < LIMIT; i++) total += i;\nconsole.log(total, Box.n, new Box().name, typeof LIMIT);\n")],
        declared: &[("LONG_NAME_n", false)],
    },
    Case {
        name: "a constant that is assigned stays",
        files: &[("main.mjs", "var K = 'LONG_K_o';\nfunction bump() { K = K + '+'; }\nbump();\nconsole.log(K);\n")],
        declared: &[("LONG_K_o", true)],
    },
];

/// Whether the text is the value of a declaration in the output: `name="text"` (not `a==="text"`).
fn declares(output: &str, text: &str) -> bool {
    let quoted = format!("\"{text}\"");
    output.match_indices(&quoted).any(|(at, _)| {
        let before = output.as_bytes();
        at >= 2 && before[at - 1] == b'=' && (before[at - 2].is_ascii_alphanumeric() || before[at - 2] == b'_' || before[at - 2] == b'$')
    })
}

fn run(dir: &std::path::Path, file: &str) -> String {
    let out = Command::new("node").current_dir(dir).arg(file).output().unwrap();
    assert!(out.status.success(), "{file}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn constants_are_written_as_their_values() {
    let root = std::env::temp_dir().join(format!("rkp-topconst-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (i, case) in CASES.iter().enumerate() {
        let dir = root.join(i.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in case.files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let pack = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.mjs", "--minify", "--format=esm", "--outfile", "o.mjs"]).output().unwrap();
        assert!(pack.status.success(), "{}: {}", case.name, String::from_utf8_lossy(&pack.stderr));
        let (expected, got) = (run(&dir, "main.mjs"), run(&dir, "o.mjs"));
        let output = std::fs::read_to_string(dir.join("o.mjs")).unwrap();
        assert_eq!(expected, got, "{}\n{output}", case.name);
        for (text, declared) in case.declared {
            assert_eq!(declares(&output, text), *declared, "{}: the output {} declare `{text}`\n{output}", case.name, if *declared { "should" } else { "should not" });
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_number_only_other_modules_read_is_written_where_they_read_it() {
    let dir = std::env::temp_dir().join(format!("rkp-topconst-num-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("flags.mjs"), "export const WIDE = 1 << 10;\nexport const TALL = 512 + 1;\nexport const BELOW = -1 * 3;\n").unwrap();
    std::fs::write(dir.join("main.mjs"), "import { WIDE, TALL, BELOW } from './flags.mjs';\nfunction has(x) { return [x & WIDE, x & TALL, x | WIDE, WIDE.toString(), BELOW]; }\nconsole.log(String(has(Number(process.argv.length))), String(has(TALL)));\n").unwrap();
    let pack = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.mjs", "--minify", "--format=esm", "--outfile", "o.mjs"]).output().unwrap();
    assert!(pack.status.success(), "{}", String::from_utf8_lossy(&pack.stderr));
    let output = std::fs::read_to_string(dir.join("o.mjs")).unwrap();
    assert_eq!(run(&dir, "main.mjs"), run(&dir, "o.mjs"), "{output}");
    assert!(!output.contains("=1024") && !output.contains("=513"), "{output}");
    assert!(output.contains("&1024"), "{output}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_flag_is_a_constant_only_when_nothing_in_the_bundle_sets_it() {
    for (name, main, fixed) in [
        ("unused setter", "import { on, label } from './flags.mjs';\nconsole.log(label(), on);\n", true),
        ("setter that is called", "import { on, label, enable } from './flags.mjs';\nconsole.log(label(), on);\nenable();\nconsole.log(label(), on);\n", false),
    ] {
        let dir = std::env::temp_dir().join(format!("rkp-topconst-flag-{}-{fixed}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("flags.mjs"), "export let on = false;\nexport function enable() { on = true; }\nexport function label() { if (on) { return 'WAS_ON'; } return 'was_off'; }\n").unwrap();
        std::fs::write(dir.join("main.mjs"), main).unwrap();
        let pack = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.mjs", "--minify", "--format=esm", "--outfile", "o.mjs"]).output().unwrap();
        assert!(pack.status.success(), "{name}: {}", String::from_utf8_lossy(&pack.stderr));
        let output = std::fs::read_to_string(dir.join("o.mjs")).unwrap();
        assert_eq!(run(&dir, "main.mjs"), run(&dir, "o.mjs"), "{name}\n{output}");
        assert_eq!(!output.contains("WAS_ON"), fixed, "{name}\n{output}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_string_made_of_constants_is_written_as_the_one_string() {
    for (name, main, expect) in [
        // The pieces are read once each: the joined string stands where it is read, and no name is left.
        ("pieces read once", "const A = 'LONG_A_x';\nconst B = '[' + A + ']';\nconst C = 'p-' + B + '-q';\nfunction f() { return C; }\nconsole.log(f());\n", &["p-[LONG_A_x]-q"][..]),
        // The joined string is read twice, so it stays declared, as one string.
        ("joined read twice", "const A = 'LONG_A_y';\nconst B = '[' + A + ']';\nfunction f() { return B + B; }\nconsole.log(f());\n", &["[LONG_A_y]"][..]),
        // A piece that two constants read stays a name: its text is not written twice.
        ("piece read twice", "const A = 'LONG_A_z';\nconst B = '[' + A + ']';\nconst C = '(' + A + ')';\nfunction f() { return B + C + B + C; }\nconsole.log(f());\n", &[][..]),
        // A piece declared after the join is not there yet when the join runs: nothing is folded.
        ("piece declared later", "function f() { return B; }\nvar B = 'x' + A + 'y';\nvar A = 'LONG_A_w';\nconsole.log(String(f()));\n", &[][..]),
    ] {
        let dir = std::env::temp_dir().join(format!("rkp-topconst-join-{}-{}", std::process::id(), name.replace(' ', "-")));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("main.mjs"), main).unwrap();
        let pack = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.mjs", "--minify", "--format=esm", "--outfile", "o.mjs"]).output().unwrap();
        assert!(pack.status.success(), "{name}: {}", String::from_utf8_lossy(&pack.stderr));
        let output = std::fs::read_to_string(dir.join("o.mjs")).unwrap();
        assert_eq!(run(&dir, "main.mjs"), run(&dir, "o.mjs"), "{name}\n{output}");
        for text in expect {
            assert!(output.contains(text), "{name}: the output should hold `{text}` as one string\n{output}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Values that are worked out: a negative number, `NaN`, infinity, and arithmetic on earlier constants. Each is read where parentheses matter.
#[test]
fn numbers_that_are_worked_out_are_written_where_they_are_read() {
    let reads = "[v > K, v - K, -K, K ** 2, (-K) ** 1, v === K, [K], K.toFixed(1), v-K, `${K}`, { K }, K / 2, 2 / K, ~K, typeof K, !K, K ? 1 : 2, v+ +K, v - -K, Object.is(K, -0), K in [1], (K, 3)]";
    for (n, (declarations, gone)) in [("K = -1", true), ("K = 0 / 0", true), ("K = 1 / 0", true), ("K = -1 / 0", true), ("MAX = 4294967295, K = MAX - 1", false), ("MAX = 9, K = MAX >>> 1", true), ("A = 3, B = -(A * 2), K = B + A", true), ("K = 1 / 3", false), ("K = -0", false), ("K = 0 * -1", false)].into_iter().enumerate() {
        let dir = std::env::temp_dir().join(format!("rkp-top-numbers-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let show = "const show = (v) => JSON.stringify(v, (k, x) => typeof x === 'number' ? (Object.is(x, -0) ? '-0' : String(x)) : x);";
        for (file, order) in [("after.mjs", format!("var {declarations};\nconsole.log(show(f(5)));")), ("before.mjs", format!("console.log(show(g()));\nvar {declarations};\nconsole.log(show(g()));"))] {
            let source = format!("{show}\n{order}\nfunction f(v) {{ return {reads}; }}\nfunction g() {{ return [K, String(K)]; }}\n");
            std::fs::write(dir.join(file), &source).unwrap();
            let built = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", file, "--minify", "--format=esm", "--no-config", "--outfile", "out.mjs"]).output().unwrap();
            assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
            let run = |file: &str| {
                let run = Command::new("node").current_dir(&dir).arg(file).output().unwrap();
                assert!(run.status.success(), "{}\n{}", String::from_utf8_lossy(&run.stderr), std::fs::read_to_string(dir.join(file)).unwrap());
                String::from_utf8_lossy(&run.stdout).into_owned()
            };
            assert_eq!(run("out.mjs"), run(file), "{declarations} in {file}");
        }
        // Read once, the declaration goes.
        std::fs::write(dir.join("once.mjs"), format!("var {declarations};\nconsole.log(h(5));\nfunction h(v) {{ return v ? v > K ? h(v - 1) : [v] : 0; }}\n")).unwrap();
        let built = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "once.mjs", "--minify", "--format=esm", "--no-config"]).output().unwrap();
        let text = String::from_utf8_lossy(&built.stdout).into_owned();
        assert!(!(gone || declarations.contains("MAX")) || !text.contains("var ") && !text.contains("let "), "{declarations}: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
