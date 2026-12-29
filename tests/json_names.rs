//! A JSON file that is imported is in the bundle with what the program asks of it (see `src/json_names.rs`). Each program does what it does when Node
//! runs it (with the file as a module), and a rebuild writes what a build from nothing writes.

use rathkit_pack::bundle::{self, Options};
use rathkit_pack::graph::{GraphOptions, ModuleCache, PATCHED_BUILDS};
use rathkit_pack::{link, shake};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::Ordering;

const SHOP: &str = r#"{ "name": "shop", "version": "1.2.3", "class": "k", "deps": { "a": 1, "b": [1, 2] }, "odd-key": true, "none": null }"#;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rkp-json-names-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// What the bundle of `main` prints, and its text.
fn run(dir: &Path, main: &str, args: &[&str]) -> (String, String) {
    std::fs::write(dir.join("main.js"), main).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(dir).args(["bundle", "main.js", "--outfile", "out.mjs"]).args(args).output().unwrap();
    assert!(built.status.success(), "{main}: {}", String::from_utf8_lossy(&built.stderr));
    let ran = Command::new("node").current_dir(dir).arg("out.mjs").output().unwrap();
    let said = if ran.status.success() { String::from_utf8_lossy(&ran.stdout).trim().to_string() } else { String::from_utf8_lossy(&ran.stderr).lines().find(|l| l.contains("Error")).unwrap_or("").to_string() };
    (said, std::fs::read_to_string(dir.join("out.mjs")).unwrap())
}

