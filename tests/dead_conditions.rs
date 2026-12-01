//! A condition may be always truthy or always falsy where its value is not known (`x && false`). The branch that never runs is left out,
//! and what evaluating the condition does still happens.

use std::process::Command;

/// Bundles `a.js`, plain and minified, checks that Node prints the same for each output as for the source, and returns the two outputs.
fn same_as_node(name: &str, source: &str) -> [String; 2] {
    let dir = std::env::temp_dir().join(format!("rkp-dead-conditions-{}-{name}", std::process::id()));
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
    [&[][..], &["--minify"][..]].map(|flags| {
        // A definition, as a production build has: branches are only decided in a build with one.
        let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "a.js", "--format=esm", "--outfile", "o.js", "--define", "DEBUG=false"]).args(flags).output().unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        let text = std::fs::read_to_string(dir.join("o.js")).unwrap();
        assert_eq!(node("o.js"), expected, "{flags:?}: {text}");
        text
    })
}

#[test]
fn what_only_a_branch_that_never_runs_uses_is_left_out() {
    let source = "globalThis.DEBUG = false;\nfunction onlyThere() { return 'dropped-text'; }\nfunction run(x) {\n  if (x && false) console.log(onlyThere());\n  else console.log('else');\n  console.log(x && DEBUG ? onlyThere() : 'alt');\n  if (!(x || true)) console.log(onlyThere());\n  if (x || !DEBUG) console.log('then'); else console.log(onlyThere());\n}\nrun(1);\nrun(0);\n";
    for output in same_as_node("dropped", source) {
        assert!(!output.contains("dropped-text"), "{output}");
    }
}

#[test]
fn what_the_condition_does_still_happens() {
    let source = "const o = { get g() { console.log('get'); return 1; } };\nfunction f() { console.log('call'); return true; }\nif (f() && false) console.log('no'); else console.log('yes');\nconsole.log(o.g || true ? 'a' : 'b');\nif (missing() && false) {}\nfunction missing() { console.log('missing'); }\ntry { if (later && false) {} console.log('no throw'); } catch (e) { console.log(e.name); }\nlet later = 1;\ntry { console.log(nowhere && false ? 1 : 2); } catch (e) { console.log(e.name); }\n";
    same_as_node("effects", source);
}

/// The branch alone would be emptied before the minifier runs, so this checks that the condition itself is gone from the minified output.
#[test]
fn a_condition_that_only_reads_var_and_function_names_goes_with_its_branch() {
    let source = "globalThis.DEBUG = false;\nfunction helper() {}\nvar early = late && false ? 'dropped-a' : 'kept-a';\nvar late = 1;\nfunction run(n) {\n  var flag = n;\n  if (flag && false) console.log('dropped-b'); else console.log('kept-b');\n  console.log(!(helper || true) ? 'dropped-c' : 'kept-c');\n  if (n) if (helper && !true) console.log('dropped-d'); else console.log('kept-d'); else console.log('kept-e');\n}\nconsole.log(early);\nrun(1);\nrun(0);\n";
    let [_, minified] = same_as_node("only-reads", source);
    for gone in ["dropped-", "&&!1", "||!0", "&&false", "||true"] {
        assert!(!minified.contains(gone), "`{gone}` is still in {minified}");
    }
}
