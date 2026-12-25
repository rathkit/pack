//! A block whose last statement is not written ends at the one before it: what closes a parenthesis goes there.

use rathkit_pack::minify::{Options, minify, verify};
use std::process::Command;

fn small(source: &str) -> String {
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    verify(source, &options).unwrap_or_else(|e| panic!("{source}: {e}"));
    minify(source, &options).unwrap().trim_end().to_string()
}

#[test]
fn a_parenthesis_is_closed_before_a_constant_nothing_reads() {
    let out = small("export function f(a,b){let r='';if(b)if(a){r+='x'}else{r+=b;const unused=typeof b;}r+='q';return r}");
    assert_eq!(out, "export function f(e,t){let n=\"\";t&&(e?n+=\"x\":n+=t);n+=\"q\";return n}");
}

/// Every branch that can end in something left out, in every statement around it: valid, and the same when run.
#[test]
fn every_dropped_end_in_every_place() {
    let kept = ["r+=b", "r+='p',r+=b", "if(b)r+='w'", "if(a)r+=1;else r+=2", "r+=b;r+=a", "r+=b\nr+=a"];
    let gone = ["", ";const v=typeof b;", "\nconst v=typeof b\n", ";const v=typeof b;let w=1;", ";;", ";function v(){}", ";class V{}", ";var v;", ";if(false)r+='no';", ";const v=(()=>1);"];
    let first = ["r+='x'", "{r+='x'}", "{r+='x';const u=typeof a;}", "{const u=1}"];
    let around = [
        "if(b)if(a)@else{$}",
        "if(b){if(a)@else{$}}",
        "if(!b)if(a)@else{$}",
        "if(a){if(b)if(a)@else{$}}else r+='k'",
        "if(a){if(b)if(a)@else{$}}else{var n=3;while(n-- >0)r+=n}",
        "if(b)@else if(a)@else{$}",
        "for(const z of [1,2])if(b)if(a)@else{$}",
        "if(b){$}",
        "if(a){if(b){$}}else r+='k'",
        "if(a)if(b)@else{if(a)@else{$}}",
        "if(b){$}else r+='k'",
        "if(b)for(const z of [1,2]){$}else r+='k'",
        "if(b)if(a){$}else r+='j';else r+='k'",
    ];
    let mut source = String::from("const all = [];\n");
    for one in kept {
        for end in gone {
            for start in first {
                for place in around {
                    let start = if start.starts_with('{') { start.to_string() } else { format!("{start};") };
                    let statement = place.replace('$', &format!("{one}{end}")).replace('@', &start);
                    let f = format!("function(a,b){{let r='';{statement}\nr+='q';return r}}");
                    small(&format!("export const f = {f}"));
                    source.push_str(&format!("all.push({f});\n"));
                }
            }
        }
    }
    source.push_str("for (const f of all) for (const a of [0, 1, 'x']) for (const b of [0, 2]) console.log(f(a, b));\n");
    let dir = std::env::temp_dir().join(format!("rkp-dropped-ends-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(dir.join("main.js"), source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--format=esm", "--minify", "--outfile", "o.js"]).env("RATHKIT_CACHE", "off").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let run = |f: &str| {
        let out = Command::new("node").current_dir(&dir).arg(f).output().unwrap();
        assert!(out.status.success(), "{f}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let (a, b) = (run("main.js"), run("o.js"));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(a == b, "the bundle does something else");
}
