//! A variable that only functions nothing calls assign is a constant: Svelte's `async_mode_flag`, which `enable_async_mode_flag()` sets in the
//! programs that import it.

use std::process::Command;

/// The output for `main.js` with `flags.js` and `heavy.js` beside it, plain and minified; both print what the sources print.
fn build(name: &str, flags: &str, main: &str) -> [String; 2] {
    let dir = std::env::temp_dir().join(format!("rkp-switches-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in [("package.json", "{ \"type\": \"module\" }"), ("flags.js", flags), ("main.js", main), ("heavy.js", "export const heavy = (...all) => 'HEAVY' + all;\n")] {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let said = |file: &str| {
        let run = Command::new("node").current_dir(&dir).args(["--input-type=module", "-e", &format!("const m = await import('./{file}'); if (m.after) console.log(m.after());")]).output().expect("node starts");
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

const USE: &str = "import { heavy } from './heavy.js'; import { on } from './flags.js'; const run = () => (on ? heavy(1) : 'light'); console.log(run());\n";

#[test]
fn a_switch_nothing_turns_on_is_off() {
    let cases = [
        "export let on = false; export function turnOn() { on = true; }\n",
        "export let on; export const set = (value) => { on = value; }, toggle = () => { on = !on; };\n",
        "let on = null; function set(value) { [on] = value; } function count() { on++; } export { on, set, count };\n",
        // The module reads it too, and one function calls another that nothing else calls.
        "export let on = false; export const state = () => on; export function turnOn() { on = true; }\n",
    ];
    for (i, flags) in cases.iter().enumerate() {
        for out in build(&format!("off{i}"), flags, USE) {
            assert!(!out.contains("HEAVY"), "{flags}: {out}");
        }
    }
}

#[test]
fn a_switch_something_can_turn_on_stays() {
    let flags = "export let on = false; export function turnOn() { on = true; }\n";
    let cases = [
        ("imported", flags, format!("import {{ turnOn }} from './flags.js'; turnOn(); {USE}")),
        ("renamed", flags, format!("import {{ turnOn as go }} from './flags.js'; setTimeout(go); export const after = () => (go(), run()); {USE}")),
        ("namespace", flags, format!("import * as all from './flags.js'; all['turn' + 'On'](); {USE}")),
        ("passed on", flags, format!("export {{ turnOn }} from './flags.js'; import * as me from './main.js'; export const after = () => (me.turnOn(), run()); {USE}")),
        ("lazy", flags, format!("export const after = async () => ((await import('./flags.js')).turnOn(), run()); {USE}")),
        ("called inside", "export let on = false; function turnOn() { on = true; } turnOn();\n", USE.to_string()),
        ("used inside", "export let on = false; function turnOn() { on = true; } export const start = () => turnOn();\n", format!("import {{ start }} from './flags.js'; start(); {USE}")),
        ("assigned at the top", "export let on = false; export function turnOn() { on = true; } on = 1;\n", USE.to_string()),
        ("eval", "export let on = false; export function turnOn() { on = true; } eval('turnOn()');\n", USE.to_string()),
    ];
    for (name, flags, main) in cases {
        for out in build(&name.replace(' ', "-"), flags, &main) {
            assert!(out.contains("HEAVY"), "{name}: {out}");
        }
    }
}
