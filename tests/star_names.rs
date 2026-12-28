//! `export *` of a module whose names only the running program knows (a CommonJS module, one outside the bundle), and the CommonJS modules that
//! a lazily started module imports: what the bundle prints is what Node prints.

use std::process::Command;

const COMMONJS: &str = "console.log('c runs');\nexports.fromCommonJs = 1;\nObject.defineProperty(exports, 'defined', { enumerable: true, value: 2 });\n";
const STAR: &str = "export * from './c.cjs';\nexport * from 'node:path';\nexport const own = 3;\nconsole.log('star runs');\n";

/// Builds `main.mjs` with each set of flags and compares with Node.
fn same_as_node(case: &str, files: &[(&str, &str)], flags: &[&[&str]]) {
    let dir = std::env::temp_dir().join(format!("rkp-star-{}-{case}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap();
    }
    let run = |f: &str| {
        let out = Command::new("node").current_dir(&dir).arg(f).output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    };
    let expected = run("main.mjs");
    for (i, extra) in flags.iter().enumerate() {
        let ext = if extra.contains(&"--format=cjs") { "cjs" } else { "mjs" };
        let to = format!("out{i}");
        let pack = Command::new(env!("CARGO_BIN_EXE_rkp"))
            .current_dir(&dir)
            .args(["bundle", "main.mjs", "--platform=node", "--outdir", &to])
            .arg(format!("--out-extension:.js=.{ext}"))
            .args(*extra)
            .output()
            .unwrap();
        assert!(pack.status.success(), "{}", String::from_utf8_lossy(&pack.stderr));
        let names: Vec<String> = std::fs::read_dir(dir.join(&to)).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        let entry = names.iter().find(|n| n.starts_with("main.") || n.starts_with("bundle.")).unwrap_or_else(|| panic!("{names:?}"));
        assert_eq!(expected, run(&format!("{to}/{entry}")), "{case} {extra:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

const ESM: &[&[&str]] = &[&["--format=esm"], &["--format=esm", "--minify"], &["--format=esm", "--splitting"], &["--format=esm", "--splitting", "--minify"]];
const ALL: &[&[&str]] = &[&["--format=esm"], &["--format=esm", "--minify"], &["--format=esm", "--splitting"], &["--format=cjs"], &["--format=cjs", "--minify"]];

// (Node finds only some ways of writing a name, which these files keep to. It also lists the CommonJS module's `module.exports` as a name.)
const SHOW: &str = "const show = (n) => console.log(n.fromCommonJs, n.defined, typeof n.join, n.own, Object.keys(n).filter((k) => k != 'module.exports').sort().join());\n";

#[test]
fn a_namespace_has_the_names_only_the_program_knows() {
    let main = format!("import * as star from './outer.mjs';\n{SHOW}show(star);\n");
    same_as_node("namespace", &[("c.cjs", COMMONJS), ("star.mjs", STAR), ("outer.mjs", "export * from './star.mjs';\n"), ("main.mjs", &main)], ALL);
}

#[test]
fn an_imported_module_has_them_and_runs_in_its_turn() {
    let main = format!("console.log('start');\n{SHOW}show(await import('./star.mjs'));\n");
    same_as_node("import", &[("c.cjs", COMMONJS), ("star.mjs", STAR), ("main.mjs", &main)], ESM);
}

#[test]
fn a_lazy_module_runs_the_commonjs_modules_it_imports() {
    let lazy = "import './first.cjs';\nimport { x } from './barrel.mjs';\nimport { late } from './late.cjs';\nconsole.log('lazy runs', x);\nexport const read = () => late;\n";
    let files = [
        ("first.cjs", "console.log('first runs');\n"),
        ("late.cjs", "console.log('late runs');\nexports.late = 1;\n"),
        ("c.cjs", COMMONJS),
        ("x.mjs", "console.log('x runs');\nexport const x = 5;\n"),
        ("barrel.mjs", "export * from './x.mjs';\nexport * from './c.cjs';\n"),
        ("lazy.mjs", lazy),
        ("main.mjs", "console.log('start');\nconst n = await import('./lazy.mjs');\nconsole.log('loaded', n.read());\n"),
    ];
    same_as_node("lazy", &files, ESM);
}

#[test]
fn an_entry_passes_the_names_on() {
    let dir = std::env::temp_dir().join(format!("rkp-star-entry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write("c.cjs", COMMONJS);
    write("listed.cjs", "const listed = 4;\nmodule.exports = { listed, ...require('./c.cjs') };\n");
    write("typescript.cjs", "const __exportStar = (m, e) => { for (const k in m) e[k] = m[k]; };\n__exportStar(require('./listed.cjs'), exports);\n");
    write("entry.mjs", "export * from './typescript.cjs';\nexport * from 'node:path';\nexport const own = 3;\n");
    let read = "console.log(m.listed, m.fromCommonJs, m.defined, typeof m.join, m.own);";
    write("node.mjs", &format!("import * as m from './entry.mjs';\n{read}\n"));
    write("esm.mjs", &format!("import * as m from './o.mjs';\n{read}\n"));
    write("cjs.cjs", &format!("const m = require('./o.cjs');\n{read}\n"));
    for (format, to) in [("esm", "o.mjs"), ("cjs", "o.cjs")] {
        let pack = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "entry.mjs", "--platform=node", "--format", format, "--outfile", to]).output().unwrap();
        assert!(pack.status.success(), "{}", String::from_utf8_lossy(&pack.stderr));
    }
    let run = |f: &str| String::from_utf8_lossy(&Command::new("node").current_dir(&dir).arg(f).output().unwrap().stdout).to_string();
    let expected = run("node.mjs");
    assert_eq!(expected, "c runs\n4 1 2 function 3\n");
    assert_eq!(expected, run("esm.mjs"));
    assert_eq!(expected, run("cjs.cjs"));
    let _ = std::fs::remove_dir_all(&dir);
}
