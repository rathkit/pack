//! A scan kept from the last build stands while what the module can read of the modules it reaches is the same, and not while it is not:
//! each kind of edit to a module deep in a chain is followed by a rebuild that must equal a build from nothing, in both a plain build
//! and a minified one. Its own test file, so that the counts of reused scans are this test's alone.

use rathkit_pack::bundle::{self, Options};
use rathkit_pack::graph::{GraphOptions, ModuleCache};
use rathkit_pack::{link, minify, shake};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

fn write(dir: &Path, name: &str, text: &str, tick: u64) {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + tick)).unwrap();
}

fn build(dir: &Path, cache: Option<Arc<ModuleCache>>, minified: bool) -> String {
    let keep = cache.is_some();
    let graph = rathkit_pack::graph::build(dir, &["main.js".to_string()], &GraphOptions { cache: cache.clone(), ..GraphOptions::default() });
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

const MAIN: &str = "import { a } from './a.js';\nimport * as ns from './ns.js';\nimport { E } from './e.ts';\nimport d from './d.js';\nimport { k } from './k.js';\nimport { m } from './mid.js';\nconsole.log(a, ns.x, ns.y, E.A, E.B, d, k, m);\n";

fn files(dir: &Path, tick: u64) {
    write(dir, "main.js", MAIN, tick);
    write(dir, "a.js", "import { b } from './b.js';\nexport const a = b + 1;\n", tick);
    write(dir, "b.js", "import { c } from './c.js';\nexport const b = c + 1;\n", tick);
    write(dir, "c.js", "export const c = 1;\nexport function f(x) { return x + 1; }\n", tick);
    write(dir, "ns.js", "export const x = 10;\nexport const y = 20;\n", tick);
    write(dir, "e.ts", "export enum E { A = 1, B = 2 }\n", tick);
    write(dir, "d.js", "export default 7;\n", tick);
    write(dir, "d2.js", "export default 8;\n", tick);
    write(dir, "k.js", "export const k = 3;\n", tick);
    write(dir, "mid.js", "export { m } from './deep.js';\n", tick);
    write(dir, "deep.js", "export const m = 4;\n", tick);
}

fn sweep(minified: bool) {
    let dir = std::env::temp_dir().join(format!("rkp-rebuild-interface-{}-{minified}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    files(&dir, 1);
    let cache = Arc::new(ModuleCache::default());
    let mut tick = 1;
    let mut check = |step: &str, edit: &dyn Fn(&Path, u64)| {
        tick += 1;
        edit(&dir, tick);
        let before = bundle::REUSED_SCANS.load(Ordering::Relaxed);
        let warm = build(&dir, Some(cache.clone()), minified);
        let _reused = bundle::REUSED_SCANS.load(Ordering::Relaxed) - before;
        assert_eq!(warm, build(&dir, None, minified), "{step} (minified: {minified}): a rebuild differs from a build from nothing");
    };
    check("first build", &|_, _| {});
    check("nothing changed", &|_, _| {});
    check("a body changed", &|d, t| write(d, "c.js", "export const c = 2;\nexport function f(x) { return x + 2; }\n", t));
    check("a statement before an export", &|d, t| write(d, "c.js", "const z = 0;\nglobalThis.q = z;\nexport const c = 2;\nexport function f(x) { return x + 2; }\n", t));
    check("a statement after an export", &|d, t| write(d, "c.js", "const z = 0;\nglobalThis.q = z;\nexport const c = 2;\nexport function f(x) { return x + 2; }\nlet w = 5;\nglobalThis.w = w;\n", t));
    check("an export added", &|d, t| write(d, "ns.js", "export const x = 10;\nexport const y = 20;\nexport const z = 30;\n", t));
    check("an export removed", &|d, t| write(d, "ns.js", "export const x = 10;\nexport const y = 20;\n", t));
    check("an export renamed", &|d, t| write(d, "ns.js", "export const x = 10;\nexport const yy = 20;\n", t));
    check("an export renamed back, a value changed", &|d, t| write(d, "ns.js", "export const x = 11;\nexport const y = 21;\n", t));
    check("an enum member changed", &|d, t| write(d, "e.ts", "export enum E { A = 5, B = 2 }\n", t));
    check("an enum member added before", &|d, t| write(d, "e.ts", "export enum E { Z = 0, A = 5, B = 2 }\n", t));
    check("a default turned into a re-export", &|d, t| write(d, "d.js", "export { default } from './d2.js';\n", t));
    check("the re-export changed", &|d, t| write(d, "d2.js", "export default 9;\n", t));
    check("a re-export turned into a local default", &|d, t| write(d, "d.js", "export default 1;\n", t));
    check("a module turned from ES to CommonJS", &|d, t| write(d, "k.js", "exports.k = 5;\n", t));
    check("the CommonJS module changed", &|d, t| write(d, "k.js", "exports.k = 6;\n", t));
    check("a module turned from CommonJS to ES", &|d, t| write(d, "k.js", "export const k = 3;\n", t));
    check("a star re-export added", &|d, t| write(d, "mid.js", "export * from './deep.js';\n", t));
    check("a deep module gained an export the star takes", &|d, t| write(d, "deep.js", "export const m = 4;\nexport const n = 5;\n", t));
    check("an import added to a deep module", &|d, t| write(d, "deep.js", "import { c } from './c.js';\nexport const m = 4 + c;\nexport const n = 5;\n", t));
    check("a function the importer calls changed", &|d, t| write(d, "c.js", "const z = 0;\nglobalThis.q = z;\nexport const c = 2;\nexport function f(x, y = 3) { return x + y; }\n", t));
    check("the entry imports something else", &|d, t| write(d, "main.js", &MAIN.replace("E.A, E.B", "E.A"), t));
    // The text of a module is kept with its scan: it is written anew when a name in it is given otherwise, though nothing it reaches changed.
    let texts = bundle::REUSED_TEXTS.load(Ordering::Relaxed);
    check("the entry declares a name two other modules use", &|d, t| write(d, "main.js", &format!("{MAIN}const c = 100, b = 200;\nconsole.log(c, b);\n"), t));
    check("a body changed under the new names", &|d, t| write(d, "e.ts", "export enum E { A = 6, B = 2 }\n", t));
    check("the entry reads a global of such a name", &|d, t| write(d, "main.js", &format!("{MAIN}console.log(typeof a2, typeof c);\n"), t));
    check("an inner scope of an importer has the name", &|d, t| write(d, "b.js", "import { c } from './c.js';\nexport const b = c + 1;\nglobalThis.g = (c2) => c2 + c;\n", t));
    check("the entry declares the name of an enum", &|d, t| write(d, "main.js", &format!("{}console.log(e.A);\nconst E = 1;\nconsole.log(E);\n", MAIN.replace("import { E }", "import { E as e }").replace("E.A, E.B", "e.B, Object.keys(e)")), t));
    check("the entry gives the names back", &|d, t| write(d, "main.js", MAIN, t));
    check("nothing changed at the end", &|_, _| {});
    assert!(bundle::REUSED_TEXTS.load(Ordering::Relaxed) > texts, "no text of a module was reused");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn every_kind_of_edit_deep_in_a_chain_gives_the_build_from_nothing() {
    sweep(false);
    sweep(true);
}
