//! A function that only another piece of the bundle calls, or a constant only it reads, is moved into that piece (`minify/relocate.rs`). The program must print what it
//! printed before, whatever the names the function uses mean where it is called.

use std::process::Command;

fn run(dir: &std::path::Path, args: &[&str], envs: &[(&str, &str)]) -> std::process::Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_rkp"));
    c.current_dir(dir).args(args).env("RATHKIT_FRAGMENT_BYTES", "200");
    for (k, v) in envs {
        c.env(k, v);
    }
    c.output().unwrap()
}

/// Bundles `files` (the first is the entry) cut into small pieces, with and without the move; checks that Node prints the same as for the source
/// and returns the two minified texts.
fn both(name: &str, files: &[(&str, &str)]) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("rkp-relocate-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    for (f, text) in files {
        std::fs::write(dir.join(f), text).unwrap();
    }
    let node = |file: &str| {
        let out = Command::new("node").current_dir(&dir).arg(file).output().unwrap();
        assert!(out.status.success(), "{file}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let expected = node(files[0].0);
    let mut texts = Vec::new();
    for (label, envs) in [("off", vec![("RATHKIT_RELOCATE", "off")]), ("on", vec![])] {
        let out = format!("{label}.js");
        let r = run(&dir, &["bundle", files[0].0, "--format=esm", "--outfile", &out, "--minify"], &envs);
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        assert_eq!(node(&out), expected, "{label}: {}", std::fs::read_to_string(dir.join(&out)).unwrap());
        texts.push(std::fs::read_to_string(dir.join(&out)).unwrap());
    }
    (texts.remove(0), texts.remove(0))
}

fn padding(n: usize) -> String {
    (0..n).map(|i| format!("export function pad{i}(x) {{ return x + {i}; }}\n")).collect()
}

#[test]
fn a_function_called_once_from_another_piece_is_written_there() {
    let lib = format!("{}export function helper(a, b) {{ return a * 2 + b * 3 + a % 7; }}\n", padding(12));
    let main = format!("import {{ helper, pad1, pad2 }} from './lib.js';\nconsole.log(pad1(1) + pad2(2));\n{}console.log(helper(4, 5));\n", "console.log('x'.repeat(40));\n".repeat(8));
    let (off, on) = both("basic", &[("main.js", &main), ("lib.js", &lib)]);
    assert!(on.len() < off.len(), "{} !< {}", on.len(), off.len());
}

/// Angular's own names start with `ɵ`, which is two bytes: the search for such a name in a longer one stopped the build.
#[test]
fn a_function_whose_name_starts_with_a_letter_of_two_bytes_is_found_in_a_longer_word() {
    let lib = format!("{}export function ɵa(a, b) {{ return a * 2 + b * 3 + a % 7; }}\n", padding(12));
    let main = format!("import {{ ɵa, pad1 }} from './lib.js';\nconsole.log(pad1(1));\n{}function run(n) {{ return 'xɵa' + ɵa(n, 5); }}\nconsole.log(run(1), run(2));\n", "console.log('x'.repeat(40));\n".repeat(8));
    both("two-bytes", &[("main.js", &main), ("lib.js", &lib)]);
}

#[test]
fn a_name_the_function_reads_that_the_caller_declares_is_not_captured() {
    // `helper` reads the top-level `opts`; where it is called, a parameter `opts` shadows it.
    let lib = format!("{}export const opts = {{ k: 7 }};\nexport function helper(x) {{ return x + opts.k; }}\n", padding(10));
    let main = format!("import {{ helper, opts, pad1 }} from './lib.js';\nconsole.log(pad1(1), opts.k);\n{}function run(opts) {{ return helper(opts.n); }}\nconsole.log(run({{ n: 5 }}));\n", "console.log('y'.repeat(40));\n".repeat(8));
    both("shadow", &[("main.js", &main), ("lib.js", &lib)]);
}

#[test]
fn a_function_called_twice_or_read_as_a_value_stays() {
    let lib = format!("{}export function twice(x) {{ return x + 1; }}\nexport function value(x) {{ return x + 2; }}\n", padding(10));
    let main = format!("import {{ twice, value, pad1 }} from './lib.js';\nconsole.log(pad1(1));\n{}console.log(twice(1), twice(2), [1, 2].map(value));\n", "console.log('z'.repeat(40));\n".repeat(8));
    both("stays", &[("main.js", &main), ("lib.js", &lib)]);
}

#[test]
fn a_function_assigned_to_in_its_own_piece_stays() {
    // `helper = ...` writes the binding the declaration makes; moved into another piece, the write would have no binding.
    let lib = format!("{}export function helper(x) {{ return x + 5; }}\nexport function swap() {{ helper = function (x) {{ return x - 5; }}; }}\n", padding(10));
    let main = format!("import {{ helper, swap, pad1 }} from './lib.js';\nconsole.log(pad1(1));\n{}swap();\nconsole.log(helper(20));\n", "console.log('w'.repeat(40));\n".repeat(8));
    both("assigned", &[("main.js", &main), ("lib.js", &lib)]);
}

#[test]
fn a_small_function_only_a_moved_function_calls_moves_after_it() {
    // `inner2` is called only by `outer`, and `outer` only by `main`: both end in the piece of the call, one after the other.
    let lib = format!("{}export function outer(a, b) {{ return a * 3 + inner2(b); }}\nfunction inner2(b) {{ return b * 11 - b % 3 + b / 13; }}\n", padding(12));
    let main = format!("import {{ outer, pad1, pad2 }} from './lib.js';\nconsole.log(pad1(1) + pad2(2));\n{}console.log(outer(4, 5));\n", "console.log('v'.repeat(40));\n".repeat(8));
    let (off, on) = both("chain", &[("main.js", &main), ("lib.js", &lib)]);
    assert!(on.len() < off.len(), "{} !< {}", on.len(), off.len());
}

#[test]
fn a_constant_read_once_in_a_later_piece_is_written_there() {
    let lib = format!("export const table = {{ one: 'first', two: 'second' }};\n{}", padding(12));
    let main = format!("import {{ table, pad1, pad2 }} from './lib.js';\nconsole.log(pad1(1) + pad2(2));\n{}const all = {{ table, get: () => 3 }};\nconsole.log(all, all.get());\n", "console.log('u'.repeat(40));\n".repeat(8));
    let (off, on) = both("constant", &[("main.js", &main), ("lib.js", &lib)]);
    assert!(on.len() < off.len(), "{} !< {}", on.len(), off.len());
}

#[test]
fn a_constant_that_a_function_reads_before_its_own_piece_runs_stays() {
    // `look` stands in the last piece and is called from the first ones: the constant has to have its value by then.
    let filler = "console.log('t'.repeat(40));\n".repeat(12);
    let main = format!("const table = {{ one: 'first' }};\n{filler}console.log(look('one'), look('two'));\n{filler}function look(k) {{ if (k in table) {{ console.log(k); }} return k; }}\nconsole.log(look('three'));\n");
    both("hoisted", &[("main.js", &main)]);
}

#[test]
fn a_value_is_not_moved_past_a_name_that_another_piece_changes() {
    // `change()` gives `apply` another function: `apply` must be read after it.
    let lib = format!("export let apply = (x) => x + 1;\nexport function change() {{ apply = (x) => x * 10; console.log('changed'); return 4; }}\n{}", padding(12));
    let main = format!("import {{ apply, change, pad1 }} from './lib.js';\nconsole.log(pad1(1), apply(1));\n{}function go() {{ const v = change(); return apply(v); }}\nconsole.log(go(), go());\n", "console.log('s'.repeat(40));\n".repeat(8));
    both("changed", &[("main.js", &main), ("lib.js", &lib)]);
}

#[test]
fn a_value_is_not_moved_past_a_name_that_is_declared_later() {
    // `late` has no value yet at the first call, which must still print before it throws.
    let filler = "console.log('r'.repeat(40));\n".repeat(12);
    let main = format!("function first() {{ console.log('ran'); return 2; }}\nfunction go() {{ const v = first(); return late(v); }}\ntry {{ go(); }} catch (e) {{ console.log(e.name); }}\n{filler}const late = globalThis.process ? (x) => x + 1 : null;\nconsole.log(go(), late(1), first());\n");
    both("later", &[("main.js", &main)]);
}

#[test]
fn a_value_is_written_in_the_call_of_a_function_of_another_piece() {
    // Nothing changes `join2` or `prefix`, so the values between go where they are read, as in one text.
    let lib = format!("export const prefix = globalThis.process ? 'p' : 'q';\nexport function join2(a, b) {{ console.log(a); return a + b; }}\n{}", padding(12));
    let main = format!("import {{ prefix, join2, pad1 }} from './lib.js';\nconsole.log(pad1(1), join2(prefix, 'x'));\n{}function go(o) {{ const v = o.m(); return join2(prefix, v); }}\nconsole.log(go({{ m() {{ console.log('m'); return 1; }} }}), go({{ m() {{ return 2; }} }}));\n", "console.log('q'.repeat(40));\n".repeat(8));
    let (_, on) = both("settled", &[("main.js", &main), ("lib.js", &lib)]);
    assert!(on.contains(".m())"), "{on}");
}
