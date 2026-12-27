//! A large program is scanned on several threads. Lowering for an older target declares temporaries, which are numbered across the
//! whole bundle: every one that is read must be declared, each once.

use rathkit_pack::bundle::{self, Options};
use rathkit_pack::graph::{GraphOptions, build};

#[test]
fn temporaries_of_a_large_build_are_all_declared() {
    let dir = std::env::temp_dir().join(format!("rkp-parallel-lowering-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut main = String::new();
    let mut size = 0;
    for m in 0..8 {
        let text: String = (0..600).map(|i| format!("export function f{m}_{i}(o) {{ const get = () => o; get().a ??= {i}; return get()?.c?.d ?? get().a; }}\n")).collect();
        size += text.len();
        std::fs::write(dir.join(format!("m{m}.js")), text).unwrap();
        main.push_str(&format!("export * from './m{m}.js';\n"));
    }
    assert!(size > 256 * 1024, "large enough to be scanned in parallel");
    std::fs::write(dir.join("main.js"), main).unwrap();
    let graph = build(&dir, &["main.js".to_string()], &GraphOptions::default());
    let linked = rathkit_pack::link::link(&graph);
    let shaken = rathkit_pack::shake::shake(&graph, &linked);
    let options = Options { target: rathkit_pack::target::Target::parse("es2019").expect("a target"), ..Options::default() };
    let code = bundle::bundle(&graph, &linked, &shaken, &options).ok().expect("builds").into_code();
    let names = |text: &str| -> Vec<String> { text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$')).filter(|w| w.strip_prefix("__rk").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))).map(str::to_string).collect() };
    let declared: Vec<String> = code.lines().filter(|l| l.starts_with("var __rk")).flat_map(names).collect();
    let unique: std::collections::HashSet<&String> = declared.iter().collect();
    assert!(!declared.is_empty(), "the target needs temporaries");
    assert_eq!(unique.len(), declared.len(), "a temporary is declared twice");
    for name in names(&code) {
        assert!(unique.contains(&name), "{name} is read but never declared");
    }
    std::fs::remove_dir_all(&dir).ok();
}
