//! The clock that files are stamped with stands still for up to 16 ms (on Windows; 4 on Linux). A file that is written, built and written again in
//! that time has the time it had, and the same size when as many letters changed: a rebuild has to see it all the same.

use rathkit_pack::bundle::{self, Options};
use rathkit_pack::graph::{GraphOptions, ModuleCache};
use rathkit_pack::{link, shake};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

fn write(path: &Path, text: &str, time: SystemTime) {
    std::fs::write(path, text).unwrap();
    std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
}

fn build(dir: &Path, cache: &Arc<ModuleCache>) -> String {
    let graph = rathkit_pack::graph::build(dir, &["main.js".to_string()], &GraphOptions { cache: Some(cache.clone()), ..GraphOptions::default() });
    assert!(!graph.has_errors());
    let linked = link::link(&graph);
    let shaken = shake::shake(&graph, &linked);
    let output = bundle::bundle(&graph, &linked, &shaken, &Options { keep_scans: true, ..Options::default() }).unwrap_or_else(|_| panic!("no bundle"));
    cache.store(graph);
    output.into_code()
}

#[test]
fn a_file_written_twice_in_one_tick_of_the_clock_is_read_again() {
    let dir = std::env::temp_dir().join(format!("rkp-same-tick-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // (A tick that lasts as long as the test.)
    let tick = SystemTime::now() + Duration::from_millis(900);
    write(&dir.join("main.js"), "import { a } from './a.js';\nimport { b } from './b.cjs';\nconsole.log(a, b);\n", tick);
    write(&dir.join("a.js"), "export const a = () => 'one';\n", tick);
    write(&dir.join("b.cjs"), "exports.b = 'one';\n", tick);
    let cache = Arc::new(ModuleCache::default());
    assert_eq!(build(&dir, &cache).matches("one").count(), 2);
    for (a, b) in [("two", "one"), ("two", "six"), ("ten", "six")] {
        write(&dir.join("a.js"), &format!("export const a = () => '{a}';\n"), tick);
        write(&dir.join("b.cjs"), &format!("exports.b = '{b}';\n"), tick);
        let code = build(&dir, &cache);
        assert!(code.contains(a) && code.contains(b), "wanted {a} and {b}:\n{code}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
