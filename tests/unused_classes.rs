//! A class that nothing uses goes, whatever its members are named: with `[Symbol.iterator]`, or with a symbol that the program made. So does the call of
//! a function that only makes a value, when nothing uses that, also when the function is an arrow function that a `const` holds.

use std::process::Command;

/// The output for `main.js` with `m.js` and `keys.js` beside it, plain and minified; both print what the sources print.
fn build(name: &str, module: &str, main: &str) -> [String; 2] {
    let dir = std::env::temp_dir().join(format!("rkp-classes-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in [("package.json", "{ \"type\": \"module\" }"), ("m.js", module), ("main.js", main), ("keys.js", "export const KEY = Symbol('key'), TEXT = 'text', OBJECT = { toString() { console.log('read'); return 'k'; } }, make = (a) => ({ a });\n")] {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let said = |file: &str| {
        let run = Command::new("node").current_dir(&dir).arg(file).output().expect("node starts");
        assert!(run.status.success(), "{name} {file}: {}", String::from_utf8_lossy(&run.stderr));
        String::from_utf8_lossy(&run.stdout).into_owned()
    };
    let outs = [&[][..], &["--minify"]].map(|args| {
        let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--outfile", "out.js"]).args(args).output().unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        assert_eq!(said("out.js"), said("main.js"), "{name} {args:?}");
        std::fs::read_to_string(dir.join("out.js")).unwrap()
    });
    let _ = std::fs::remove_dir_all(&dir);
    outs
}

const MAIN: &str = "import { used } from './m.js'; console.log(used);\n";

#[test]
fn an_unused_class_goes_whatever_its_members_are_named() {
    let cases = [
        "export const used = 1; export class Gone extends Set { [Symbol.iterator]() { return 'HEAVY'; } }\n",
        "const KEY = Symbol('own'); export const used = 1; export class Gone { [KEY]() { return 'HEAVY'; } }\n",
        "import { KEY, TEXT } from './keys.js'; export const used = 1; export class Gone extends URL { [KEY]() { return 'HEAVY'; } static [TEXT] = 1; }\n",
        "import { KEY } from './keys.js'; export const used = 1; export const gone = { [KEY]: 'HEAVY' };\n",
        // A function that makes such an object is called and its result not used.
        "import { KEY } from './keys.js'; const box = (value) => { let held = value; return { [KEY]: 'HEAVY', get current() { return held; } }; }; export const used = 1, gone = box(2);\n",
    ];
    for (i, module) in cases.iter().enumerate() {
        for out in build(&format!("gone{i}"), module, MAIN) {
            assert!(!out.contains("HEAVY"), "{module}: {out}");
        }
    }
}

#[test]
fn a_class_whose_key_runs_code_stays() {
    let cases = [
        "import { OBJECT } from './keys.js'; export const used = 1; export class Kept { [OBJECT]() { return 'HEAVY'; } }\n",
        "let key = Symbol('a'); key = { toString() { console.log('ran'); return 'k'; } }; export const used = 1; export class Kept { [key]() { return 'HEAVY'; } }\n",
        "export const used = 1; export class Kept { static [Symbol.iterator] = console.log('HEAVY'); }\n",
    ];
    for (i, module) in cases.iter().enumerate() {
        for out in build(&format!("kept{i}"), module, MAIN) {
            assert!(out.contains("HEAVY"), "{module}: {out}");
        }
    }
}

#[test]
fn an_unused_call_of_a_function_in_a_constant_goes() {
    let cases = [
        "const make = () => ({ a: 'HEAVY' }); export const used = 1; export const gone = make();\n",
        "const make = function (a) { const all = { a }; all.b = 'HEAVY'; return all; }; export const used = 1; export const gone = make(2);\n",
        "const twice = (a) => a * 2; const text = (a) => { return `HEAVY${a}`; }; export const used = twice(2); export const gone = { [text(1)]: twice(3) };\n",
        "import { make } from './keys.js'; export const used = 1; export const gone = make('HEAVY');\n",
    ];
    for (i, module) in cases.iter().enumerate() {
        for out in build(&format!("call{i}"), module, MAIN) {
            assert!(!out.contains("HEAVY"), "{module}: {out}");
        }
    }
}

#[test]
fn a_call_that_does_something_stays() {
    let cases = [
        "const make = () => { console.log('HEAVY'); return {}; }; export const used = 1; export const kept = make();\n",
        "const make = (a = console.log('HEAVY')) => ({ a }); export const used = 1; export const kept = make();\n",
        "const make = ({ a }) => ({ a }); export const used = 1; export const kept = make({ get a() { console.log('HEAVY'); return 1; } });\n",
        "let make = () => ({}); make = () => console.log('HEAVY'); export const used = 1; export const kept = make();\n",
        "const text = (a) => `${a}`; export const used = 1; export const kept = text({ toString() { console.log('HEAVY'); return ''; } });\n",
        "const make = (a) => a.b; export const used = 1; export const kept = make({ get b() { console.log('HEAVY'); } });\n",
    ];
    for (i, module) in cases.iter().enumerate() {
        for out in build(&format!("runs{i}"), module, MAIN) {
            assert!(out.contains("HEAVY"), "{module}: {out}");
        }
    }
}
