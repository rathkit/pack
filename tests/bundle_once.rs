//! `bundle_once` drops the syntax trees of a big program before the chunks are minified. What it writes is what `bundle` writes.

use rathkit_pack::bundle::{self, Options, SourceMapMode};
use rathkit_pack::graph::{self, GraphOptions};
use rathkit_pack::legal::LegalComments;
use rathkit_pack::{link, minify, shake};

#[test]
fn a_big_program_is_the_same_without_its_trees() {
    let dir = std::env::temp_dir().join(format!("rk-bundle-once-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut main = String::new();
    for m in 0..4 {
        let mut text = format!("/*! license of part {m} */\n");
        for i in 0..6000 {
            text += &format!("export function part{m}_{i}(value) {{ const doubled = value * {i}; return doubled + value }}\n");
        }
        std::fs::write(dir.join(format!("part{m}.js")), text).unwrap();
        main += &format!("import * as part{m} from './part{m}.js';\nconsole.log(part{m});\n");
    }
    std::fs::write(dir.join("main.js"), main).unwrap();
    let maps = [SourceMapMode::External, SourceMapMode::None];
    for (legal_comments, sourcemap) in [LegalComments::None, LegalComments::Eof, LegalComments::External].into_iter().flat_map(|l| maps.map(|m| (l, m))) {
        let minify = minify::Options { whitespace: true, identifiers: true, syntax: true, ..Default::default() };
        let options = Options { minify, sourcemap, legal_comments, ..Options::default() };
        let mut graph = graph::build(&dir, &["./main.js".to_string()], &GraphOptions::default());
        assert!(graph.modules.iter().map(|m| m.source.len()).sum::<usize>() > 1 << 20, "big enough to be worth it");
        let linked = link::link(&graph);
        let shaken = shake::shake(&graph, &linked);
        let files = |output: bundle::Output| output.files.into_iter().map(|f| (f.name, f.code, f.map)).collect::<Vec<_>>();
        let sizes = |graph: &graph::Graph| graph.modules.iter().map(|m| m.source.len() + m.cut_off).collect::<Vec<_>>();
        let before = sizes(&graph);
        let kept = files(bundle::bundle(&graph, &linked, &shaken, &options).ok().expect("builds"));
        let once = files(bundle::bundle_once(&mut graph, &linked, &shaken, &options).ok().expect("builds"));
        assert!(graph.modules.iter().all(|m| m.parsed.is_none()), "the trees are gone");
        assert_eq!(sizes(&graph), before);
        assert_eq!(graph.modules.iter().all(|m| m.source.len() < 100), sourcemap == SourceMapMode::None, "a text that is not needed is gone");
        assert!(kept == once, "{legal_comments:?} {sourcemap:?}");
        if legal_comments != LegalComments::None {
            assert!(once.iter().any(|(_, code, _)| code.contains("license of part 3")), "{legal_comments:?}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
