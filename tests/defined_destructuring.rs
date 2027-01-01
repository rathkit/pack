//! `const { A } = process.env` reads what is defined for `process.env.A`, when `process.env` itself is defined as an empty object.
use std::process::Command;

fn bundle(name: &str, code: &str, defines: &[&str]) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-destructured-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.js"), code).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_rkp"));
    command.current_dir(&dir).args(["bundle", "a.js", "--outfile", "o.js"]);
    for define in defines {
        command.args(["--define", define]);
    }
    let run = command.output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let text = std::fs::read_to_string(dir.join("o.js")).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    text
}

#[test]
fn a_pattern_reads_the_defined_properties() {
    let code = "const { A, B: b = 1, NOT_THERE, ...rest } = process.env;\nlet c;\n({ A: c } = process.env);\nconsole.log(A, b, NOT_THERE, rest, c);\n";
    let text = bundle("read", code, &["process.env={}", "process.env.A=\"one\"", "process.env.B=\"two\"", "process.env.SECRET=\"three\""]);
    assert!(text.contains("= ({ A: \"one\", B: \"two\" });"), "{text}");
    assert!(text.contains("{ A: c } = ({ A: \"one\" })"), "{text}");
    // What the program does not ask for is not in it.
    assert!(!text.contains("three"), "{text}");
}

#[test]
fn without_a_definition_of_the_object_nothing_changes() {
    let text = bundle("kept", "const { A } = process.env;\nconsole.log(A);\n", &["process.env.A=\"one\""]);
    assert!(text.contains("= process.env;"), "{text}");
}
