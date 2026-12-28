//! A constant that only reads a member of a namespace import (`export const describe = core.describe`) runs nothing, so when nothing reads
//! the constant it goes, and the function it names goes with it. A read of a name the namespace does not have, or of one that is called,
//! stays where it is.

use std::process::Command;

fn bundle(files: &[(&str, &str)]) -> (String, String, String) {
    let dir = std::env::temp_dir().join(format!("rkp-nsread-{}-{}", std::process::id(), files[0].1.len()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap();
    }
    let pack = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.mjs", "--minify", "--format=esm", "--outfile", "o.mjs"]).output().unwrap();
    assert!(pack.status.success(), "{}", String::from_utf8_lossy(&pack.stderr));
    let out = std::fs::read_to_string(dir.join("o.mjs")).unwrap();
    let run = |f: &str| String::from_utf8_lossy(&Command::new("node").current_dir(&dir).arg(f).output().unwrap().stdout).to_string();
    let result = (out, run("main.mjs"), run("o.mjs"));
    let _ = std::fs::remove_dir_all(&dir);
    result
}

#[test]
fn an_unread_constant_that_reads_a_namespace_member_goes_with_what_it_names() {
    let (out, expected, got) = bundle(&[
        ("core.mjs", "export function describeThing(d) { return 'LONG_DESCRIBE_' + d; }\nexport function other(d) { return d + 1; }\n"),
        ("mid.mjs", "import * as core from './core.mjs';\nexport const describeThing = core.describeThing;\nexport function used(x) { return core.other(x); }\n"),
        ("main.mjs", "import * as z from './mid.mjs';\nconsole.log(z.used(1));\n"),
    ]);
    assert_eq!(expected, got, "{out}");
    assert!(!out.contains("LONG_DESCRIBE_"), "{out}");
}

#[test]
fn a_namespace_member_that_is_read_or_called_stays() {
    let (out, expected, got) = bundle(&[
        ("core.mjs", "export function describeThing(d) { return 'LONG_DESCRIBE_' + d; }\nexport const tag = 'T';\n"),
        ("mid.mjs", "import * as core from './core.mjs';\nexport const describeThing = core.describeThing;\nexport const called = core.describeThing('x');\n"),
        ("main.mjs", "import * as z from './mid.mjs';\nconsole.log(z.called, typeof z.describeThing);\n"),
    ]);
    assert_eq!(expected, got, "{out}");
    assert!(out.contains("LONG_DESCRIBE_"), "{out}");
}

#[test]
fn a_question_for_a_name_of_a_namespace_keeps_none_of_its_exports() {
    let (out, expected, got) = bundle(&[
        ("lib.mjs", "export const big = () => 'BIG_UNUSED';\nexport const useId = () => 'UID';\nexport * from './more.mjs';\nexport default 1;\n"),
        ("more.mjs", "export const far = () => 'FAR_UNUSED';\n"),
        ("main.mjs", "import * as ns from './lib.mjs';\nlet id;\nif ('useId' in ns) id = ns.useId?.();\nelse id = 'NO_SUCH_NAME';\nconsole.log(id, 'far' in ns, 'default' in ns, 'none' in ns, 'toString' in ns, !('big' in ns));\n"),
    ]);
    assert_eq!(expected, got, "{out}");
    for gone in ["BIG_UNUSED", "FAR_UNUSED", "NO_SUCH_NAME", " in "] {
        assert!(!out.contains(gone), "{gone}: {out}");
    }
}

#[test]
fn a_question_only_the_program_can_answer_is_asked() {
    // `star` may have any name of the CommonJS module; `local` is no namespace; the `star` of `ask` is another variable; `name` is not written out.
    let (out, expected, got) = bundle(&[
        ("c.cjs", "exports.fromCommonJs = 1;\n"),
        ("star.mjs", "export * from './c.cjs';\nexport const own = 1;\n"),
        ("main.mjs", "import * as star from './star.mjs';\nconst local = { a: 1 };\nconst ask = (star) => 'own' in star;\nconst name = ['own'][0];\nconsole.log('own' in star, 'nothing' in star, 'a' in local, 'b' in local, ask({}), name in star);\n"),
    ]);
    assert_eq!(expected, got, "{out}");
    assert!(out.contains("\"nothing\"in"), "{out}");
}
