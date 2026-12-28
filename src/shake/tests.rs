use super::*;
use crate::graph::{GraphOptions, build_with_fs};
use crate::link::link;
use crate::resolve::MemFs;
use std::path::Path;

struct Run {
    graph: Graph,
    shaken: Shaken,
}

fn run(files: &[(&str, &str)]) -> Run {
    let mut fs = MemFs::new();
    for (path, text) in files {
        fs = fs.with(&format!("/p/{path}"), text);
    }
    let graph = build_with_fs(Box::new(fs), Path::new("/p"), &["main.js".to_string()], &GraphOptions { threads: 1, ..GraphOptions::default() });
    assert!(!graph.has_errors(), "{:?}", graph.diagnostics);
    let linked = link(&graph);
    assert!(!linked.has_errors(), "{:?}", linked.diagnostics);
    let shaken = shake(&graph, &linked);
    Run { graph, shaken }
}

impl Run {
    fn index(&self, file: &str) -> usize {
        self.graph.modules.iter().position(|m| m.path == Path::new("/p").join(file)).unwrap_or_else(|| panic!("no module {file}"))
    }

    fn included(&self, file: &str) -> bool {
        self.graph.modules.iter().position(|m| m.path == Path::new("/p").join(file)).is_some_and(|i| self.shaken.modules[i].included)
    }

    /// Names declared by the live statements of `file`, in source order.
    fn live(&self, file: &str) -> Vec<String> {
        let i = self.index(file);
        let parsed = self.graph.modules[i].parsed.as_ref().unwrap();
        let shake = &self.shaken.modules[i];
        let mut names = Vec::new();
        for (part, &live) in shake.parts.iter().zip(&shake.live) {
            if live {
                if part.declares.is_empty() {
                    names.push("<stmt>".to_string());
                }
                for &s in &part.declares {
                    names.push(parsed.ast.atom(parsed.semantic.symbol(s).name).to_string());
                }
            }
        }
        names
    }
}

#[test]
fn unused_exports_are_dropped_and_used_ones_kept() {
    let r = run(&[
        ("main.js", "import { used } from './lib.js'; use(used);"),
        ("lib.js", "export function used() { return helper(); } function helper() { return K; } const K = 1; export function unused() { return dead(); } function dead() {} export const alsoUnused = 2;"),
    ]);
    assert_eq!(r.live("lib.js"), ["used", "helper", "K"]);
}

#[test]
fn entry_exports_are_all_kept() {
    let r = run(&[("main.js", "export const a = 1; export function b() {} const hidden = 2; export default 3;")]);
    assert_eq!(r.live("main.js"), ["a", "b", "<stmt>"].map(String::from), "`hidden` is not exported, so it goes");
}

#[test]
fn statements_with_effects_stay_even_if_nothing_uses_them() {
    let r = run(&[
        ("main.js", "import './lib.js';"),
        ("lib.js", "const pure = 1; function f() {} register(); export const x = 2; console.log(x);"),
    ]);
    assert_eq!(r.live("lib.js"), ["<stmt>", "x", "<stmt>"].map(String::from), "register() and console.log(x) stay; and x because console.log uses it");
}

