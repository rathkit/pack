//! `--entry-names` names the file of an entry the same way with and without `--splitting`.

use std::process::Command;

fn project(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rkp-entry-names-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/main.ts"), "import { two } from './two';\nconsole.log(two);\n").unwrap();
    std::fs::write(dir.join("src/other.ts"), "console.log('other');\n").unwrap();
    std::fs::write(dir.join("src/two.ts"), "export const two = 2;\n").unwrap();
    dir
}

/// The names of the files `rkp bundle` writes to `out`.
fn built(dir: &std::path::Path, args: &[&str]) -> Vec<String> {
    let _ = std::fs::remove_dir_all(dir.join("out"));
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(dir).arg("bundle").args(args).args(["--outdir", "out"]).output().unwrap();
    assert!(run.status.success(), "{args:?}: {}", String::from_utf8_lossy(&run.stderr));
    let mut names: Vec<String> = std::fs::read_dir(dir.join("out")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

#[test]
fn one_entry_is_named_the_same_with_and_without_splitting() {
    let dir = project("one");
    for template in ["[name]", "[name]-[hash]", "app-[name]"] {
        let flag = format!("--entry-names={template}");
        let plain = built(&dir, &["src/main.ts", &flag]);
        let split = built(&dir, &["src/main.ts", &flag, "--splitting"]);
        assert_eq!(plain, split, "{template}");
        assert!(plain.iter().any(|n| n.ends_with(".js")) && !plain.contains(&"bundle.js".to_string()), "{template}: {plain:?}");
    }
    assert_eq!(built(&dir, &["src/main.ts", "--entry-names=[name]"]), ["main.js"]);
    assert_eq!(built(&dir, &["src/main.ts", "--entry-names=app-[name]"]), ["app-main.js"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn without_a_template_the_one_file_is_still_bundle_js() {
    let dir = project("default");
    assert_eq!(built(&dir, &["src/main.ts"]), ["bundle.js"]);
    assert_eq!(built(&dir, &["src/main.ts", "--chunk-names=[name]-[hash]"]), ["bundle.js"]);
    assert_eq!(built(&dir, &["src/main.ts", "--out-extension:.js=.mjs"]), ["bundle.mjs"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn several_entries_without_splitting_share_one_file_named_bundle() {
    let dir = project("several");
    assert_eq!(built(&dir, &["src/main.ts", "src/other.ts", "--entry-names=[name]-x"]), ["bundle-x.js"]);
    // With splitting each entry has its own file.
    assert_eq!(built(&dir, &["src/main.ts", "src/other.ts", "--entry-names=[name]-x", "--splitting"]).iter().filter(|n| n.ends_with("-x.js")).count(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_outfile_names_its_file_itself_and_a_list_of_formats_follows_the_template() {
    let dir = project("outfile");
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "src/main.ts", "--outfile", "o/app.js", "--entry-names=[name]-x"]).output().unwrap();
    assert!(run.status.success());
    assert!(dir.join("o/app.js").is_file());
    assert_eq!(built(&dir, &["src/main.ts", "--format", "esm,cjs", "--entry-names=[name]-v"]), ["main-v.cjs", "main-v.mjs"]);
    assert_eq!(built(&dir, &["src/main.ts", "--format", "esm,cjs"]), ["main.cjs", "main.mjs"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every file under `dir`, with `/` between folders.
fn tree(dir: &std::path::Path) -> Vec<String> {
    fn walk(dir: &std::path::Path, under: &str, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let name = format!("{under}{}", entry.file_name().to_string_lossy());
            if entry.path().is_dir() { walk(&entry.path(), &format!("{name}/"), out) } else { out.push(name) }
        }
    }
    let mut out = Vec::new();
    walk(dir, "", &mut out);
    out.sort();
    out
}

/// Folders in names: the files load one another, a sheet and `new URL` find the image, and a map its source, from the folder each is in.
#[test]
fn names_with_folders() {
    let dir = std::env::temp_dir().join(format!("rkp-entry-names-{}-folders", std::process::id()));
    std::fs::create_dir_all(dir.join("src/pages")).unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write("package.json", "{ \"type\": \"module\" }");
    write("src/shared.js", "export const shared = ['shared'].join();\n");
    write("src/lazy.js", "import './b.css';\nexport const lazy = 'lazy';\n");
    write("src/pages/home.js", "import './a.css';\nimport { existsSync } from 'node:fs';\nimport { shared } from '../shared.js';\nconsole.log(shared, existsSync(new URL('../logo.png', import.meta.url)));\nimport('../lazy.js').then((m) => console.log(m.lazy));\n");
    write("src/pages/about.js", "import { shared } from '../shared.js';\nconsole.log('about', shared);\n");
    write("src/pages/a.css", "p { background: url(../logo.png) }\n");
    write("src/b.css", "b { background: url(./logo.png) }\n");
    std::fs::write(dir.join("src/logo.png"), [0u8; 3000]).unwrap();
    let build = |out: &str, args: &[&str]| {
        let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "entries/pages/home=src/pages/home.js", "entries/pages/about=src/pages/about.js", "--external", "node:fs", "--outdir", out]).args(args).output().unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        tree(&dir.join(out))
    };
    // A named entry has its name with no template, in a file of its own.
    let plain = build("plain", &[]);
    assert!(plain.contains(&"entries/pages/home.js".to_string()) && plain.contains(&"entries/pages/about.js".to_string()), "{plain:?}");
    let files = build("out", &["--entry-names=app/[name].[hash]", "--chunk-names=app/chunks/[hash:12]", "--asset-names=app/assets/[name].[hash][extname]", "--sourcemap"]);
    let find = |start: &str, end: &str| files.iter().find(|n| n.starts_with(start) && n.ends_with(end)).unwrap_or_else(|| panic!("no {start}*{end} in {files:?}")).clone();
    let home = find("app/entries/pages/home.", ".js");
    let image = find("app/assets/logo.", ".png");
    assert!(files.iter().filter(|n| n.starts_with("app/chunks/") && n.ends_with(".js")).all(|n| n.len() == "app/chunks/".len() + 12 + 3), "{files:?}");
    let run = Command::new("node").current_dir(&dir).arg(format!("out/{home}")).output().expect("node starts");
    assert_eq!(String::from_utf8_lossy(&run.stdout), "shared true\nlazy\n", "{}", String::from_utf8_lossy(&run.stderr));
    let read = |name: &str| std::fs::read_to_string(dir.join("out").join(name)).unwrap();
    let logo = image.trim_start_matches("app/");
    assert!(read(&find("app/entries/pages/home.", ".css")).contains(&format!("url(../../{logo})")));
    assert!(read(&find("app/chunks/", ".css")).contains(&format!("url(../{logo})")));
    assert!(read(&format!("{home}.map")).contains("\"../../../../src/pages/home.js\""));
    assert!(read(&find("app/entries/pages/home.", ".css.map")).contains("\"../../../../src/pages/a.css\""));
    let _ = std::fs::remove_dir_all(&dir);
}
