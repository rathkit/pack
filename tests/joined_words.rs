//! Code that was minified before has no space between a word and what follows it (`return"a"===b?c:d`). Where Pack writes something else there, the two
//! words must not become one.

use std::process::Command;

const TYPED: &str = r#"import*as ns from"./other.ts";import*as all from"./all.ts";import{k}from"./other.ts";
enum E{A="x",B=2}
const no=process.env.NODE_ENV as string;
export const said:any[]=[];
const a=(x:any)=>{return"production"===process.env.NODE_ENV?new Date(x):new Error("dev")};
const b=(x:any)=>{return"production"!==process.env.NODE_ENV?x:typeof x};
const c=()=>{return"production"===process.env.NODE_ENV};
const d=(x:any)=>{switch(x){case"production"===process.env.NODE_ENV?typeof 1:0:return"number"}};
const e=(x:any)=>{if(x)throw"production"===process.env.NODE_ENV?new TypeError("t"):x;else"production"===process.env.NODE_ENV&&said.push("else")};
const f=(x:any)=>{for(const y of"production"===process.env.NODE_ENV?new Set<any>([x]):[])return y};
const g=function*(x:any){yield"production"===process.env.NODE_ENV?new Map([[x,1]]):0};
const h=()=>{return(ns).k+(all).ns.k};
const i=()=>{return(all).ns.k};
const j=()=>{return<any>E.B};
const l=(x:any)=>{return<any>x};
const m=(x:any)=>{for(const y of<any[]>x)return<string>y};
const n=(x:any)=>{return{...x,z:1}};
const o=(x:any)=>{if(x)return x?.w;else(said).push("o")};
const p=(x:number)=>{return(x)**2};
const q=(x:any)=>{return"production"===process.env.NODE_ENV?"development"===process.env.NODE_ENV?1:void x:2};
said.push(a(0).getTime(),b(1),c(),d("number"),f(5),[...g(1)][0].size,h(),i(),j(),l(7),m([8]),n({y:1}).z,o({w:9}),p(3),q(1)===undefined,k,typeof no);
o(0);e(0);try{e(1)}catch(x){said.push((x as Error).message)}
console.log(said.join());
"#;
const PLAIN: &str = r#"exports.a=function(x){return"production"===process.env.NODE_ENV?x:0};exports.b=function(x){if(x)return"production"!==process.env.NODE_ENV;else"production"===process.env.NODE_ENV&&x};
exports.c=()=>{for(const q of"production"===process.env.NODE_ENV?[1]:[2])return(require)("./d.cjs").d+q};console.log(exports.a(3),exports.b(1),exports.c());
"#;

#[test]
fn words_that_stood_apart_stay_apart() {
    let dir = std::env::temp_dir().join(format!("rkp-joined-words-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in [("main.ts", TYPED), ("other.ts", "export const k=1;"), ("all.ts", "export*as ns from\"./other.ts\";"), ("plain.cjs", PLAIN), ("d.cjs", "exports.d=4;")] {
        std::fs::write(dir.join(file), text).unwrap();
    }
    for (entry, wanted) in [("main.ts", "0,number,true,number,5,1,2,1,2,7,8,1,9,9,true,1,string,o,else,t\n"), ("plain.cjs", "3 false 5\n")] {
        for more in [&[][..], &["--minify"], &["--sourcemap"], &["--minify", "--sourcemap"], &["--target", "es2015"], &["--target", "es5"], &["--target", "es2015", "--minify"]] {
            let out = Command::new(env!("CARGO_BIN_EXE_rkp"))
                .current_dir(&dir)
                .args(["bundle", entry, "--format=cjs", "--outfile", "o.cjs", "--define", "process.env.NODE_ENV=\"production\""])
                .args(more)
                .env("RATHKIT_CACHE", "off")
                .output()
                .unwrap();
            assert!(out.status.success(), "{entry} {more:?}: {}", String::from_utf8_lossy(&out.stderr));
            let ran = Command::new("node").current_dir(&dir).arg("o.cjs").output().unwrap();
            let text = std::fs::read_to_string(dir.join("o.cjs")).unwrap();
            assert_eq!(String::from_utf8_lossy(&ran.stdout), wanted, "{entry} {more:?}: {}\n{text}", String::from_utf8_lossy(&ran.stderr));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
