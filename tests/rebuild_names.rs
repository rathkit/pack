//! The names of the last build are taken again while everything they were made from is the same, and not when it is not: each kind of
//! edit that decides a name is followed by a rebuild of the patched graph that must equal a build from nothing. Its own test file, so
//! that the counts of reused names are this test's alone.

use rathkit_pack::bundle::{self, Options};
use rathkit_pack::graph::{GraphOptions, ModuleCache};
use rathkit_pack::{link, minify, shake};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

fn build(dir: &Path, cache: Option<Arc<ModuleCache>>, minified: bool) -> String {
    let keep = cache.is_some();
    let graph = rathkit_pack::graph::build(dir, &["main.js".to_string()], &GraphOptions { cache: cache.clone(), external: vec!["one".to_string(), "two".to_string()], ..GraphOptions::default() });
    assert!(!graph.has_errors(), "{:?}", graph.diagnostics.iter().map(|d| d.message.clone()).collect::<Vec<_>>());
    let linked = link::link(&graph);
    let shaken = shake::shake(&graph, &linked);
    let mut options = Options { keep_scans: keep, ..Options::default() };
    if minified {
        options.minify = minify::Options { whitespace: true, identifiers: true, syntax: true, ..minify::Options::default() };
    }
    minify::keep_pieces(keep);
    let output = bundle::bundle(&graph, &linked, &shaken, &options).unwrap_or_else(|d| panic!("{:?}", d.iter().map(|d| d.message.clone()).collect::<Vec<_>>()));
    if let Some(cache) = cache {
        cache.store(graph);
    }
    output.code
}

/// `a.js` and `b.js` both declare `one` and `two`, so the second of each gets a number.
const A: &str = "const one = globalThis.p;\nconst two = globalThis.q;\nexport function a(x) { const inner = x; return [one, two, inner]; }\n";

/// What each edit makes of `a.js`, and whether the names of the build before it hold.
const EDITS: &[(&str, &str, bool)] = &[
    ("a value changed", "const one = globalThis.p;\nconst two = globalThis.q;\nexport function a(x) { const inner = x; return [one, two, inner, 1]; }\n", true),
    ("two names swapped", "const two = globalThis.p;\nconst one = globalThis.q;\nexport function a(x) { const inner = x; return [one, two, inner, 1]; }\n", false),
    ("a name changed", "const three = globalThis.p;\nconst one = globalThis.q;\nexport function a(x) { const inner = x; return [one, three, inner, 1]; }\n", false),
    ("a global used that another module declares", "const three = globalThis.p;\nconst one = globalThis.q;\nexport function a(x) { const inner = x; return [one, three, inner, typeof four]; }\n", false),
    ("the global used once more", "const three = globalThis.p;\nconst one = globalThis.q;\nexport function a(x) { const inner = x; return [one, three, inner, typeof four, typeof four]; }\n", true),
    ("an inner name that would capture an import", "import { b } from './b.js';\nconst three = globalThis.p;\nconst one = globalThis.q;\nexport function a(x) { const b2 = x; return [one, three, b2, b]; }\n", false),
    ("the inner name is the one of the import's declaration", "import { b as bb } from './b.js';\nconst three = globalThis.p;\nconst one = globalThis.q;\nexport function a(x) { const b = x; return [one, three, b, bb]; }\n", false),
    ("a direct eval", "import { b as bb } from './b.js';\nconst three = globalThis.p;\nconst one = globalThis.q;\nexport function a(x) { const b = x; return [one, three, b, bb, eval('one')]; }\n", false),
    ("the eval gone", "import { b as bb } from './b.js';\nconst three = globalThis.p;\nconst one = globalThis.q;\nexport function a(x) { const b = x; return [one, three, b, bb]; }\n", false),
    ("two packages with a name in common", "import { b as bb } from './b.js';\nimport { join as j1 } from 'one';\nimport { join as j2 } from 'two';\nconst three = globalThis.p;\nconst one = globalThis.q;\nexport function a(x) { const b = x; return [one, three, b, j1, j2, typeof eval]; }\n", false),
    ("the other package first", "import { b as bb } from './b.js';\nimport { join as j1 } from 'one';\nimport { join as j2 } from 'two';\nconst three = globalThis.p;\nconst one = globalThis.q;\nexport function a(x) { const b = x; return [one, three, b, j2, j1, typeof eval]; }\n", false),
    ("an import read that was there unread", "import { b as bb } from './b.js';\nimport { join as j1 } from 'one';\nimport { join as j2 } from 'two';\nconst three = globalThis.p;\nconst one = globalThis.q;\nexport function a(x) { const b = x; return [one, three, b, j2, j1, typeof eval, bb]; }\n", false),
    ("a direct eval where eval was named", "import { b as bb } from './b.js';\nimport { join as j1 } from 'one';\nimport { join as j2 } from 'two';\nconst three = globalThis.p;\nconst one = globalThis.q;\nexport function a(x) { const b = x; return [one, three, b, j2, j1, typeof eval, bb, eval('one')]; }\n", false),
    ("back to the start", A, false),
];

fn sweep(minified: bool) {
    let dir = std::env::temp_dir().join(format!("rkp-rebuild-names-{}-{minified}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // The names are looked at after links are followed.
    let dir = std::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("main.js"), "import { b } from './b.js';\nimport { a } from './a.js';\nconsole.log(a(1), b);\n").unwrap();
    std::fs::write(dir.join("b.js"), "const one = globalThis.r;\nconst two = globalThis.s;\nconst four = globalThis.t;\nexport const b = [one, two, four, () => one];\n").unwrap();
    std::fs::write(dir.join("a.js"), A).unwrap();
    let cache = Arc::new(ModuleCache::default());
    cache.reuse_resolutions(true);
    assert_eq!(build(&dir, Some(cache.clone()), minified), build(&dir, None, minified), "the first build");
    let mut patched = 0;
    for (step, text, holds) in EDITS {
        std::fs::write(dir.join("a.js"), text).unwrap();
        cache.changes_are_known(Some([dir.join("a.js")].into_iter().collect()));
        let (names, graphs) = (bundle::REUSED_NAMES.load(Ordering::Relaxed), rathkit_pack::graph::PATCHED_BUILDS.load(Ordering::Relaxed));
        let warm = build(&dir, Some(cache.clone()), minified);
        let reused = bundle::REUSED_NAMES.load(Ordering::Relaxed) > names;
        patched += rathkit_pack::graph::PATCHED_BUILDS.load(Ordering::Relaxed) - graphs;
        assert_eq!(warm, build(&dir, None, minified), "{step} (minified: {minified}): a rebuild differs from a build from nothing");
        assert_eq!(reused, *holds, "{step} (minified: {minified}): whether the names were taken from the last build");
    }
    // The edits that add or drop the import are for a walk of the graph; the others patch it.
    assert_eq!(patched, EDITS.len() - 3, "minified: {minified}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn names_kept_from_the_last_build_stand_only_while_nothing_they_come_from_changed() {
    sweep(false);
    sweep(true);
}
