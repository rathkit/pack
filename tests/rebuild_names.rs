//! The names of the last build, its links and what tree shaking kept are taken again while everything they were made from is the same, and not when it is not: each kind of
//! edit that decides a name is followed by a rebuild of the patched graph that must equal a build from nothing. Its own test file, so
//! that the counts of what was reused are this test's alone.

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
    output.into_code()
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
    // The names are looked at after links are followed, and written as the graph writes them (on Windows without `\\?\`).
    let dir = rathkit_pack::resolve::without_verbatim_prefix(&std::fs::canonicalize(&dir).unwrap());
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

/// What each edit makes of `a.js`, which `main.js` takes `a`, a default and a re-export of `c.js` from, and whether links of the build before hold.
const LINK_EDITS: &[(&str, &str, bool)] = &[
    ("a value changed", "import { c, d } from './c.js';\nexport { c as e } from './c.js';\nconst one = [c, 1], two = [d, 2];\nexport { one as a };\nexport default one.concat(3);\n", true),
    ("another declaration exported", "import { c, d } from './c.js';\nexport { c as e } from './c.js';\nconst one = [c, 1], two = [d, 2];\nexport { two as a };\nexport default one.concat(3);\n", false),
    ("another export passed on", "import { c, d } from './c.js';\nexport { d as e } from './c.js';\nconst one = [c, 1], two = [d, 2];\nexport { two as a };\nexport default one.concat(3);\n", false),
    ("another name imported", "import { d as c, d } from './c.js';\nexport { d as e } from './c.js';\nconst one = [c, 1], two = [d, 2];\nexport { two as a };\nexport default one.concat(3);\n", false),
    ("a statement before the default export", "import { d as c, d } from './c.js';\nexport { d as e } from './c.js';\nconst one = [c, 1], two = [d, 2];\nglobalThis.z = [one, two];\nexport { two as a };\nexport default one.concat(3);\n", false),
    ("a function's body", "import { d as c, d } from './c.js';\nexport { d as e } from './c.js';\nconst one = [c, 1], two = [d, 2];\nglobalThis.z = [one, two];\nexport { two as a };\nexport default one.concat(4);\n", true),
    ("a re-export by star at the end", "import { d as c, d } from './c.js';\nexport { d as e } from './c.js';\nconst one = [c, 1], two = [d, 2];\nglobalThis.z = [one, two];\nexport { two as a };\nexport default one.concat(4);\nexport * from './c.js';\n", false),
    ("one more export after it", "import { d as c, d } from './c.js';\nexport { d as e } from './c.js';\nconst one = [c, 1], two = [d, 2];\nglobalThis.z = [one, two];\nexport { two as a };\nexport default one.concat(4);\nexport * from './c.js';\nexport { one as f };\n", false),
    ("that export under another name", "import { d as c, d } from './c.js';\nexport { d as e } from './c.js';\nconst one = [c, 1], two = [d, 2];\nglobalThis.z = [one, two];\nexport { two as a };\nexport default one.concat(4);\nexport * from './c.js';\nexport { one as g };\n", false),
    ("the star gone", "import { d as c, d } from './c.js';\nexport { d as e } from './c.js';\nconst one = [c, 1], two = [d, 2];\nglobalThis.z = [one, two];\nexport { two as a };\nexport default one.concat(4);\nexport { one as g };\n", false),
];