#[test]
fn only_what_is_asked_of_a_json_file_is_in_the_bundle() {
    if Command::new("node").arg("--version").output().is_err() {
        return;
    }
    let dir = scratch("asked");
    std::fs::write(dir.join("shop.json"), SHOP).unwrap();
    for main in [
        "import { version } from './shop.json'; console.log(version);",
        "import shop from './shop.json'; console.log(shop.version);",
        "import * as shop from './shop.json'; console.log(shop.version);",
        "import shop from './shop.json' with { type: 'json' }; console.log(shop.version);",
        "import { version as v } from './shop.json'; import shop from './shop.json'; console.log(v === shop.version && v);",
    ] {
        let (said, text) = run(&dir, main, &["--minify"]);
        assert_eq!(said, "1.2.3", "{main}");
        assert!(!text.contains("shop") && !text.contains("exports"), "{main}: {text}");
    }
    assert_eq!(run(&dir, "import { version } from './shop.json'; console.log(version);", &["--minify"]).1.trim(), "console.log(\"1.2.3\")");
    // Keywords, names that are no identifiers, and values that are objects.
    assert_eq!(run(&dir, "import { class as k, 'odd-key' as odd, none } from './shop.json'; console.log(k, odd, none);", &[]).0, "k true null");
    let (said, text) = run(&dir, "import shop from './shop.json'; const f = () => shop.deps; f().a = 5; console.log(shop.deps.a, f() === shop.deps);", &["--minify"]);
    assert_eq!(said, "5 true");
    assert!(!text.contains("1.2.3"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_json_file_used_in_another_way_is_whole() {
    if Command::new("node").arg("--version").output().is_err() {
        return;
    }
    let dir = scratch("whole");
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write("shop.json", SHOP);
    write("list.json", "[1, 2, 3]");
    write("text.json", "\"text\"");
    write("proto.json", r#"{ "__proto__": { "x": 1 }, "own": 2 }"#);
    write("twice.json", r#"{ "a": 1, "a": 2 }"#);
    write("numbers.json", r#"{ "big": 1e400, "zero": -0, "long": 12345678901234567890, "half": "\ud83d" }"#);
    write("pass.js", "export { version, default as all } from './shop.json';");
    write("star.js", "export * from './shop.json';");
    write("writes.js", "import shop from './shop.json'; export const write = () => { shop.version = '9'; };");
    for (main, expected) in [
        ("import shop from './shop.json'; console.log(Object.keys(shop).join());", "name,version,class,deps,odd-key,none"),
        ("import shop from './shop.json'; console.log(shop.missing, shop.toString());", "undefined [object Object]"),
        ("import shop from './shop.json'; const { version, ...rest } = shop; console.log(version, Object.keys(rest).length);", "1.2.3 5"),
        ("import shop from './shop.json'; shop.version = '2'; shop.none++; delete shop.name; console.log(shop.version, shop.none, 'name' in shop);", "2 1 false"),
        ("import shop from './shop.json'; [shop.name] = ['x']; ({ a: shop.class } = { a: 'y' }); console.log(shop.name, shop.class);", "x y"),
        ("import shop from './shop.json'; for (shop.name of ['z']); console.log(shop.name);", "z"),
        ("import shop from './shop.json'; import { write } from './writes.js'; write(); console.log(shop.version);", "9"),
        ("import shop, { version } from './shop.json'; import { write } from './writes.js'; write(); console.log(shop.version, version.length > 0);", "9 true"),
        ("import shop from './shop.json'; const key = 'version'; console.log(shop[key], shop?.name);", "1.2.3 shop"),
        ("import { all, version } from './pass.js'; console.log(all.version === version);", "true"),
        ("import * as star from './star.js'; console.log(star.version);", "1.2.3"),
        ("import shop from './shop.json'; import('./shop.json').then((m) => console.log(m.default === shop, shop.version));", "true 1.2.3"),
        ("import list from './list.json'; import text from './text.json'; console.log(list.length, text.length);", "3 4"),
        ("import proto from './proto.json'; console.log(proto.own, Object.keys(proto).length);", "2 2"),
        ("import twice from './twice.json'; console.log(twice.a);", "2"),
        ("import n from './numbers.json'; console.log(n.big, Object.is(n.zero, -0), n.long, n.half.charCodeAt(0));", "Infinity true 12345678901234567000 55357"),
        ("import n from './numbers.json'; console.log(n.long);", "12345678901234567000"),
    ] {
        for args in [&[][..], &["--minify"], &["--no-treeshake"]] {
            assert_eq!(run(&dir, main, args).0, expected, "{main} {args:?}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn write(dir: &Path, name: &str, text: &str, tick: u64) {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + tick)).unwrap();
}

fn build(dir: &Path, cache: Option<Arc<ModuleCache>>) -> String {
    let keep = cache.is_some();
    let graph = rathkit_pack::graph::build(dir, &["main.js".to_string()], &GraphOptions { cache: cache.clone(), json_names: true, ..GraphOptions::default() });
    assert!(!graph.has_errors(), "{:?}", graph.diagnostics.iter().map(|d| d.message.clone()).collect::<Vec<_>>());
    let linked = link::link(&graph);
    let shaken = shake::shake(&graph, &linked);
    let output = bundle::bundle(&graph, &linked, &shaken, &Options { keep_scans: keep, ..Options::default() }).unwrap_or_else(|d| panic!("{:?}", d.iter().map(|d| d.message.clone()).collect::<Vec<_>>()));
    if let Some(cache) = cache {
        cache.store(graph);
    }
    output.into_code()
}

#[test]
fn a_rebuild_asks_anew_what_is_wanted_of_a_json_file() {
    let dir = scratch("rebuild");
    write(&dir, "shop.json", SHOP, 1);
    write(&dir, "main.js", "import { a } from './a.js';\nimport { b } from './b.js';\nconsole.log(a, b);\n", 1);
    write(&dir, "a.js", "import shop from './shop.json';\nexport const a = shop.version;\n", 1);
    write(&dir, "b.js", "export const b = 1;\n", 1);
    let named = rathkit_pack::graph::build(&dir, &["main.js".to_string()], &GraphOptions::default()).modules[0].path.clone();
    let cache = Arc::new(ModuleCache::default());
    cache.reuse_resolutions(true);
    cache.changes_are_known(None);
    let first = build(&dir, Some(cache.clone()));
    assert!(first.contains("1.2.3") && !first.contains("odd-key"), "{first}");
    let steps: [(&str, String, bool, bool); 9] = [
        ("b.js", "export const b = 2;\n".into(), true, false),
        ("a.js", "import shop from './shop.json';\nexport const a = shop.version + shop.name;\n".into(), false, false),
        ("a.js", "import shop from './shop.json';\nexport const a = Object.keys(shop);\n".into(), false, true),
        ("b.js", "export const b = 3;\n".into(), true, true),
        ("a.js", "import { version } from './shop.json';\nexport const a = version;\n".into(), false, false),
        ("shop.json", SHOP.replace("1.2.3", "1.2.4"), false, false),
        ("a.js", "import shop from './shop.json';\nexport const a = shop.missing;\n".into(), false, true),
        ("a.js", "const shop = require('./shop.json');\nexport const a = shop.version;\n".into(), false, true),
        ("a.js", "import shop from './shop.json';\nexport const a = shop.version;\n".into(), false, false),
    ];
    for (tick, (file, text, patched, whole)) in steps.into_iter().enumerate() {
        write(&dir, file, &text, tick as u64 + 2);
        cache.changes_are_known(Some(HashSet::from([named.with_file_name(file)])));
        let before = PATCHED_BUILDS.load(Ordering::Relaxed);
        let warm = build(&dir, Some(cache.clone()));
        cache.changes_are_known(None);
        assert_eq!(PATCHED_BUILDS.load(Ordering::Relaxed) - before, usize::from(patched), "step {tick}");
        assert_eq!(warm, build(&dir, None), "step {tick}: a rebuild differs from a build from nothing");
        assert_eq!(warm.contains("odd-key"), whole, "step {tick}: {warm}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
