//! A parameter that every call leaves out is `undefined` in the function, and a program that has it that way prints what it printed: the
//! functions here are called as written and as bundled with `--minify`, and the output is compared.

use std::process::Command;

fn project(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rkp-params-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (path, text) in files {
        std::fs::write(dir.join(path), text).unwrap();
    }
    dir
}

fn node(dir: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new("node").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn bundle(dir: &std::path::Path, entry: &str) -> String {
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(dir).args(["bundle", entry, "--minify", "--format=esm", "--outfile", "o.mjs"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    std::fs::read_to_string(dir.join("o.mjs")).unwrap()
}

const LIB: &str = "
export function a(x, options) { return options?.k || x; }
export function b(x, options) { return options?.k || x; }
export function c(x, options = { k: 7 }) { return options.k || x; }
export function d(x, options) { return arguments.length + (options?.k || x); }
export function e(x, options) { return options ? 'given' : 'none'; }
export function f(x, o) { return o === undefined ? 'u' : 'v'; }
export function g(x, o) { return typeof o + (o ?? 'nullish'); }
export function h(x, o) { o = o || { k: 'set' }; return o.k + x; }
export function i(x, o) { return (o && o.k) || (o ?? 'fallback') || x; }
export function j(x, o, p) { return j2(x, o) + (p === null ? 'n' : 'm'); }
function j2(x, o) { return o?.deep ?? x; }
";

#[test]
fn a_parameter_that_no_call_passes_is_undefined_and_the_program_prints_the_same() {
    let main = "
import { a, b, c, d, e, f, g, h, i, j } from './lib.js';
console.log(a(1), a(2), b(1), b(1, { k: 5 }), c(1), c(1, { k: 0 }), d(1), e(1), [1, 2].map(e).join(','), f(1), f(2, undefined), f(3, null), g(1), h(1), h(2, { k: 'x' }), i(1), j(1, undefined, null), j(2, { deep: 'd' }, 1));
";
    let dir = project("same", &[("lib.js", LIB), ("main.js", main)]);
    // As written (Node reads both files as modules).
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    let expected = node(&dir, &["main.js"]);
    let out = bundle(&dir, "main.js");
    assert_eq!(node(&dir, &["o.mjs"]), expected);
    // `a` is called twice with one argument: its `options?.k` is gone. `b` has a call that passes the options, and `d` reads `arguments`.
    assert_eq!(out.matches("?.k").count(), 2, "{out}");
}

#[test]
fn a_function_that_leaves_the_bundle_keeps_its_parameters() {
    let dir = project("exported", &[("lib.js", LIB), ("main.js", "export * from './lib.js';\nimport { a } from './lib.js';\nconsole.log(a(1));\n"), ("package.json", "{\"type\":\"module\"}")]);
    bundle(&dir, "main.js");
    let out = node(&dir, &["--input-type=module", "-e", "import * as m from './o.mjs'; console.log(m.a(1, { k: 'given' }), m.f(1, 'x'), m.g(1, 5))"]);
    assert_eq!(out, "1\ngiven v number5\n");
}

#[test]
fn a_function_used_as_a_value_or_called_with_a_spread_keeps_its_parameters() {
    let lib = "export function k(x, o) { return o?.v || x; }\nexport function s(x, o) { return o?.v || x; }\n";
    let main = "import { k, s } from './lib.js';\nconst args = [1, { v: 'spread' }];\nconsole.log([[1, { v: 'cb' }]].map((p) => k(...p)).join(), s(...args), [3].map(k).join());\n";
    let dir = project("value", &[("lib.js", lib), ("main.js", main), ("package.json", "{\"type\":\"module\"}")]);
    let expected = node(&dir, &["main.js"]);
    let out = bundle(&dir, "main.js");
    assert_eq!(node(&dir, &["o.mjs"]), expected);
    assert_eq!(out.matches("?.v").count(), 2, "{out}");
}

#[test]
fn a_default_export_called_under_another_name_counts() {
    // `import add from './add.js'` is the same function: a call that passes the second argument there is a call.
    let add = "export default function add(x, o) { return o?.by ?? x + 1; }\n";
    let main = "import add from './add.js';\nimport { add as named } from './named.js';\nconsole.log(add(1), add(1, { by: 10 }), named(2));\n";
    let named = "import add from './add.js';\nexport { add };\n";
    let dir = project("default", &[("add.js", add), ("main.js", main), ("named.js", named), ("package.json", "{\"type\":\"module\"}")]);
    let expected = node(&dir, &["main.js"]);
    let out = bundle(&dir, "main.js");
    assert_eq!(node(&dir, &["o.mjs"]), expected);
    assert!(out.contains("?.by"), "{out}");
}

const OPTIONS_LIB: &str = "
export function fmt(date, options) {
  const format = options?.format ?? 'extended';
  const representation = options?.representation ?? 'complete';
  let out = '';
  if (representation !== 'time') { out += 'D' + (format === 'extended' ? '-' : ''); }
  if (representation !== 'date') { out += 'GONE_time' + format; }
  return out + date;
}
export function week(date, options) { return (options?.weekStartsOn ?? 0) + date; }
export function mutates(date, options) { options.extra = 'KEPT_extra'; return options.extra + (options?.mode ?? 'none') + date; }
export function passes(date, options) { return JSON.stringify(options) + (options?.mode ?? 'none') + date; }
export function chain(date, options) { return options?.cb?.(date) ?? options?.locale?.name ?? date; }
";

#[test]
fn an_object_that_every_call_writes_out_has_its_properties_as_values() {
    let main = "
import { fmt, week, mutates, passes, chain } from './lib.js';
console.log(fmt('a', { representation: 'date' }), fmt('b', { representation: 'date', format: 'basic' }), fmt('c', { format: 'extended', representation: 'date' }));
console.log(week(1, { weekStartsOn: 1 }), week(2, { weekStartsOn: 1 }), week(3, { weekStartsOn: 1, unused: true }));
console.log(mutates(1, { mode: 'm' }), mutates(2, { mode: 'm' }), passes(1, { mode: 'p' }), passes(2, { mode: 'p' }));
console.log(chain(1, { locale: { name: 'L' } }), chain(2, { cb: (d) => d + 10 }), chain(3, {}), chain(4, undefined));
";
    let dir = project("object-params", &[("lib.js", OPTIONS_LIB), ("main.js", main), ("package.json", "{\"type\":\"module\"}")]);
    let expected = node(&dir, &["main.js"]);
    let out = bundle(&dir, "main.js");
    assert_eq!(node(&dir, &["o.mjs"]), expected);
    // `fmt` is always given the representation 'date', so the branch for the time goes; `week` always has 1; an object a function writes to or
    // hands on is not followed.
    assert!(!out.contains("GONE_time"), "{out}");
    assert!(out.contains("KEPT_extra"), "{out}");
    assert!(out.contains("mode"), "{out}");
}

#[test]
fn a_call_that_passes_nothing_keeps_what_a_chain_does_when_it_is_cut_short() {
    let lib = "export function a(x, o) { return o?.a.b ?? x; }\nexport function b(x, o) { return o?.a ?? x; }\n";
    let main = "import { a, b } from './lib.js';\nconsole.log(b(1, { a: undefined }), b(2), a(3));\ntry { console.log(a(4, { a: undefined })); } catch (e) { console.log(e.constructor.name); }\n";
    let dir = project("object-chain", &[("lib.js", lib), ("main.js", main), ("package.json", "{\"type\":\"module\"}")]);
    let expected = node(&dir, &["main.js"]);
    bundle(&dir, "main.js");
    assert_eq!(node(&dir, &["o.mjs"]), expected);
}

#[test]
fn the_last_arguments_that_are_undefined_are_not_written_for_a_function_that_is_only_called() {
    let lib = "
export function plain(a, b, c) { return [a, b, c].join('|'); }
export function counts(a, b) { return arguments.length + ':' + a + b; }
export function rest(a, ...more) { return a + ',' + more.length; }
export function defaulted(a, b = 'd') { return a + b; }
function inner(a, b) { return String(a) + String(b); }
export function outer(x) { return inner(x, undefined) + inner(undefined, x) + inner(x, void 0, undefined); }
";
    let main = "
import { plain, counts, rest, defaulted, outer } from './lib.js';
console.log(plain(1, undefined, undefined), plain(1, 2, void 0), plain(undefined, 2), counts(1, undefined), rest(1, undefined), defaulted(1, undefined), defaulted(2), outer('x'));
";
    let dir = project("trailing", &[("lib.js", lib), ("main.js", main), ("package.json", "{\"type\":\"module\"}")]);
    let expected = node(&dir, &["main.js"]);
    let out = bundle(&dir, "main.js");
    assert_eq!(node(&dir, &["o.mjs"]), expected, "{out}");
    // Trailing ones are gone from `plain`, `defaulted` and `inner`. Five stay: `c` inside `plain` (a folded parameter), two that are not
    // last (`plain(undefined, 2)`, `inner(undefined, x)`), and the calls of `counts` (reads `arguments`) and `rest` (collects them).
    assert_eq!(out.matches("void 0").count() + out.matches("undefined").count(), 5, "{out}");
}

#[test]
fn a_call_in_a_declarator_that_is_left_out_passes_nothing() {
    let lib = "
function r(x, later) { if (later) return Promise.resolve(x); return x; }
var now = function (x) { return r(x, false); }, then = function (x) { return r(x, true); };
export { now, then };
";
    let main = "import { now } from './lib.js';\nconsole.log(now(3));\n";
    let dir = project("declarator", &[("lib.js", lib), ("main.js", main), ("package.json", "{\"type\":\"module\"}")]);
    let expected = node(&dir, &["main.js"]);
    let out = bundle(&dir, "main.js");
    assert_eq!(node(&dir, &["o.mjs"]), expected);
    assert!(!out.contains("Promise"), "{out}");
}

// JSX calls functions the source never names: the parameters those calls pass are not known from the calls that are written.

#[test]
fn the_automatic_jsx_runtime_keeps_its_parameters() {
    let runtime = "export function jsx(tag, props, key) { return { tag, key: key ?? 'none' }; }\nexport { jsx as jsxs };\n";
    let main = "import { jsx } from 'rt/jsx-runtime';\nconsole.log(JSON.stringify([jsx('p', {}), <li key=\"kept\"/>]));\nexport {};\n";
    let dir = project("automatic", &[("main.jsx", main)]);
    std::fs::create_dir_all(dir.join("node_modules/rt")).unwrap();
    std::fs::write(dir.join("node_modules/rt/package.json"), "{\"type\":\"module\",\"exports\":{\"./jsx-runtime\":\"./r.js\"}}").unwrap();
    std::fs::write(dir.join("node_modules/rt/r.js"), runtime).unwrap();
    std::fs::write(dir.join("tsconfig.json"), "{\"compilerOptions\":{\"jsx\":\"react-jsx\",\"jsxImportSource\":\"rt\"}}").unwrap();
    bundle(&dir, "main.jsx");
    assert_eq!(node(&dir, &["o.mjs"]), "[{\"tag\":\"p\",\"key\":\"none\"},{\"tag\":\"li\",\"key\":\"kept\"}]\n");
}

#[test]
fn the_classic_jsx_factory_and_fragment_keep_their_parameters() {
    let lib = "export function h(tag, props, child) { return { tag: typeof tag === 'function' ? tag(props, child) : tag, child: child ?? 'none' }; }\nexport function Frag(props, child) { return 'frag:' + (child ?? 'none'); }\n";
    let main = "import { h, Frag } from './h.js';\nconsole.log(JSON.stringify([h('p', null), Frag(), <><li>kept</li></>]));\n";
    let dir = project("classic", &[("h.js", lib), ("main.jsx", main), ("tsconfig.json", "{\"compilerOptions\":{\"jsx\":\"react\",\"jsxFactory\":\"h\",\"jsxFragmentFactory\":\"Frag\"}}")]);
    bundle(&dir, "main.jsx");
    assert_eq!(node(&dir, &["o.mjs"]), "[{\"tag\":\"p\",\"child\":\"none\"},\"frag:none\",{\"tag\":\"frag:[object Object]\",\"child\":{\"tag\":\"li\",\"child\":\"kept\"}}]\n");
}

#[test]
fn what_no_jsx_element_passes_is_still_undefined() {
    let runtime = "export function jsx(tag, props, key, from) { const made = { tag, key: key ?? 'none' }; if (from) made.debugOrigin = from; return made; }\nexport { jsx as jsxs };\n";
    let main = "import { jsx } from 'rt/jsx-runtime';\nconsole.log(JSON.stringify([jsx('p', {}), <li key=\"kept\"/>]));\nexport {};\n";
    let dir = project("undefined-rest", &[("main.jsx", main), ("tsconfig.json", "{\"compilerOptions\":{\"jsx\":\"react-jsx\",\"jsxImportSource\":\"rt\"}}")]);
    std::fs::create_dir_all(dir.join("node_modules/rt")).unwrap();
    std::fs::write(dir.join("node_modules/rt/package.json"), "{\"type\":\"module\",\"exports\":{\"./jsx-runtime\":\"./r.js\"}}").unwrap();
    std::fs::write(dir.join("node_modules/rt/r.js"), runtime).unwrap();
    let out = bundle(&dir, "main.jsx");
    assert_eq!(node(&dir, &["o.mjs"]), "[{\"tag\":\"p\",\"key\":\"none\"},{\"tag\":\"li\",\"key\":\"kept\"}]\n");
    assert!(!out.contains("debugOrigin"), "{out}");
}

#[test]
fn an_argument_keeps_its_name_where_that_is_shorter_than_void_0() {
    // `key` is `undefined` at every call of `pick`, and `pick` still declares it, for `value` that follows.
    let main = "import { pick } from './lib.js';\nconsole.log(pick(undefined, (k) => typeof k), pick(undefined, 'text'), pick(undefined, 2));\n";
    let lib = "export function pick(key, value) { return typeof value == 'function' ? value(key) : value + String(key === undefined); }\n";
    let dir = project("passed", &[("lib.js", lib), ("main.js", main), ("package.json", "{\"type\":\"module\"}")]);
    let expected = node(&dir, &["main.js"]);
    let out = bundle(&dir, "main.js");
    assert_eq!(node(&dir, &["o.mjs"]), expected);
    // The argument is the name. The comparison is decided all the same.
    assert!(out.contains("(e):") && !out.contains("(void 0):"), "{out}");
    assert!(!out.contains("==="), "{out}");
}
