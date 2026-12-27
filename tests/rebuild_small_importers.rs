//! A small module that imports others keeps its scan between rebuilds while everything it can reach is unchanged. Its own test file,
//! so that the count of reused scans is this test's alone.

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
fn small_importers_keep_their_scans_until_something_they_reach_changes() {
    let dir = std::env::temp_dir().join(format!("rkp-rebuild-small-importers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write(&dir, "main.js", "import { a } from './a.js';\nimport { s } from './side.js';\nconsole.log(a, s);\n", 1);
    write(&dir, "a.js", "import { b } from './b.js';\nexport const a = b + 1;\n", 1);
    write(&dir, "b.js", "import { c } from './c.js';\nexport const b = c + 1;\n", 1);
    write(&dir, "c.js", "export const c = 1;\n", 1);
    write(&dir, "side.js", "import { t } from './t.js';\nexport const s = t + 1;\n", 1);
    write(&dir, "t.js", "export const t = 5;\n", 1);

    let cache = Arc::new(ModuleCache::default());
    let check = |step: &str, at_least: usize, at_most: usize| {
        let before = bundle::REUSED_SCANS.load(Ordering::Relaxed);
        let warm = build(&dir, Some(cache.clone()));
        let again = bundle::REUSED_SCANS.load(Ordering::Relaxed) - before;
        assert_eq!(warm, build(&dir, None), "{step}: a rebuild differs from a build from nothing");
        assert!((at_least..=at_most).contains(&again), "{step}: {again} scans reused, expected {at_least} to {at_most}");
    };
    check("first build", 0, 0);
    check("nothing changed", 6, 6);
    // c is reached by c, b, a and main, but a change inside it that no importer can read (its text, not its imports and exports) is
    // scanned again in c alone.
    write(&dir, "c.js", "export const c = 2;\n", 2);
    check("the module at the end of a chain changed", 5, 5);
    write(&dir, "t.js", "export const t = 6;\n", 3);
    check("the end of the other chain changed", 5, 5);
    write(&dir, "b.js", "import { c } from './c.js';\nexport const b = c + 2;\nexport const extra = 9;\n", 4);
    // b has another export now, which a can read: b, a and main (through a) are scanned again.
    check("a module in the middle changed", 3, 3);
    std::fs::remove_dir_all(&dir).ok();
}
