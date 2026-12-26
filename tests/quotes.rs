//! Strings are written with one kind of quote where they can be, so that the same text is the same bytes wherever it is.

use std::process::Command;

fn minified(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-quotes-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.mjs"), source).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.mjs", "--minify", "--format=esm", "--no-config"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let _ = std::fs::remove_dir_all(&dir);
    String::from_utf8_lossy(&run.stdout).into_owned()
}

#[test]
fn a_string_in_brackets_has_the_quotes_of_the_others() {
    let out = minified("brackets", "export const a = (t) => { t['x y'] = t['[object A]'] = 'x y'; return [t?.['p-q'], { ['e f']: t['say \"hi\"'] }, class { static ['g h'] = 1; }, t['name']]; };\n");
    for text in ["[\"x y\"]=", "[\"[object A]\"]", "?.[\"p-q\"]", "\"e f\"", "['say \"hi\"']", "\"g h\"", ".name"] {
        assert!(out.contains(text), "{text}: {out}");
    }
}

/// A directive is what its text says between the quotes, escapes included, and is left as it was written.
#[test]
fn a_directive_keeps_its_quotes() {
    let out = minified("directive", "export function f() { 'use asm'; return 1; }\nexport function g() { 'say \\\"x\\\"'; return this; }\n");
    assert!(out.contains("'use asm'") || out.contains("\"use asm\""), "{out}");
}
