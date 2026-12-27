//! What the files of one build take from each other goes by one or two letters when the output is minified; what an entry point or `import()` gives
//! keeps its names.

use std::process::Command;

fn build(name: &str, files: &[(&str, &str)], flags: &[&str]) -> (Vec<(String, String)>, String) {
    let dir = std::env::temp_dir().join(format!("rkp-shared-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{ \"type\": \"module\" }").unwrap();
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "one.js", "two.js", "--splitting", "--outdir", "out"]).args(flags).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let said = |root: &str| {
        let code = format!("const one = await import('./{root}one.js'), two = await import('./{root}two.js'); console.log(Object.keys(one).sort().join(), await one.run?.(), await two.run?.());");
        let run = Command::new("node").current_dir(&dir).args(["--input-type=module", "-e", &code]).output().expect("node starts");
        assert!(run.status.success(), "{name}: {}", String::from_utf8_lossy(&run.stderr));
        String::from_utf8_lossy(&run.stdout).into_owned()
    };
    let out = said("out/");
    assert_eq!(out, said(""), "{name} {flags:?}");
    let mut made: Vec<(String, String)> = std::fs::read_dir(dir.join("out")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "js")).map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&p).unwrap())).collect();
    made.sort();
    let _ = std::fs::remove_dir_all(&dir);
    (made, out)
}

const SHARED: &str = "let calls = 0; export function firstShared(x) { calls++; return [x, calls]; } export function secondShared(x) { calls += 2; return { x, calls }; }\n";

#[test]
fn names_between_files_are_short_when_minified() {
    let files = [
        ("shared.js", SHARED),
        ("one.js", "import { firstShared, secondShared } from './shared.js'; export const run = () => JSON.stringify([firstShared(1), secondShared(2)]);\n"),
        ("two.js", "import { firstShared, secondShared } from './shared.js'; export const run = () => JSON.stringify([secondShared(3), firstShared(4)]);\n"),
    ];
    let (made, _) = build("short", &files, &["--minify"]);
    assert_eq!(made.len(), 3);
    for (file, text) in &made {
        assert!(!text.contains("Shared"), "{file}: {text}");
    }
    // Output that is read keeps them: a second name would only make it longer.
    let (made, _) = build("plain", &files, &[]);
    assert!(made.iter().all(|(_, text)| text.contains("firstShared") && !text.contains("firstShared as")), "{made:?}");
}

#[test]
fn what_an_entry_point_gives_keeps_its_name() {
    // `one.js` is an entry point that the other one takes names from, and has exports called like the first short names.
    let files = [
        ("one.js", "export const a = 1, b = 2; let count = 0; export function counted() { return ++count; } export default a; export { b as c, count as 'a name' };\n"),
        ("two.js", "import { a, b, counted } from './one.js'; export const run = () => [a, b, counted(), counted()].join();\n"),
    ];
    build("entry", &files, &["--minify"]);
    let files = [
        ("one.js", "export const run = async () => { const all = await import('./later.js'); return [Object.keys(all).includes('longName'), all.longName(), all.default].join(); };\n"),
        ("two.js", "import { longName } from './later.js'; export const run = () => longName();\n"),
        ("later.js", "let n = 0; export const longName = () => ++n; export default 'later';\n"),
    ];
    build("dynamic", &files, &["--minify"]);
}

#[test]
fn many_names_all_differ() {
    let count = 200;
    let shared: String = (0..count).map(|i| format!("export const shared{i} = (x) => [x, {i}, typeof x];\n")).collect();
    let names: Vec<String> = (0..count).map(|i| format!("shared{i}")).collect();
    let one = format!("import {{ {0} }} from './shared.js'; export const run = () => [{0}].map((f) => f(1)).join();\n", names.join(", "));
    let two = format!("import {{ {0} }} from './shared.js'; export const run = () => [{0}].reverse().map((f) => f('a')).join();\n", names.join(", "));
    let (made, _) = build("many", &[("shared.js", &shared), ("one.js", &one), ("two.js", &two)], &["--minify"]);
    assert!(made.iter().all(|(_, text)| !text.contains("shared1")), "{made:?}");
}
