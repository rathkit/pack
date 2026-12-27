//! A rebuild for files that changed without changing any import patches the last graph instead of walking it again. Its own test file,
//! so that the count of patched builds is this test's alone. Every build is compared with one from nothing.

use rathkit_pack::bundle::{self, Options};
use rathkit_pack::graph::{GraphOptions, ModuleCache, PATCHED_BUILDS};
use rathkit_pack::{link, shake};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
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
fn a_rebuild_patches_the_last_graph_only_when_no_import_changed() {
    let dir = std::env::temp_dir().join(format!("rkp-rebuild-patch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write(&dir, "main.js", "import { a } from './a.js';\nimport b from './b.js';\nconsole.log(a, b, require('./c.cjs').c, import('./d.js'));\n", 1);
    write(&dir, "a.js", "export const a = 1;\nexport const unused = 5;\n", 1);
    write(&dir, "b.js", "export default function () { return 2; }\n", 1);
    write(&dir, "c.cjs", "exports.c = 3;\n", 1);
    write(&dir, "d.js", "export const d = 4;\n", 1);
    write(&dir, "e.js", "export const e = 6;\n", 1);

    // The files as a build names them, which is how the watcher names what it heard of.
    let named: std::collections::HashMap<String, PathBuf> = rathkit_pack::graph::build(&dir, &["main.js".to_string()], &GraphOptions::default()).modules.iter().map(|m| (m.path.file_name().unwrap().to_string_lossy().into_owned(), m.path.clone())).collect();
    let cache = Arc::new(ModuleCache::default());
    cache.reuse_resolutions(true);
    let mut tick = 1;
    // Each step changes `files` (and says so, as the watcher does); `patched` is whether the build was a patch.
    let mut step = |name: &str, files: &[(&str, &str)], patched: bool| {
        tick += 1;
        for (file, text) in files {
            write(&dir, file, text, tick);
        }
        let set: HashSet<PathBuf> = files.iter().map(|(f, _)| named["main.js"].with_file_name(f)).collect();
        cache.changes_are_known(Some(set));
        let before = PATCHED_BUILDS.load(Ordering::Relaxed);
        let warm = build(&dir, Some(cache.clone()));
        cache.changes_are_known(None);
        let after = PATCHED_BUILDS.load(Ordering::Relaxed) - before;
        assert_eq!(after, usize::from(patched), "{name}: patched builds");
        assert_eq!(warm, build(&dir, None), "{name}: a rebuild differs from a build from nothing");
    };
    cache.changes_are_known(None);
    let first = build(&dir, Some(cache.clone()));
    assert_eq!(first, build(&dir, None));

    step("a body changed", &[("a.js", "export const a = 11;\nexport const unused = 5;\n")], true);
    step("again", &[("a.js", "export const a = 12;\nexport const unused = 5;\n")], true);
    step("an export was added and used by nothing", &[("a.js", "export const a = 12;\nexport const unused = 5;\nexport const more = 7;\n")], true);
    step("a default export changed", &[("b.js", "export default function () { return 3; }\n")], true);
    step("a CommonJS module changed", &[("c.cjs", "exports.c = 30;\n")], true);
    step("the entry changed", &[("main.js", "import { a } from './a.js';\nimport b from './b.js';\nconsole.log(a, b, require('./c.cjs').c, import('./d.js'), 1);\n")], true);
    step("two files changed", &[("a.js", "export const a = 13;\nexport const unused = 5;\n"), ("d.js", "export const d = 40;\n")], true);
    step("an import was added", &[("a.js", "import { e } from './e.js';\nexport const a = e;\nexport const unused = 5;\n")], false);
    step("patched again after a walk", &[("e.js", "export const e = 61;\n")], true);
    step("an import was removed", &[("a.js", "export const a = 1;\nexport const unused = 5;\n")], false);
    step("an import points elsewhere", &[("main.js", "import { a } from './a.js';\nimport b from './b.js';\nconsole.log(a, b, require('./c.cjs').c, import('./e.js'), 1);\n")], false);
    step("a changed import specifier of the same file", &[("main.js", "import { a } from './a';\nimport b from './b.js';\nconsole.log(a, b, require('./c.cjs').c, import('./e.js'), 1);\n")], true);
    // A file that no module of the graph is changes where an import may be found: the walk, with imports looked up again.
    cache.forget_resolutions();
    write(&dir, "a.ts", "export const a = 100;\n", 99);
    cache.changes_are_known(Some(HashSet::from([named["a.js"].with_file_name("a.ts")])));
    let before = PATCHED_BUILDS.load(Ordering::Relaxed);
    let warm = build(&dir, Some(cache.clone()));
    cache.changes_are_known(None);
    assert_eq!(PATCHED_BUILDS.load(Ordering::Relaxed), before, "a file made beside an import is not a patch");
    assert_eq!(warm, build(&dir, None), "a file made beside an import");
    std::fs::remove_dir_all(&dir).ok();
}