#[test]
fn side_effects_false_drops_modules_imported_only_for_effects() {
    let files = |flag: &str| {
        vec![
            ("main.js".to_string(), "import 'lib'; import { used } from 'lib2'; use(used);".to_string()),
            ("node_modules/lib/package.json".to_string(), format!(r#"{{"main": "i.js", "sideEffects": {flag}}}"#)),
            ("node_modules/lib/i.js".to_string(), "sideEffect();".to_string()),
            ("node_modules/lib2/package.json".to_string(), r#"{"main": "i.js", "sideEffects": false}"#.to_string()),
            ("node_modules/lib2/i.js".to_string(), "export function used() {} export function other() {} track();".to_string()),
        ]
    };
    for (flag, kept) in [("true", true), ("false", false)] {
        let owned = files(flag);
        let borrowed: Vec<(&str, &str)> = owned.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let r = run(&borrowed);
        assert_eq!(r.included("node_modules/lib/i.js"), kept, "sideEffects: {flag}");
        // A used export pulls its module in whatever the flag says, and the module's own
        // effects come along.
        assert_eq!(r.live("node_modules/lib2/i.js"), ["used", "<stmt>"]);
    }
}

#[test]
#[cfg(unix)] // in-memory files at /p/...: not absolute paths on Windows
fn barrel_files_only_pull_in_what_is_used() {
    let r = run(&[
        ("main.js", "import { a } from 'lib'; use(a);"),
        ("node_modules/lib/package.json", r#"{"main": "index.js", "sideEffects": false}"#),
        ("node_modules/lib/index.js", "export { a } from './a.js'; export { b } from './b.js'; export * from './c.js';"),
        ("node_modules/lib/a.js", "export function a() {}"),
        ("node_modules/lib/b.js", "export function b() {}"),
        ("node_modules/lib/c.js", "export function c() {}"),
    ]);
    assert!(r.included("node_modules/lib/a.js"));
    assert!(!r.included("node_modules/lib/b.js"));
    assert!(!r.included("node_modules/lib/c.js"));
    assert!(!r.included("node_modules/lib/index.js"), "nothing in the barrel itself is needed");
}

#[test]
fn namespace_member_access_keeps_only_that_export() {
    let r = run(&[
        ("main.js", "import * as ns from './lib.js'; ns.a(); use(ns.b);"),
        ("lib.js", "export function a() {} export function b() {} export function c() {}"),
    ]);
    assert_eq!(r.live("lib.js"), ["a", "b"]);
    // A bare read of a member runs nothing: it does not keep the export.
    let r = run(&[
        ("main.js", "import * as ns from './lib.js'; ns.a(); ns.b;"),
        ("lib.js", "export function a() {} export function b() {} export function c() {}"),
    ]);
    assert_eq!(r.live("lib.js"), ["a"]);
    // Using the namespace as a value needs everything.
    let r = run(&[
        ("main.js", "import * as ns from './lib.js'; use(ns); ns.a();"),
        ("lib.js", "export function a() {} export function b() {} export function c() {}"),
    ]);
    assert_eq!(r.live("lib.js"), ["a", "b", "c"]);
    // So does a computed access.
    let r = run(&[("main.js", "import * as ns from './lib.js'; ns[key]();"), ("lib.js", "export function a() {} export function b() {}")]);
    assert_eq!(r.live("lib.js"), ["a", "b"]);
}

#[test]
fn dynamic_imports_and_require_keep_all_the_target_exports() {
    let r = run(&[
        ("main.js", "import('./d.js'); require('./r.js');"),
        ("d.js", "export function a() {} export function b() {}"),
        ("r.js", "export function c() { helper(); } export function e() {} function helper() { run(); } function hidden() {} run(function named() {});"),
    ]);
    assert_eq!(r.live("d.js"), ["a", "b"]);
    // Any export could be used; a function of the module's own that nothing in it calls could not.
    assert_eq!(r.live("r.js"), ["c", "e", "helper", "<stmt>"]);
}

#[test]
fn commonjs_modules_are_kept_with_what_they_require() {
    let r = run(&[
        ("main.js", "import c from './c.cjs'; c();"),
        ("c.cjs", "const d = require('./d.js'); module.exports = d.f;"),
        ("d.js", "export function f() {} export function g() {}"),
    ]);
    assert!(r.included("c.cjs"));
    assert_eq!(r.live("d.js"), ["f", "g"], "the require could use any export");
}

#[test]
fn default_expression_exports() {
    let r = run(&[
        ("main.js", "import v, { other } from './lib.js'; use(v);"),
        ("lib.js", "export default compute(); export const other = 1; export const unused = 2;"),
    ]);
    // `other` is imported but never used in main.js, so only the default's statement stays.
    assert_eq!(r.live("lib.js"), ["<stmt>"]);
}

#[test]
fn unused_import_bindings_do_not_keep_code() {
    let r = run(&[
        ("main.js", "import { x } from './lib.js'; console.log(1);"),
        ("lib.js", "export const x = 1; export const y = 2;"),
    ]);
    assert_eq!(r.live("lib.js"), Vec::<String>::new());
}

#[test]
fn a_function_used_only_inside_an_unused_function_is_dropped() {
    let r = run(&[
        ("main.js", "import { a } from './lib.js'; use(a);"),
        ("lib.js", "export function a() {} export function b() { return c(); } function c() { return d; } const d = 1;"),
    ]);
    assert_eq!(r.live("lib.js"), ["a"]);
}

#[test]
fn a_call_of_an_imported_function_that_only_makes_a_value_keeps_nothing() {
    let r = run(&[
        ("main.js", "import { make, run } from './lib.js'; make(); run();"),
        ("lib.js", "export function make() { return [1]; } export function run() { register(); }"),
    ]);
    assert_eq!(r.live("lib.js"), ["run"]);
}

#[test]
fn variable_redeclared_in_several_statements_keeps_all() {
    let r = run(&[("main.js", "import { v } from './lib.js'; use(v);"), ("lib.js", "export var v = 1; var v = 2;")]);
    assert_eq!(r.live("lib.js"), ["v", "v"]);
}

#[test]
fn cycles_between_modules_terminate() {
    let r = run(&[
        ("main.js", "import { a } from './a.js'; a();"),
        ("a.js", "import { b } from './b.js'; export function a() { b(); }"),
        ("b.js", "import { a } from './a.js'; export function b() { a(); }"),
    ]);
    assert_eq!(r.live("a.js"), ["a"]);
    assert_eq!(r.live("b.js"), ["b"]);
}

#[test]
fn a_declaration_of_several_names_keeps_only_the_ones_that_are_used() {
    let r = run(&[
        ("main.js", "import { a, d } from './lib.js'; console.log(a, d);"),
        ("lib.js", "export var a = 1, b = [1, 2], c = function () { return a; }, d = a + 1, e = new Set([1]), f = Symbol('x'); export function g() { return b; }"),
    ]);
    assert_eq!(r.live("lib.js"), ["a", "d"], "b, c, e and f are free of effects and nothing uses them");
}

#[test]
fn a_declarator_with_effects_stays_and_so_do_the_names_it_uses() {
    let r = run(&[
        ("main.js", "import './lib.js';"),
        ("lib.js", "const a = 1, b = a + 1, c = register(b), d = 4, { e } = { e: 5 }; function register(x) { globalThis.seen = x; return x; } export const marker = 0;"),
    ]);
    // `c` runs code, so it stays with what it reads (`b`, then `a`, and `register`); `d` goes; a destructuring declarator always stays.
    assert_eq!(r.live("lib.js"), ["a", "b", "c", "e", "register"]);
}

#[test]
fn builtin_members_and_collections_are_free_of_effects() {
    let r = run(&[
        ("main.js", "import './lib.js';"),
        ("lib.js", "Symbol('a'); Array.prototype.indexOf; Object.keys; new Map; new WeakSet; const s = Symbol('b'), m = new Map([[1, 2]]); new Set(items); var items = [1]; export const marker = 0;"),
    ]);
    assert_eq!(r.live("lib.js"), ["<stmt>", "items"], "only `new Set(items)` (it reads `items`, which may be anything) stays");
}

/// A program big enough to be shaken on several threads gives what one thread gives, module by module.
#[test]
fn shaking_on_several_threads_matches_one() {
    let mut files: Vec<(String, String)> = Vec::new();
    let mut main = String::new();
    for m in 0..12 {
        let mut text = String::new();
        for f in 0..120 {
            text.push_str(&format!("export function f{m}_{f}(a) {{ return a + {f} + (a ? '{}' : 0); }}\n", "x".repeat(24)));
        }
        text.push_str(&format!("export const unused{m} = [{}];\n", "1, ".repeat(40)));
        files.push((format!("m{m}.js"), text));
        main.push_str(&format!("import {{ f{m}_1, f{m}_{} }} from './m{m}.js';\nconsole.log(f{m}_1(1), f{m}_{}(2));\n", m + 2, m + 2));
    }
    files.push(("main.js".to_string(), main));
    let refs: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let r = run(&refs);
    assert!(crate::par::worth_it(r.graph.modules.len(), r.graph.modules.iter().map(|m| m.source.len()).sum()), "the program must be big enough to be split up");
    let linked = link(&r.graph);
    let enums = EnumTable::build(&r.graph);
    for (i, module) in r.graph.modules.iter().enumerate() {
        let alone = build_parts(&r.graph, module.id, Some((&enums, &linked)), None);
        assert_eq!(alone.parts.len(), r.shaken.modules[i].parts.len(), "{}", module.path.display());
        for (a, b) in alone.parts.iter().zip(r.shaken.modules[i].parts.iter()) {
            assert_eq!((a.stmt, &a.declares, &a.uses, a.effects), (b.stmt, &b.declares, &b.uses, b.effects));
        }
    }
    assert!(r.included("m3.js"));
    assert_eq!(r.live("m3.js"), vec!["f3_1", "f3_5"]);
}

/// With enough modules the enums are found on several threads; each module still has its own.
#[test]
fn enums_found_on_several_threads_belong_to_their_modules() {
    let n = 1100;
    let mut files: Vec<(String, String)> = Vec::new();
    let mut main = String::new();
    for m in 0..n {
        files.push((format!("m{m}.ts"), format!("export enum E{m} {{ A = {m}, B }}\n")));
        main.push_str(&format!("import {{ E{m} }} from './m{m}';\nconsole.log(E{m}.B);\n"));
    }
    files.push(("main.js".to_string(), main));
    let refs: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let r = run(&refs);
    assert!(crate::par::workers() < 2 || r.graph.modules.len() >= 1000);
    let linked = link(&r.graph);
    let enums = EnumTable::build(&r.graph);
    for m in [0, 1, 499, 1099] {
        let file = format!("m{m}.ts");
        let id = r.graph.modules[r.index(&file)].id;
        let parsed = r.graph.module(id).parsed.as_ref().unwrap();
        let atom = parsed.ast.find_atom(&format!("E{m}")).unwrap();
        let symbol = parsed.semantic.lookup_local(parsed.semantic.root_scope(), atom).unwrap();
        assert!(enums.member(&linked, id, symbol, "B").is_some(), "{file}");
        assert!(enums.member(&linked, id, symbol, "C").is_none(), "{file}");
    }
}

#[test]
fn a_module_shared_out_has_the_parts_it_has_in_one_go() {
    // Every kind of statement the split tells apart, over and over, with names that lead from one range to another and into another module.
    let mut big = String::from("import { pure, K, ns } from './other.js';\nimport * as all from './other.js';\n");
    for i in 0..40 {
        big += &format!(
            "export function f{i}() {{ return g{i}() + K; }}\nfunction g{i}() {{ C{i}.late = all.K; return v{}; }}\nvar v{i} = pure({i}), w{i} = effect({i}), x{i};\nclass C{i} {{ m() {{ return ns.K; }} }}\nC{i}.on = f{i};\nconst o{i} = {{ a: {i} }};\nif (o{i}.a) effect(o{i}.a);\nexport {{ x{i} as y{i} }};\n",
            (i + 7) % 40
        );
    }
    big += "export default pure(1);\n";
    let other = "export function pure(x) { return x + 1; }\nexport const K = 1;\nexport * as ns from './other.js';\n";
    let r = run(&[("main.js", "import { f3, y5 } from './big.js';\nimport d from './big.js';\nuse(f3, y5, d);"), ("big.js", &big), ("other.js", other)]);
    let linked = link(&r.graph);
    let enums = EnumTable::build(&r.graph);
    let declared: Vec<_> = r.graph.modules.iter().map(|m| crate::purity::Declared { consts: top_level_consts(&r.graph, m.id), functions: top_level_functions(&r.graph, m.id) }).collect();
    let world = crate::purity::World { graph: &r.graph, linked: &linked, declared: &declared.iter().collect::<Vec<_>>() };
    let id = r.graph.modules[r.index("big.js")].id;
    let built = |range: u32| crate::purity::record_reads(|| build_parts_in(&r.graph, id, Some((&enums, &linked)), Some(&world), range));
    let (whole, read) = built(u32::MAX);
    assert!(whole.parts.len() > 300 && whole.conditionals.len() == 40 && !read.is_empty(), "{} {} {read:?}", whole.parts.len(), whole.conditionals.len());
    for range in [1, 100, 1000, 3000] {
        let (split, read_split) = built(range);
        assert_eq!((format!("{:?}", split.parts), format!("{:?}", split.conditionals)), (format!("{:?}", whole.parts), format!("{:?}", whole.conditionals)), "range: {range}");
        assert_eq!(read_split, read, "range: {range}");
    }
}
