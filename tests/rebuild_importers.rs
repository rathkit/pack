//! A large module that imports others keeps its scan between rebuilds while everything it can reach is unchanged. Its own test
//! file, so that the count of reused scans is this test's alone.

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
fn a_large_module_with_imports_is_scanned_again_only_when_something_it_reaches_changed() {
    let dir = std::env::temp_dir().join(format!("rkp-rebuild-importers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let body: String = (0..2000).map(|i| format!("globalThis.k{i} = x + y.z + {i};\n")).collect();
    assert!(body.len() > 64 * 1024);
    write(&dir, "big.js", &format!("import {{ x }} from './mid.js';\nimport y from './dep.js';\n{body}"), 1);
    write(&dir, "mid.js", "export * from './deep.js';\n", 1);
    write(&dir, "deep.js", "export const x = 1;\n", 1);
    write(&dir, "other.js", "export default 5;\nexport const q = 2;\n", 1);
    write(&dir, "dep.js", "exports.z = 3;\n", 1);
    write(&dir, "main.js", "import './big.js';\n", 1);

    let cache = Arc::new(ModuleCache::default());
    let check = |step: &str, reused: bool| {
        let before = bundle::REUSED_SCANS.load(Ordering::Relaxed);
        let warm = build(&dir, Some(cache.clone()));
        let again = bundle::REUSED_SCANS.load(Ordering::Relaxed) - before;
        assert_eq!(warm, build(&dir, None), "{step}: a rebuild differs from a build from nothing");
        if reused {
            // The large module, besides whatever imports nothing and did not change.
            assert!(again >= 1, "{step}: no scan was reused");
        }
    };
    check("first build", false);
    check("nothing changed", true);
    write(&dir, "main.js", "import './big.js';\nconsole.log(1);\n", 2);
    check("the entry changed", true);
    write(&dir, "deep.js", "export { q as x } from './other.js';\n", 3);
    check("a module two steps away exports something else", false);
    write(&dir, "mid.js", "export { default as x } from './other.js';\n", 4);
    check("the module between points elsewhere", false);
    write(&dir, "dep.js", "export default { z: 4 };\n", 5);
    check("an import turned from CommonJS into an ES module", false);
    write(&dir, "other.js", "export default 9;\nexport const q = 8;\n", 6);
    check("the module at the end of the chain changed", false);
    std::fs::remove_dir_all(&dir).ok();
}
