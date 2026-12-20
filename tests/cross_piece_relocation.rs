//! A function that only another piece of the bundle calls is moved into that piece (`minify/relocate.rs`). The program must print what it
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
