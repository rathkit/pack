//! What is left of TypeScript once its types are out: no space where a cast or a modifier was, and no parentheses that only held a cast.

use std::process::Command;

#[test]
fn a_cast_or_a_modifier_leaves_nothing_behind() {
    let dir = std::env::temp_dir().join(format!("rkp-ts-leftovers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let main = r#"class Store {
  private items = new Map();
  readonly  name: string = 'store';
  public static count = 1;
}
const all = [...([1, 2] as number[]).map((n) => n + 1), ...([] satisfies never[])];
const sum = ([3] as const)[0];
function call(x: unknown) { return ([x] as any[]).length }
let f = (v: any) => v as string
const word = (all as any)instanceof Array
of(all)
export {}
;([4] as number[]).forEach((n) => console.log(n))
console.log(new Store().name, Store.count, all, sum, call(2), f('a'), word)
function of(x: unknown) { return x }
"#;
    std::fs::write(dir.join("main.ts"), main).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.ts", "--format=esm", "--outfile", "o.mjs", "--no-config"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let out = std::fs::read_to_string(dir.join("o.mjs")).unwrap();
    for gone in ["( [", "] )", "\t items", "static  ", "[1, 2] )", "v ;", "x] )"] {
        assert!(!out.contains(gone), "{gone:?} in {out}");
    }
    assert!(out.contains("...[1, 2].map(") && out.contains("= [3][0]") && out.contains("([x]).length"), "{out}");
    let node = Command::new("node").current_dir(&dir).arg("o.mjs").output().unwrap();
    assert!(node.status.success(), "{}\n{out}", String::from_utf8_lossy(&node.stderr));
    assert_eq!(String::from_utf8_lossy(&node.stdout), "4\nstore 1 [ 2, 3 ] 3 1 a true\n", "{out}");
}
