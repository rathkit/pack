//! What a file says in its first comments about how its JSX is compiled.

use std::process::Command;

const RUNTIME: &str = "export const jsx = (t) => 'NAME ' + (typeof t === 'string' ? t : 'part');\nexport const jsxs = jsx;\nexport const Fragment = 'fragment';\n";

/// What the bundle of `main` prints, written plainly and minified, for a project with the runtimes of `react` and `other`.
fn printed(name: &str, file: &str, main: &str, arguments: &[&str]) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-jsx-comments-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for package in ["react", "other"] {
        let at = dir.join("node_modules").join(package);
        std::fs::create_dir_all(&at).unwrap();
        std::fs::write(at.join("package.json"), format!("{{\"name\":\"{package}\",\"type\":\"module\"}}")).unwrap();
        std::fs::write(at.join("jsx-runtime.js"), RUNTIME.replace("NAME", package)).unwrap();
    }
    std::fs::write(dir.join("h.ts"), "export const h = (t: string) => 'h ' + t;\nexport const F = 'F';\n").unwrap();
    std::fs::write(dir.join("plain.jsx"), "export const plain = <i />;\n").unwrap();
    std::fs::write(dir.join(file), main).unwrap();
    let mut prints = Vec::new();
    for more in [&[][..], &["--minify"][..]] {
        let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", file, "--outfile", "out.mjs"]).args(arguments).args(more).output().unwrap();
        assert!(run.status.success(), "{name}: {}", String::from_utf8_lossy(&run.stderr));
        let out = Command::new("node").current_dir(&dir).arg("out.mjs").output().unwrap();
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        prints.push(String::from_utf8_lossy(&out.stdout).trim().to_string());
    }
    assert_eq!(prints[0], prints[1], "{name}");
    let _ = std::fs::remove_dir_all(&dir);
    prints.remove(0)
}

#[test]
fn a_file_names_the_package_of_its_runtime() {
    let main = "/** @jsxImportSource other */\nimport { plain } from './plain.jsx';\nconsole.log(<b />, plain);\n";
    assert_eq!(printed("package", "main.jsx", main, &[]), "other b react i");
    // Whatever the project does, and after a directive.
    let main = "'use client';\n// a line\n/**\n * @jsxImportSource other\n */\nconsole.log(<b />, <></>);\n";
    assert_eq!(printed("package-classic", "main.jsx", main, &["--jsx", "classic"]), "other b other fragment");
}

#[test]
fn a_file_names_the_function_that_is_called() {
    let main = "/** @jsxRuntime classic @jsx h @jsxFrag F */\nimport { h, F } from './h';\nimport { plain } from './plain.jsx';\nconsole.log(<b />, <></>, plain);\n";
    // (In TypeScript an import that only JSX uses stays.)
    assert_eq!(printed("function", "main.tsx", main, &[]), "h b h F react i");
    let main = "/** @jsx h */\nimport { h } from './h';\nconsole.log(<b />);\n";
    assert_eq!(printed("function-alone", "main.tsx", main, &[]), "h b");
}

#[test]
fn only_comments_before_the_first_statement_count() {
    let main = "const text = '/** @jsx no */';\n/** @jsx no */\nconsole.log(<b />, text.length);\n";
    assert_eq!(printed("later", "main.jsx", main, &[]), "react b 14");
    let main = "/** @jsxRuntime automatic @jsx */\nconsole.log(<b />);\n";
    assert_eq!(printed("unfinished", "main.jsx", main, &["--jsx", "classic"]), "react b");
}
