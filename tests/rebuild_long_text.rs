//! A watching build keeps the text of a long module as it was written. Every rebuild is compared with a build from nothing: after an edit
//! somewhere else, and after one inside the long module.

use rathkit_pack::bundle::{self, Options};
use rathkit_pack::graph::{GraphOptions, ModuleCache};
use rathkit_pack::{link, shake};
use std::path::Path;
use std::sync::Arc;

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

fn long(marker: &str) -> String {
    let mut text = String::new();
    for i in 0..6000 {
        text.push_str(&format!("// function {i}\nexports.f{i} = function (a) {{\n    return a +\n        {i};\n}};\n"));
    }
    text.push_str(&format!("exports.marker = '{marker}';\n"));
    assert!(text.len() > 300 * 1024);
    text
}

#[test]
fn the_kept_text_of_a_long_module_is_that_of_its_file() {
    let dir = std::env::temp_dir().join(format!("rkp-long-text-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write(&dir, "main.js", "import lib from './lib.cjs';\nconsole.log(lib.f1(1), lib.marker);\n", 1);
    write(&dir, "lib.cjs", &long("first"), 1);
    let cache = Arc::new(ModuleCache::default());
    assert_eq!(build(&dir, Some(cache.clone())), build(&dir, None));

    write(&dir, "main.js", "import lib from './lib.cjs';\nconsole.log(lib.f2(2), lib.marker);\n", 2);
    let warm = build(&dir, Some(cache.clone()));
    assert_eq!(warm, build(&dir, None));
    assert!(warm.contains("'first'"));

    write(&dir, "lib.cjs", &long("second"), 3);
    let warm = build(&dir, Some(cache.clone()));
    assert_eq!(warm, build(&dir, None));
    assert!(warm.contains("'second'") && !warm.contains("'first'"));
    std::fs::remove_dir_all(&dir).unwrap();
}
