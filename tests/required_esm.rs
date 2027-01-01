//! What `require()` gives of an ES module says `__esModule`, which is how CommonJS code that Babel or TypeScript wrote finds its `default`.
use std::process::Command;

fn run(name: &str, files: &[(&str, &str)], more: &[&str]) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("rkp-required-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let built = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "a.js", "--outfile", "o.cjs", "--format", "cjs"]).args(more).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let text = std::fs::read_to_string(dir.join("o.cjs")).unwrap();
    let ran = Command::new("node").arg(dir.join("o.cjs")).output().unwrap();
    assert!(ran.status.success(), "{}\n{text}", String::from_utf8_lossy(&ran.stderr));
    std::fs::remove_dir_all(&dir).unwrap();
    (String::from_utf8_lossy(&ran.stdout).trim().to_string(), text)
}

const MODULE: (&str, &str) = ("m.js", "export default 5;\nexport const k = 1;\n");
const ASKS: &str = "const m = require('./m.js');\nconst inner = (x) => (x && x.__esModule ? x.default : x);\nconsole.log(inner(m), Object.keys(m).join());\n";

#[test]
fn a_required_module_gives_its_default_to_code_that_asks() {
    for more in [&[][..], &["--minify"], &["--target", "es5"], &["--target", "es5", "--minify"]] {
        let (said, text) = run("default", &[("a.js", ASKS), MODULE], more);
        assert!(said == "5 default,k" || said == "5 k,default", "{more:?} {said}\n{text}");
    }
}

#[test]
fn a_module_may_export_the_name_itself() {
    let (said, text) = run("own", &[("a.js", "const m = require('./m.js');\nconsole.log(m.__esModule, m.k);\n"), ("m.js", "export const __esModule = 'own';\nexport const k = 1;\n")], &[]);
    assert_eq!(said, "own 1", "{text}");
}

#[test]
fn what_is_only_imported_says_nothing() {
    let (said, text) = run("imported", &[("a.js", "import * as m from './m.js';\nconst all = (x) => ['__esModule' in x, x.k].join();\nconsole.log(all(m));\n"), MODULE], &[]);
    assert_eq!(said, "false,1", "{text}");
    assert!(!text.contains("marked"), "{text}");
}
