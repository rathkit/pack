//! A module keeps what tree shaking made of it between rebuilds while everything it read is unchanged (the large one here is the one that reads others). Its own test file,
//! so that the count of reused modules is this test's alone.

use rathkit_pack::bundle::{self, Options};
use rathkit_pack::graph::{GraphOptions, ModuleCache};
use rathkit_pack::{link, shake};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

fn write(dir: &Path, name: &str, text: &str, tick: u64) {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + tick)).unwrap();
}

fn build(dir: &Path, cache: Option<Arc<ModuleCache>>) -> String {
    let keep = cache.is_some();
    let graph = rathkit_pack::graph::build(dir, &["main.js".to_string()], &GraphOptions { cache: cache.clone(), ..GraphOptions::default() });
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
fn a_large_module_is_split_into_parts_again_only_when_something_it_reads_changed() {
    let dir = std::env::temp_dir().join(format!("rkp-rebuild-parts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let body: String = (0..2000).map(|i| format!("export function f{i}(a) {{ return a + {i}; }}\n")).collect();
    assert!(body.len() > 64 * 1024);
    // Whether each of these statements stays depends on another module: a call of an imported function, arithmetic on an imported
    // constant, and a branch on a property of an object that stays frozen only while nothing writes it.
    let head = "import { make, size, config } from './mid.js';\nconst unused = make(1);\nconst twice = size * 2;\nconst late = config.debug ? globalThis.trace() : 0;\n";
    write(&dir, "big.js", &format!("{head}{body}"), 1);
    write(&dir, "mid.js", "export * from './deep.js';\n", 1);
    let deep = "export function make(a) { return { a }; }\nexport const size = 3;\nexport const config = { debug: false };\n";
    write(&dir, "deep.js", deep, 1);
    write(&dir, "other.js", "export function make(a) { globalThis.made = a; return a; }\nexport const size = { valueOf() { return 1; } };\n", 1);
    write(&dir, "main.js", "import { f1 } from './big.js';\nconsole.log(f1(1));\n", 1);

    let cache = Arc::new(ModuleCache::default());
    let check = |step: &str, reused: usize| {
        let before = shake::REUSED_PARTS.load(Ordering::Relaxed);
        let warm = build(&dir, Some(cache.clone()));
        let again = shake::REUSED_PARTS.load(Ordering::Relaxed) - before;
        assert_eq!(again, reused, "{step}: modules reused");
        assert_eq!(warm, build(&dir, None), "{step}: a rebuild differs from a build from nothing");
        warm
    };
    let first = check("first build", 0);
    assert!(!first.contains("make(1)") && !first.contains("trace"), "{first}");
    check("nothing changed", 4);
    write(&dir, "main.js", "import { f2 } from './big.js';\nconsole.log(f2(1));\n", 2);
    check("the entry changed", 3);

    write(&dir, "deep.js", &deep.replace("return { a };", "globalThis.seen = a; return a;"), 3);
    assert!(check("a function it calls has an effect now", 2).contains("make(1)"));
    write(&dir, "deep.js", deep, 4);
    assert!(!check("and has none again", 2).contains("make(1)"));

    write(&dir, "mid.js", "export { make, size } from './other.js';\nexport { config } from './deep.js';\n", 5);
    assert!(check("the module between points elsewhere", 2).contains("make(1)"));
    write(&dir, "mid.js", "export * from './deep.js';\n", 6);
    check("and back", 2);

    write(&dir, "main.js", "import { f2 } from './big.js';\nimport { config } from './deep.js';\nconfig.debug = true;\nconsole.log(f2(1));\n", 7);
    assert!(check("a module it does not import writes the frozen object", 1).contains("trace"));
    std::fs::remove_dir_all(&dir).ok();
}
