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

/// What is left of `false || { a: 1 }` cannot start a statement or an arrow's body as it is: a `{` is a block there, a `function` a declaration.
#[test]
fn the_side_that_stays_is_still_an_expression_where_a_statement_starts() {
    let right = ["function(){return g()}", "function(){return g()}.name.length", "async function(){}.name.length", "class{static x=g()}", "class{static x=g()}.x", "{a:g()}", "{a:g(),b:2}.a", "[g()]", "g()"];
    let left = ["false||", "(false)||", "true&&", "null??", "(this&&this.h)||", "(void 0&&(void 0).h)||"];
    let place = ["@;", "F(()=>@);", "F(()=>{return @});", "F((x)=>{if(x)return @;return 1});", "F((x)=>{if(x){@}return 2});", "F((x)=>{x&&(@);return 3});", "@,g();", "var unused=@;", "F(()=>{let u=@;return 4});"];
    let mut source = String::from("let n = 0;\nconst g = () => (console.log('g', ++n), n);\nconst F = (f) => { for (const x of [0, 1]) { const v = f(x); console.log(typeof v === 'function' ? 'fn' : JSON.stringify(v)); } };\n");
    for p in place {
        for l in left {
            for r in right {
                source.push_str(&format!("{{{}}}\n", p.replace('@', &format!("{l}{r}"))));
            }
        }
    }
    let dir = std::env::temp_dir().join(format!("rkp-known-left-starts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.mjs"), &source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.mjs", "--format=esm", "--minify", "--outfile", "o.mjs"]).env("RATHKIT_CACHE", "off").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let run = |f: &str| {
        let out = Command::new("node").current_dir(&dir).arg(f).output().unwrap();
        assert!(out.status.success(), "{f}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let (a, b) = (run("main.mjs"), run("o.mjs"));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(a, b);
}
