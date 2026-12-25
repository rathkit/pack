//! `a || b`, `a && b` and `a ?? b` with a known `a`: one side is left out, whole and nothing more.

use std::process::Command;

#[test]
fn only_the_side_that_does_not_count_is_left_out() {
    let right = ["b", "(b)", "((b))", "(h)(b)", "((h))(b)", "((h)(b))", "((x)=>x)(b)", "(()=>b)()", "(function(){return b})()", "((x)=>[x])(b)[0]", "((h)(b),b)", "(b)+(b)", "(b).x", "[(b)]", "((x)=>({v:x}))(b).v"];
    let left = ["v", "(v)", "((v))", "z", "(z)", "'s'", "0", "(0)", "null", "u", "!(v)", "(v,z)"];
    let place = ["return @", "return (@)", "return [@]", "return [@,1]", "return [1,(@),2]", "return h(@)", "return h((@),2)", "if(@)return 1;return 2", "let r=(@);return [r,r]", "return {k:@,l:1}", "return (@)?1:2", "return [a,(@)][1]", "for(const q of [@])return q", "return `${@}`+1"];
    let mut source = String::from("const h = (...x) => x.join('-');\nconst all = [];\n");
    for op in ["||", "&&", "??"] {
        for l in left {
            for r in right {
                for p in place {
                    source.push_str(&format!("all.push(function(a,b){{let v='s',z=0,u;{}}});\n", p.replace('@', &format!("{l} {op} {r}"))));
                }
            }
        }
    }
    source.push_str("all.forEach((f, i) => { for (const b of [0, 'b', { x: 1 }]) console.log(i, JSON.stringify(f(1, b))) });\n");
    let dir = std::env::temp_dir().join(format!("rkp-known-left-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(dir.join("main.js"), &source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--format=esm", "--minify", "--outfile", "o.js"]).env("RATHKIT_CACHE", "off").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let run = |f: &str| {
        let out = Command::new("node").current_dir(&dir).arg(f).output().unwrap();
        assert!(out.status.success(), "{f}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let (a, b) = (run("main.js"), run("o.js"));
    let _ = std::fs::remove_dir_all(&dir);
    if let Some((x, y)) = a.lines().zip(b.lines()).find(|(x, y)| x != y) {
        let i: usize = x.split(' ').next().unwrap().parse().unwrap();
        panic!("{}\nprints {x}, and minified {y}", source.lines().nth(i + 2).unwrap());
    }
    assert_eq!(a.lines().count(), b.lines().count());
}
