//! The constant-parameter analysis keeps what it found in each module between rebuilds, and a rebuild still says what a build from nothing
//! says. Its own test file, so that the count of reused modules is this test's alone.

use rathkit_pack::bundle::{self, Options};
use rathkit_pack::minify;
use rathkit_pack::graph::{GraphOptions, ModuleCache};
use rathkit_pack::{link, paramconst, shake};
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
    let options = Options { keep_scans: keep, minify: minify::Options { whitespace: true, identifiers: true, syntax: true, ..Default::default() }, ..Options::default() };
    let output = bundle::bundle(&graph, &linked, &shaken, &options).unwrap_or_else(|d| panic!("{:?}", d.iter().map(|d| d.message.clone()).collect::<Vec<_>>()));
    if let Some(cache) = cache {
        cache.store(graph);
    }
    output.into_code()
}

#[test]
fn a_rebuild_reads_again_only_the_modules_that_changed_and_says_what_a_build_from_nothing_says() {
    let dir = std::env::temp_dir().join(format!("rkp-rebuild-params-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let lib = "export function pick(a, options) { return options?.mode || a; }\nexport function name(x, flag) { return flag ? 'yes' + x : 'no' + x; }\n";
    write(&dir, "lib.js", lib, 1);
    write(&dir, "other.js", "import { pick } from './lib.js';\nexport function other(v) { return pick(v); }\n", 1);
    write(&dir, "main.js", "import { pick, name } from './lib.js';\nimport { other } from './other.js';\nconsole.log(pick(1), name('a', false), other(2));\n", 1);

    let cache = Arc::new(ModuleCache::default());
    let check = |step: &str, reused: bool| {
        let before = paramconst::REUSED_FACTS.load(Ordering::Relaxed);
        let warm = build(&dir, Some(cache.clone()));
        let again = paramconst::REUSED_FACTS.load(Ordering::Relaxed) - before;
        assert_eq!(again > 0, reused, "{step}: parts reused: {again}");
        assert_eq!(warm, build(&dir, None), "{step}: a rebuild differs from a build from nothing");
        warm
    };
    // Nobody passes `options` and `flag` is `false` at the only call that gives one: both are written as the value they have.
    let first = check("first build", false);
    assert!(!first.contains("mode"), "{first}");
    check("nothing changed", true);

    // A caller in another module now passes the options: what `lib.js` says is the same text, but what it is told is not.
    write(&dir, "other.js", "import { pick } from './lib.js';\nexport function other(v) { return pick(v, { mode: v }); }\n", 2);
    assert!(check("a caller passes the options", true).contains("mode"));
    write(&dir, "other.js", "import { pick } from './lib.js';\nexport function other(v) { return pick(v); }\n", 3);
    assert!(!check("and stops", true).contains("mode"));

    // A reference that is not a call makes a function something that may be called with anything.
    write(&dir, "other.js", "import { pick, name } from './lib.js';\nexport function other(v) { return [pick(v), name].length; }\n", 4);
    check("a function is used as a value", true);
    write(&dir, "other.js", "import { pick } from './lib.js';\nexport function other(v) { return pick(v); }\n", 5);
    check("and is not", true);

    // The module that declares the function changes.
    write(&dir, "lib.js", &lib.replace("options?.mode || a", "options?.mode || options?.other || a"), 6);
    check("the function itself changed", true);
    // It stops being a candidate (no parameter is a plain name), and with it the calls in the modules that did not change are not sites.
    write(&dir, "lib.js", &lib.replace("pick(a, options)", "pick(...all)").replace("options?.mode || a", "all[1]?.mode || all[0]"), 7);
    check("the function is no longer a candidate", true);
    write(&dir, "lib.js", lib, 8);
    assert!(!check("and is again", true).contains("mode"));
    std::fs::remove_dir_all(&dir).ok();
}
