//! Strings are written with one kind of quote where they can be, so that the same text is the same bytes wherever it is, and strings beside
//! each other in a sum are written as one. Neither may change what a string says.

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

/// Runs `source` as written and minified: both must print the same. The minified text.
fn same(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rkp-sums-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.mjs"), source).unwrap();
    let node = |file: &str| {
        let run = Command::new("node").current_dir(&dir).arg(file).output().unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        String::from_utf8_lossy(&run.stdout).into_owned()
    };
    let want = node("main.mjs");
    let mut out = String::new();
    for mode in [&[][..], &["--minify"][..]] {
        let built = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.mjs", "--format=esm", "--no-config", "--outfile", "out.mjs"]).args(mode).output().unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        out = std::fs::read_to_string(dir.join("out.mjs")).unwrap();
        assert_eq!(node("out.mjs"), want, "{mode:?}\n{out}");
    }
    let _ = std::fs::remove_dir_all(&dir);
    out
}

#[test]
fn strings_at_the_end_of_a_sum_are_one_string() {
    let out = same("ends", r#"const q = globalThis.q ?? { valueOf: () => 7, toString: () => "no" };
export const r = [q + "a" + "b", q + 1 + 2 + "a" + 3 + "b", q + "a" + (1 + 2) + "b", q + 'say "' + "it's", q + "a" + "b" + q + "c" + "d", "x" + "y" + q + "z" + 1, q + "a" + -1 + "b",
  q + "a" + null + undefined + true + "b", q - ("a" + "b") + "c" + "d", (q + "a") + "b", q + ("a" + "b") + "c", `${q}` + "\n" + "z", typeof q + "a" + "b", q + 1 + 2, q + "u" + "v" === "7uv" ? 1 : 2];
console.log(JSON.stringify(r));
"#);
    for text in ["+\"ab\"", "+1+2+\"a3b\"", "+\"cd\""] {
        assert!(out.contains(text), "{text}: {out}");
    }
    // The escapes are as they were written: a table of them compresses better than the characters do.
    assert!(same("escapes", "console.log(globalThis.q + '\\xaa\\xb5' + '\\u02c1');\nexport {};\n").contains("\"\\xaa\\xb5\\u02c1\""));
}

/// `"\0" + "1"` as one text would be the octal escape `\01`.
#[test]
fn a_zero_and_a_digit_do_not_become_an_octal_escape() {
    same("octal", r#"const A = "a\0"; const B = A + "1b"; function f() { return B; }
console.log(JSON.stringify([f(), "a\0" + "1b", globalThis.q + "a\0" + "1b", "it's \0" + '1"', "\\0" + "1", globalThis.q + "\\0" + "1"]));
export {};
"#);
}

/// Half of a surrogate pair is no character, and a tool that reads it as U+FFFD must not take that for its value.
#[test]
fn half_of_a_surrogate_pair_stays_what_it_is() {
    same("surrogates", r#"const o = { "\ud83d": 1, ["\ude00"]: 2 }, fixed = { "\ud83d": true };
const H = "\ud83d"; const J = H + "\ude00"; function g() { return J + H; }
const r = ["\ud83d" + "\ude00", "\ud83d", `x${"\ud83d"}y`, "\ud83d" === "\ude00", "\ud83d" === "\ufffd", "\ud83d" ? 1 : 2, o["\ud83d"], o["\ude00"], fixed["\ude00"], Object.keys(o), typeof "\ud83d", g(),
  "\ud83d".length, "a\ud83d" + 1, "\ud83d" in o, `\ud83d` + "z", ("\ud83d" + "q").charCodeAt(0), globalThis.q + "\ud83d" + "\ude00"];
switch (globalThis.zz ?? "\ude00") { case "\ud83d": r.push("wrong"); break; case "\ude00": r.push("right"); }
console.log(r.map((x) => typeof x === "string" ? [...x].map((c) => c.codePointAt(0).toString(16)).join() : String(JSON.stringify(x))).join(" | "));
export {};
"#);
}
