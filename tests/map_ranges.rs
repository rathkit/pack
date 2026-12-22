//! A big source map is traced and written in ranges, each on a thread of its own: it must be the map that one thread writes from start to end.

use std::path::{Path, PathBuf};
use std::process::Command;

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rkp-map-ranges-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    dir
}

/// The code and the map of a build whose ranges hold at least `least` tokens, and what the build said about its steps.
fn build(dir: &Path, minify: bool, least: u32) -> (String, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rkp"));
    command.current_dir(dir).args(["bundle", "main.js", "--sourcemap", "--no-config", "--outfile", "out/main.js"]);
    if minify {
        command.arg("--minify");
    }
    let done = command.env("RATHKIT_CACHE", "off").env("RATHKIT_TIMING", "1").env("RATHKIT_MAP_ANCHORS", least.to_string()).output().expect("rkp");
    let said = String::from_utf8_lossy(&done.stderr).into_owned();
    assert!(done.status.success(), "{said}");
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).expect(name);
    (read("out/main.js"), read("out/main.js.map"), said)
}

/// Builds with ranges of many sizes and compares each with the build in one range. Returns what the last build said.
fn same_in_every_range(dir: &Path) -> String {
    let mut said = String::new();
    for minify in [true, false] {
        let whole = build(dir, minify, u32::MAX);
        assert!(whole.1.contains("\"mappings\":\"") && whole.1.len() > 1000, "a map was written");
        for least in [1, 2, 3, 5, 8, 13, 40, 150] {
            let parts = build(dir, minify, least);
            assert_eq!(parts.0, whole.0, "the code, minify {minify}, ranges of {least}");
            assert_eq!(parts.1, whole.1, "the map, minify {minify}, ranges of {least}");
            said = parts.2;
        }
    }
    said
}

/// Modules with what a map has to say: names that are written shorter, constants written in place of their names, a call
/// of a name that becomes several tokens (`(0, common.onlyHere)(1)`), text that is not ASCII, a
/// module that came with a map of its own, and generated code between them.
fn write_modules(dir: &Path) {
    let mut main = String::new();
    for i in 0..12 {
        let text = format!(
            "import {{ limit{next}, scale{next} }} from './part{next}.js';\nconst greeting{i} = 'héllo 𝒳 {i}';\nexport const limit{i} = 7{i}00;\nexport const scale{i} = 'scale {i}';\n\
             export function describe{i}(firstValue, secondValue) {{\n  const joined = greeting{i} + firstValue + limit{next} + scale{next} + limit{next};\n  if (secondValue > limit{next}) return [joined, limit{next}, limit{next}];\n  return joined + secondValue;\n}}\n",
            next = (i + 1) % 12
        );
        std::fs::write(dir.join(format!("part{i}.js")), text).expect("part");
        main += &format!("import {{ describe{i} }} from './part{i}.js';\n");
    }
    // Two lines of `made.ts`, written as they would be by a compiler.
    std::fs::write(dir.join("made.js"), "export function made(value) {\n  return value * 2;\n}\n//# sourceMappingURL=made.js.map\n").expect("made");
    std::fs::write(dir.join("made.js.map"), r#"{"version":3,"file":"made.js","sources":["made.ts"],"sourcesContent":["export function made(value: number) {\n  return value * 2\n}\n"],"names":[],"mappings":"AAAA,OAAO,SAAS,KAAK,KAAa;AAChC,SAAO,QAAQ;AACjB"}"#).expect("map");
    main += "import { made } from './made.js';\nimport common, { onlyHere } from './common.cjs';\n";
    std::fs::write(dir.join("common.cjs"), "exports.answer = function (question) { return question + 42; };\nexports.onlyHere = function (question) { return question - 42; };\n").expect("common");
    for i in 0..12 {
        main += &format!("console.log(describe{i}({i}, made({i})), common.answer({i}), onlyHere({i}));\n");
    }
    std::fs::write(dir.join("main.js"), main).expect("main");
}

#[test]
fn a_map_written_in_ranges_is_the_one_written_in_one_go() {
    let dir = folder("many");
    write_modules(&dir);
    let said = same_in_every_range(&dir);
    // The module with a map of its own is shown as the file it was made from, which is not what was written ahead.
    assert!(said.contains("source texts: copied in another order"), "{said}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn source_texts_written_ahead_are_the_ones_the_map_needs() {
    let dir = folder("ahead");
    write_modules(&dir);
    let main = std::fs::read_to_string(dir.join("main.js")).expect("main").replace("import { made } from './made.js';", "const made = (value) => value * 3;");
    std::fs::write(dir.join("main.js"), main).expect("main");
    let said = same_in_every_range(&dir);
    assert!(said.contains("source texts: in the order written"), "{said}");
    let _ = std::fs::remove_dir_all(&dir);
}
