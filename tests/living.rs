//! Of a condition with a known value, output that is not minified has only the part that runs.

use std::process::Command;

fn bundle(name: &str, source: &str) -> (String, String, String) {
    let dir = std::env::temp_dir().join(format!("rkp-living-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(dir.join("lib.js"), "export const h = function () { return [this === undefined, ...arguments].join('-') };\nexport const o = { m() { return this === o }, x: 1 };\n").unwrap();
    std::fs::write(dir.join("main.js"), format!("import {{ h, o }} from './lib.js';\n{source}")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--format=esm", "--define", "process.env.NODE_ENV=\"production\"", "--outfile", "o.js"]).env("RATHKIT_CACHE", "off").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let run = |f: &str| {
        let out = Command::new("node").current_dir(&dir).env("NODE_ENV", "production").arg(f).output().unwrap();
        assert!(out.status.success(), "{f}: {}\n{}", String::from_utf8_lossy(&out.stderr), std::fs::read_to_string(dir.join(f)).unwrap().chars().take(3000).collect::<String>());
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let (a, b) = (run("main.js"), run("o.js"));
    let text = std::fs::read_to_string(dir.join("o.js")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (text, a, b)
}

const DEV: &str = "process.env.NODE_ENV !== 'production'";
const PROD: &str = "process.env.NODE_ENV === 'production'";

#[test]
fn only_what_runs_is_written() {
    let source = format!(
        "export const X = !!({DEV}) ? Object.freeze({{}}) : {{}};\nexport const warn = {DEV} ? (m) => h(m) : () => {{}};\nexport function f(a) {{\n  if (!!({DEV}) && 0) {{}}\n  if (a) {{\n    h(1);\n  }} else if ({DEV}) {{\n    h(2);\n  }}\n  if ({PROD}) {{\n    h(3);\n    h(4);\n  }} else {{\n    h(5);\n  }}\n  return {PROD} && a;\n}}\nconsole.log(X, f(1));\n"
    );
    let (text, a, b) = bundle("exact", &source);
    assert_eq!(a, b);
    assert!(!text.contains("production") && !text.contains("else") && !text.contains("h(5)") && !text.contains("freeze"), "{text}");
    for piece in ["const X = {};", "const warn = () => {};", "return a;"] {
        assert!(text.contains(piece), "{piece} in {text}");
    }
}

/// Statements and expressions of every shape, after lines with and without a `;`, in every place: the same when run.
#[test]
fn every_shape_in_every_place() {
    let mut functions = Vec::new();
    let statements = ["r.push(b)", "r.push(b);", "{ r.push(b) }", "{ r.push(b); r.push(1); }", "{ let q = b; r.push(q); }", "{ const r = []; r.push(b) }", "(r).push(b)", "[1].map(x => r.push(x))", "{ [1].map(x => r.push(x)) }", "h(r.push(b))", "{ h(r.push(b)) }", "if (b) r.push(1)", "if (b) { r.push(1) } else r.push(2)", "for (const x of [1, 2]) r.push(x)", "{ function g() { return 5 } r.push(g()) }", "{ class r {} }", "{}", ";", "'use strict'", "return r", "`x`", "++n", "{ var late = 4; r.push(late) }", "do r.push(1); while (n++ < 2)", "o.m() && r.push('m')", "{ 'use strict'; r.push(function () { return this === undefined }()) }"];
    let shapes = ["if (@P) $", "if (@D) dead(); else $", "if (@D) { dead() } else $", "if (@P) $ else { dead() }", "if (@D) { dead() }", "if (@D) dead(); else if (@P) $", "if (!!(@D) && 0) { dead() } else if (@D) { dead() } else $"];
    let places = ["@", "r.push(0)\n@", "r.push(0);\n@", "@\nr.push(9)", "@\n(r).push(9)", "@\n[7].map(x => r.push(x))", "const z = {}\n@\n;(r).push(z)", "const z = n\n@\n;(r).push(z)", "if (b) { r.push(3) } else @", "if (b) { r.push(3) }\nelse @", "if (b) r.push(3); else @", "if (b) { @ } else { r.push(4) }", "for (const y of [1, 2]) @", "for (const y of [1, 2]) { @ }", "switch (b) { case 1: @\n default: r.push(6) }", "here: @", "const z = () => { @ }; z()", "@\n@"];
    for statement in statements {
        for shape in shapes {
            // `if (a) b else c` is no statement without the `;` or the line break.
            let one = shape.replace('$', &if shape.contains("$ else") && !statement.ends_with(['}', ';']) { format!("{statement}\n") } else { statement.to_string() }).replace("@P", PROD).replace("@D", DEV);
            for place in places {
                functions.push(format!("function (b) {{ const r = []; let n = 0; {}\nreturn [r, n] }}", place.replace('@', &one)));
            }
        }
    }
    let values = ["b", "(b)", "{ v: b }", "[b]", "function () { return b }", "(() => b)()", "() => b", "class { }", "o.m", "o.x", "h(b)", "h", "(b, 2)", "b ? 1 : 2", "b || 3", "b ?? 3", "n = 4", "`${b}`", "-b", "'s'", "async () => 1", "'x' in o", "/x/", "null", "new Date(0)", "o?.x", "await_"];
    let folds = ["@P ? $ : dead()", "@D ? dead() : $", "@D ? dead() : @P ? $ : 0", "@P && ($)", "@D || ($)", "null ?? ($)", "@D && ($)", "@P || ($)", "(@P ? $ : dead())"];
    let uses = ["const v = @; r.push(v)", "let v; v = @; r.push(v)", "r.push(@)", "return @", "return (@)", "@", "r.push(0)\n@", "r.push([@, 1])", "r.push({ k: @ })", "const f = () => @; r.push(f())", "const f = (q = @) => q; r.push(f())", "r.push((@)?.x)", "r.push((@) + 1)", "r.push(typeof (@))", "r.push((@) || 7)", "r.push(7 && (@))", "if (@) r.push(1); else r.push(2)", "for (let i = @, k = 0; k < 1; k++) r.push(i)", "r.push(`${@}`)", "r.push(...[@])", "try { r.push((@)()) } catch { r.push('threw') }", "try { r.push((@)`x`) } catch { r.push('threw') }", "r.push(!(@))", "while (@) { r.push(1); break }", "throw @", "r.push(b ? @ : 1)", "r.push((@).x)"];
    for value in values {
        for fold in folds {
            let one = fold.replace('$', value).replace("@P", PROD).replace("@D", DEV);
            for place in uses {
                functions.push(format!("function (b) {{ const r = [], await_ = 1; let n = 0; {}\nreturn [r, n] }}", place.replace('@', &one)));
            }
        }
    }
    // What cannot be parsed at all is not a case.
    let list = functions.iter().map(|f| format!("[() => {{ {} }}, {}]", "", serde(f))).collect::<Vec<_>>().join(",\n");
    let dir = std::env::temp_dir().join(format!("rkp-living-parse-{}.mjs", std::process::id()));
    std::fs::write(&dir, format!("const all = [{list}];\nall.forEach(([, t], i) => {{ try {{ new Function('\"use strict\";return ' + t); console.log(i) }} catch {{}} }});\n")).unwrap();
    let out = Command::new("node").arg(&dir).output().unwrap();
    let _ = std::fs::remove_file(&dir);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let good: Vec<&String> = String::from_utf8_lossy(&out.stdout).lines().map(|l| &functions[l.parse::<usize>().unwrap()]).collect();
    assert!(good.len() > 7000, "{}", good.len());
    let mut source = String::from("const dead = () => { throw new Error('dead') };\nconst all = [\n");
    for f in &good {
        source.push_str(f);
        source.push_str(",\n");
    }
    source.push_str("];\nconst seen = new Map();\nconst show = v => typeof v === 'function' ? 'f:' + (() => { try { return String(v.call(o, 1)) } catch { return 'threw' } })() : Array.isArray(v) ? '[' + v.map(show) + ']' : v && typeof v === 'object' ? JSON.stringify(v) : typeof v + String(v);\nall.forEach((f, i) => { for (const b of [0, 1]) { let v; try { v = show(f(b)) } catch (e) { v = 'threw ' + (e instanceof Error ? e.constructor.name + e.message : show(e)) } console.log(i, v) } });\n");
    let (_, a, b) = bundle("grid", &source);
    if let Some((x, y)) = a.lines().zip(b.lines()).find(|(x, y)| x != y) {
        let i: usize = x.split(' ').next().unwrap().parse().unwrap();
        panic!("{}\nprints {x}, and bundled {y}", good[i]);
    }
    assert_eq!(a.lines().count(), b.lines().count());
}

fn serde(text: &str) -> String {
    format!("{text:?}").replace("\\'", "'")
}
