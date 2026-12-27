//! A function that only another piece calls is moved there (`minify/relocate.rs`). When a rebuild changes who calls it (a second call appears in
//! another piece, or the call goes away), what the rebuild keeps (the scan of each piece) must give the output a build from nothing gives.

use rathkit_pack::bundle::{self, Options};
use rathkit_pack::graph::{GraphOptions, ModuleCache};
use rathkit_pack::{link, minify, shake};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rkp-rebuild-relocate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(dir: &Path, name: &str, text: &str, tick: u64) {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + tick)).unwrap();
}

fn build(dir: &Path, cache: Option<Arc<ModuleCache>>, keep: bool) -> String {
    let graph_options = GraphOptions { cache, threads: 2, ..GraphOptions::default() };
    let cache = graph_options.cache.clone();
    let graph = rathkit_pack::graph::build(dir, &["main.js".to_string()], &graph_options);
    assert!(!graph.has_errors());
    let linked = link::link(&graph);
    let shaken = shake::shake(&graph, &linked);
    let mut options = Options { format: bundle::Format::Esm, keep_scans: keep, ..Options::default() };
    options.minify = minify::Options { whitespace: true, identifiers: true, syntax: true, ..minify::Options::default() };
    minify::keep_pieces(keep);
    let code = bundle::bundle(&graph, &linked, &shaken, &options).unwrap().into_code();
    if let Some(cache) = cache {
        cache.store(graph);
    }
    code
}

#[test]
fn a_rebuild_that_changes_who_calls_a_function_writes_what_a_build_from_nothing_writes() {
    unsafe {
        std::env::set_var("RATHKIT_FRAGMENT_BYTES", "400");
    }
    minify::keep_pieces(true);
    let dir = scratch();
    let cache = Arc::new(ModuleCache::default());
    let lib: String = (0..30).map(|i| format!("export function pad{i}(x) {{ return x * {i} + 1; }}\n")).collect::<String>() + "export function helper(a, b) { return a * 2 + b * 3 + a % 7; }\n";
    let filler = |n: usize, tag: &str| (0..n).map(|i| format!("console.log('{tag}{i}', pad{}(1));\n", i % 30)).collect::<String>();
    let imports = "import { helper, pad0, pad1, pad2, pad3, pad4, pad5, pad6, pad7, pad8, pad9, pad10, pad11, pad12, pad13, pad14, pad15, pad16, pad17, pad18, pad19, pad20, pad21, pad22, pad23, pad24, pad25, pad26, pad27, pad28, pad29 } from './lib.js';\n";
    let main = |calls: &[usize]| {
        // The calls are spread over the program, so that they land in different pieces.
        let mut text = String::from(imports);
        for (i, part) in (0..4).enumerate() {
            text.push_str(&filler(25, &format!("p{part}-")));
            if calls.contains(&i) {
                text.push_str(&format!("console.log(helper({i}, 5));\n"));
            }
        }
        text
    };
    write(&dir, "lib.js", &lib, 1);
    let check = |step: &str| {
        let warm = build(&dir, Some(cache.clone()), true);
        let cold = build(&dir, None, false);
        assert_eq!(warm, cold, "{step}: the rebuild differs from a build from nothing");
        warm
    };
    write(&dir, "main.js", &main(&[3]), 1);
    let one = check("one call");
    check("again, nothing changed");
    // A second call in another piece: the function must be back where both can read it.
    write(&dir, "main.js", &main(&[0, 3]), 2);
    let two = check("a second call in another piece");
    assert!(two.matches("a*2+b*3").count() + two.matches("*2+").count() >= 1);
    write(&dir, "main.js", &main(&[0]), 3);
    check("the later call is gone");
    write(&dir, "main.js", &main(&[3]), 4);
    let back = check("the call is back to one");
    assert_eq!(one, back, "the same program gives the same output after the detour");
}
