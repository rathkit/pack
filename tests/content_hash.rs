//! A name with a `[hash]` is one of what is in the file: when a file, or a file it loads, changes, so does its name.

use std::collections::BTreeMap;
use std::process::Command;

struct Project(std::path::PathBuf);

impl Project {
    fn new(name: &str, files: &[(&str, &str)]) -> Project {
        let dir = std::env::temp_dir().join(format!("rkp-content-hash-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let project = Project(dir);
        project.write("package.json", "{ \"type\": \"module\" }");
        for (file, text) in files {
            project.write(file, text);
        }
        project
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.0.join(file), text).unwrap();
    }

    /// The files of a build, by name.
    fn build(&self, args: &[&str]) -> BTreeMap<String, String> {
        let _ = std::fs::remove_dir_all(self.0.join("out"));
        let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&self.0).arg("bundle").args(args).args(["--splitting", "--outdir", "out", "--entry-names=[name]-[hash]", "--chunk-names=[name]-[hash]"]).output().unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        let files: BTreeMap<String, String> = std::fs::read_dir(self.0.join("out")).unwrap().map(|e| e.unwrap().path()).map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&p).unwrap())).collect();
        for (name, text) in &files {
            assert!(!name.contains('~') && !text.contains("!~"), "{name}: {text}");
        }
        files
    }

    fn run(&self, entry: &str, files: &BTreeMap<String, String>) -> String {
        let file = files.keys().find(|n| n.starts_with(entry) && n.ends_with(".js")).unwrap();
        let run = Command::new("node").arg(self.0.join("out").join(file)).output().expect("node starts");
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        String::from_utf8_lossy(&run.stdout).into_owned()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Files of the same name in two builds have the same text.
fn assert_cacheable(before: &BTreeMap<String, String>, after: &BTreeMap<String, String>) {
    for (name, text) in before {
        if let Some(other) = after.get(name) {
            assert_eq!(text, other, "{name} has another text and the same name");
        }
    }
}

#[test]
fn a_file_that_exports_more_has_another_name() {
    let project = Project::new("exports", &[("shared.js", "export const a = () => console.log('A'); export const b = () => console.log('B');\n"), ("one.js", "import { a } from './shared.js'; a();\n"), ("two.js", "import { a } from './shared.js'; a(); a();\n"), ("alone.js", "console.log('alone');\n")]);
    for flags in [&["one.js", "two.js", "alone.js"][..], &["one.js", "two.js", "alone.js", "--minify"], &["one.js", "two.js", "alone.js", "--sourcemap"], &["one.js", "two.js", "alone.js", "--sourcemap=inline", "--minify"]] {
        project.write("two.js", "import { a } from './shared.js'; a(); a();\n");
        let before = project.build(flags);
        assert_eq!(before, project.build(flags));
        project.write("two.js", "import { a, b } from './shared.js'; a(); b();\n");
        let after = project.build(flags);
        assert_cacheable(&before, &after);
        // The file nothing changed for keeps its name; those that load the shared one have new ones with it.
        let kept = |start: &str| before.keys().filter(|n| n.starts_with(start) && n.ends_with(".js")).all(|n| after.contains_key(n));
        assert!(kept("alone") && !kept("one") && !kept("two") && !kept("chunk"), "{:?} {:?}", before.keys(), after.keys());
        assert_eq!(project.run("two", &after), "A\nB\n");
    }
}

#[test]
fn a_changed_sheet_has_another_name() {
    let project = Project::new("sheet", &[("page.js", "import './page.css'; console.log('page'); import('./lazy.js');\n"), ("lazy.js", "import './lazy.css'; console.log('lazy');\n"), ("page.css", "p { color: red }\n"), ("lazy.css", "b { color: red }\n")]);
    let before = project.build(&["page.js"]);
    project.write("lazy.css", "b { color: blue }\n");
    let after = project.build(&["page.js"]);
    assert_cacheable(&before, &after);
    let sheets = |files: &BTreeMap<String, String>| files.keys().filter(|n| n.ends_with(".css")).cloned().collect::<Vec<_>>();
    assert_eq!(sheets(&after).len(), 2);
    assert_ne!(sheets(&before), sheets(&after));
}

/// Lazy files that load each other: a change in any of them changes the names of all, and they still find each other. Two files of the same text
/// are two files.
#[test]
fn files_in_a_circle_and_twins() {
    let project = Project::new("circle", &[
        ("main.js", "const a = await import('./a.js'); console.log(await a.go(3)); await import('./x.js'); await import('./y.js'); console.log(globalThis.count);\n"),
        ("a.js", "export const go = async (n) => (n ? (await import('./b.js')).go(n - 1) : 'end a');\n"),
        ("b.js", "export const go = async (n) => (n ? (await import('./c.js')).go(n - 1) : 'end b');\n"),
        ("c.js", "export const go = async (n) => (n ? (await import('./a.js')).go(n - 1) : 'end c');\n"),
        ("x.js", "globalThis.count = (globalThis.count ?? 0) + 1;\n"),
        ("y.js", "globalThis.count = (globalThis.count ?? 0) + 1;\n"),
    ]);
    let before = project.build(&["main.js", "--minify"]);
    assert_eq!(project.run("main", &before), "end a\n2\n");
    for file in ["a", "b", "c"] {
        let text = std::fs::read_to_string(project.0.join(format!("{file}.js"))).unwrap();
        project.write(&format!("{file}.js"), &text.replace("end", "END"));
        let after = project.build(&["main.js", "--minify"]);
        assert_cacheable(&before, &after);
        for start in ["main-", "a-", "b-", "c-"] {
            assert!(before.keys().filter(|n| n.starts_with(start)).all(|n| !after.contains_key(n)), "{file} changed, {start} did not: {:?}", after.keys());
        }
        project.write(&format!("{file}.js"), &text);
    }
}