fn sweep_links(minified: bool) {
    let dir = std::env::temp_dir().join(format!("rkp-rebuild-links-{}-{minified}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = rathkit_pack::resolve::without_verbatim_prefix(&std::fs::canonicalize(&dir).unwrap());
    std::fs::write(dir.join("main.js"), "import z, { a, e } from './a.js';\nimport * as ns from './a.js';\nconsole.log(a, e, z, ns.f);\n").unwrap();
    std::fs::write(dir.join("c.js"), "export const c = globalThis.c1;\nexport const d = globalThis.d1;\nexport const f = globalThis.f1;\n").unwrap();
    std::fs::write(dir.join("a.js"), LINK_EDITS[0].1.replace("[c, 1]", "[c, 0]")).unwrap();
    let cache = Arc::new(ModuleCache::default());
    cache.reuse_resolutions(true);
    assert_eq!(build(&dir, Some(cache.clone()), minified), build(&dir, None, minified), "the first build");
    for (step, text, holds) in LINK_EDITS {
        std::fs::write(dir.join("a.js"), text).unwrap();
        cache.changes_are_known(Some([dir.join("a.js")].into_iter().collect()));
        let (links, graphs) = (link::REUSED_LINKS.load(Ordering::Relaxed), rathkit_pack::graph::PATCHED_BUILDS.load(Ordering::Relaxed));
        let warm = build(&dir, Some(cache.clone()), minified);
        let reused = link::REUSED_LINKS.load(Ordering::Relaxed) > links;
        assert!(rathkit_pack::graph::PATCHED_BUILDS.load(Ordering::Relaxed) > graphs, "{step}: the graph was walked again");
        assert_eq!(warm, build(&dir, None, minified), "{step} (minified: {minified}): a rebuild differs from a build from nothing");
        assert_eq!(reused, *holds, "{step} (minified: {minified}): whether the links were taken from the last build");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// What each edit makes of `a.js`, and whether what stays of the program is what stayed in the build before. `c.js` has four functions that
/// only `a.js` uses.
const SHAKE_EDITS: &[(&str, &str, bool)] = &[
    ("a value changed", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nexport function a(x) { return p(x) + 1; }\nexport function unread() { return q(); }\n", true),
    ("a longer body", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nexport function a(x) { if (x) { x += 2; } return p(x) + 1 + x; }\nexport function unread() { return q(); }\n", true),
    ("a body that calls another import", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nexport function a(x) { return r(x) + 1; }\nexport function unread() { return q(); }\n", false),
    ("the one that nothing reads changed", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nexport function a(x) { return r(x) + 1; }\nexport function unread() { return s(); }\n", false),
    ("a function of its own called", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nexport function a(x) { return r(x) + own(); }\nexport function unread() { return s(); }\n", false),
    ("a call that has an effect", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nexport function a(x) { return r(x) + own(); }\nexport function unread() { return s(); }\nglobalThis.z = other();\n", false),
    ("the effect gone, the statement there", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nexport function a(x) { return r(x) + own(); }\nexport function unread() { return s(); }\n(() => other());\n", false),
    ("a direct eval", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nexport function a(x) { return r(x) + own() + eval('1'); }\nexport function unread() { return s(); }\n(() => other());\n", false),
    ("a write inside a function", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nexport function a(x) { other.k = r; return own(); }\nexport function unread() { return other.k; }\n", false),
    ("another value written there", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nexport function a(x) { x++; other.k = r; return own() + x; }\nexport function unread() { return other.k; }\n", true),
    ("another function written there", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nexport function a(x) { x++; other.k = p; return own() + x; }\nexport function unread() { return other.k; }\n", false),
    ("a second declaration of a variable that nothing reads", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nvar u = 1;\nvar v = 2;\nvar v = 3;\nexport function a(x) { return own() + u; }\nexport function unread() { return q(); }\n", false),
    ("of the one that is read instead", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nvar u = 1;\nvar v = 2;\nvar u = 3;\nexport function a(x) { return own() + u; }\nexport function unread() { return q(); }\n", false),
    ("a property of a function that stays", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nvar u = 1;\nvar v = 2;\nexport function a(x) { return own() + u; }\nexport function unread() { return q(); }\nown.k = 1;\n", false),
    ("of one that goes instead", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nvar u = 1;\nvar v = 2;\nexport function a(x) { return own() + u; }\nexport function unread() { return q(); }\nother.k = 1;\n", false),
    ("eval named in a statement with an effect", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nvar u = 1;\nvar v = 2;\nexport function a(x) { return own() + u; }\nexport function unread() { return q(); }\nglobalThis.y = [typeof eval];\n", false),
    ("called there", "import { p, q, r, s } from './c.js';\nfunction own() { return 1; }\nfunction other() { return 2; }\nvar u = 1;\nvar v = 2;\nexport function a(x) { return own() + u; }\nexport function unread() { return q(); }\nglobalThis.y = [eval('1')];\n", false),
];

fn sweep_shake(minified: bool) {
    let dir = std::env::temp_dir().join(format!("rkp-rebuild-shake-{}-{minified}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = rathkit_pack::resolve::without_verbatim_prefix(&std::fs::canonicalize(&dir).unwrap());
    std::fs::write(dir.join("main.js"), "import { a } from './a.js';\nconsole.log(a(globalThis.n));\n").unwrap();
    std::fs::write(dir.join("c.js"), "export function p(x) { return [x, 'p']; }\nexport function q(x) { return [x, 'q']; }\nexport function r(x) { return [x, 'r']; }\nexport function s(x) { return [x, 's']; }\n").unwrap();
    std::fs::write(dir.join("a.js"), SHAKE_EDITS[0].1.replace("p(x) + 1", "p(x) + 0")).unwrap();
    let cache = Arc::new(ModuleCache::default());
    cache.reuse_resolutions(true);
    assert_eq!(build(&dir, Some(cache.clone()), minified), build(&dir, None, minified), "the first build");
    for (step, text, holds) in SHAKE_EDITS {
        std::fs::write(dir.join("a.js"), text).unwrap();
        cache.changes_are_known(Some([dir.join("a.js")].into_iter().collect()));
        let (answers, graphs) = (shake::REUSED_ANSWERS.load(Ordering::Relaxed), rathkit_pack::graph::PATCHED_BUILDS.load(Ordering::Relaxed));
        let warm = build(&dir, Some(cache.clone()), minified);
        let reused = shake::REUSED_ANSWERS.load(Ordering::Relaxed) > answers;
        assert!(rathkit_pack::graph::PATCHED_BUILDS.load(Ordering::Relaxed) > graphs, "{step}: the graph was walked again");
        assert_eq!(warm, build(&dir, None, minified), "{step} (minified: {minified}): a rebuild differs from a build from nothing");
        assert_eq!(reused, *holds, "{step} (minified: {minified}): whether what stays was taken from the last build");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn names_kept_from_the_last_build_stand_only_while_nothing_they_come_from_changed() {
    sweep(false);
    sweep(true);
    // In the same test, as the counts are the program's.
    sweep_links(false);
    sweep_links(true);
    sweep_shake(false);
    sweep_shake(true);
}
