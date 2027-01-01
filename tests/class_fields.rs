//! Class fields of TypeScript with `useDefineForClassFields: false`, or with a `target` older than es2022: assigned in the constructor, after
//! the parameter properties, for every target. And what the default import of an external module is.

use std::path::{Path, PathBuf};
use std::process::Command;

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rkp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn prints(dir: &Path, file: &str, args: &[&str]) -> String {
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(dir).args(["bundle", file, "--format=cjs", "--outfile", "o.cjs"]).args(args).env("RATHKIT_CACHE", "off").output().unwrap();
    assert!(run.status.success(), "{file} {args:?}: {}", String::from_utf8_lossy(&run.stderr));
    let ran = Command::new("node").current_dir(dir).arg("o.cjs").output().unwrap();
    assert!(ran.status.success(), "{file} {args:?}: {}\n{}", String::from_utf8_lossy(&ran.stderr), std::fs::read_to_string(dir.join("o.cjs")).unwrap());
    String::from_utf8_lossy(&ran.stdout).trim().to_string()
}

const CLASSES: &str = r#"
const log: string[] = [];
class Base { set x(v: number) { log.push("set " + v) } get x() { return 7 } static set s(v: number) { log.push("static " + v) } }
class A extends Base {
  x = 1; y?: number; static s = 2; static t?: number; #p = this.x; z = this.b + 1; ["q r"] = (1, 2); static #h = 3; fn = () => this.#p;
  constructor(private b: number, c = 1) { super(); log.push("body " + this.z) }
  static h() { return A.#h }
}
const a = new A(4);
log.push(Object.keys(a).join(), String("y" in a), a.fn() + "", A.h() + "", Object.keys(A).join());
const E = class { n = class {}; 3 = 4; k: string; constructor(public m = 5) {} };
log.push(Object.keys(new E()).join());
class D extends A { w = this.z }
log.push(new D(1).w + "");
console.log(log.join("|"));
"#;
const ASSIGNED: &str = "static 2|set 1|body 5|b,z,q r,fn|false|7|3||3,m,n|set 1|body 2|2";

#[test]
fn fields_are_assigned_where_typescript_does() {
    let dir = folder("class-fields");
    std::fs::write(dir.join("a.ts"), CLASSES).unwrap();
    for target in ["esnext", "es2021", "es2015", "es5"] {
        for more in [&[][..], &["--minify"]] {
            for raw in [r#"{"compilerOptions":{"target":"es2021"}}"#, r#"{"compilerOptions":{"target":"esnext","useDefineForClassFields":false}}"#] {
                let args = [&["--target", target, "--tsconfig-raw", raw], more].concat();
                assert_eq!(prints(&dir, "a.ts", &args), ASSIGNED, "{args:?}");
            }
        }
    }
    // A definition, where it says so and where nothing is said.
    std::fs::write(dir.join("b.ts"), "class B { set x(v: number) {} } class A extends B { x = 1; y?: number } console.log(Object.keys(new A()).join());").unwrap();
    for raw in ["{}", r#"{"compilerOptions":{"target":"es2022"}}"#, r#"{"compilerOptions":{"target":"es2015","useDefineForClassFields":true}}"#] {
        for target in ["esnext", "es2015", "es5"] {
            assert_eq!(prints(&dir, "b.ts", &["--target", target, "--tsconfig-raw", raw]), "x,y", "{raw} {target}");
        }
    }
    // A JavaScript file means what it says.
    std::fs::write(dir.join("c.js"), "class A { x = 1; y } console.log(Object.keys(new A()).join());").unwrap();
    assert_eq!(prints(&dir, "c.js", &["--tsconfig-raw", r#"{"compilerOptions":{"target":"es2021"}}"#]), "x,y");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_decorator_sees_the_assignment() {
    let dir = folder("class-fields-decorated");
    std::fs::write(
        dir.join("a.ts"),
        r#"const log: string[] = [];
const watched = (target: any, key: string) => Object.defineProperty(target, key, { set(v) { log.push(key + "=" + v) }, get: () => 9, configurable: true });
class Service { constructor(readonly url: string) {} }
class A { @watched count = 1; @watched empty?: number; plain = this.service.url; constructor(private service: Service) {} }
log.push(new A(new Service("/x")).plain); console.log(log.join());"#,
    )
    .unwrap();
    let raw = r#"{"compilerOptions":{"target":"es2021","experimentalDecorators":true}}"#;
    for more in [&[][..], &["--minify"], &["--target", "es2021"]] {
        assert_eq!(prints(&dir, "a.ts", &[&["--tsconfig-raw", raw], more].concat()), "count=1,/x", "{more:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn decorated_classes_below_the_top_level() {
    let dir = folder("decorated-below");
    std::fs::write(
        dir.join("a.ts"),
        r#"import fs = require("fs");
const log: string[] = [String(!!fs.readFileSync)];
const d = (target: any, key: string) => { log.push(typeof target + key) }, whole = (c: any) => class extends c { more = 1 } as any, p = (_: any, key: string, at: number) => { log.push(key + at) };
@whole class Top { @d x = 1; @d static s() {} m(@p a: number) {} }
namespace N { @whole class Own { @d y = 2 } export const In = Own; }
function make() { @whole class Inner { @d z = 3 } return new Inner() }
console.log(JSON.stringify([new Top(), new N.In(), make()]), log.join());
export = 1;"#,
    )
    .unwrap();
    for target in ["es2022", "es2021"] {
        let raw = format!(r#"{{"compilerOptions":{{"target":"{target}","experimentalDecorators":true}}}}"#);
        for more in [&[][..], &["--minify"]] {
            assert_eq!(prints(&dir, "a.ts", &[&["--tsconfig-raw", &raw], more].concat()), r#"[{"x":1,"more":1},{"y":2,"more":1},{"z":3,"more":1}] true,objectx,m0,functions,objecty,objectz"#, "{target} {more:?}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_parameter_does_not_hide_what_a_field_reads() {
    let dir = folder("class-fields-hidden");
    std::fs::write(dir.join("a.ts"), "const foo = 1; class A { v = foo; #w = this.v; get w() { return this.#w } constructor(foo: string) { console.log(this.v, this.w, foo) } } new A('p');").unwrap();
    for more in [&[][..], &["--minify"]] {
        assert_eq!(prints(&dir, "a.ts", &[&["--tsconfig-raw", r#"{"compilerOptions":{"target":"es2021"}}"#], more].concat()), "1 1 p");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_parameter_property_of_an_es5_class_is_on_the_object() {
    let dir = folder("es5-properties");
    std::fs::write(dir.join("a.ts"), "class P { constructor(public z: number) {} } class A extends P { constructor(private a: number) { super(a + 1); console.log(this.a, this.z, Object.keys(this).join()) } } new A(1)").unwrap();
    for more in [&[][..], &["--minify"]] {
        assert_eq!(prints(&dir, "a.ts", &[&["--target", "es5", "--tsconfig-raw", "{}"], more].concat()), "1 2 z,a");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_default_of_an_external_module() {
    let dir = folder("external-default");
    std::fs::create_dir_all(dir.join("node_modules/x")).unwrap();
    std::fs::write(dir.join("node_modules/x/index.js"), "exports.__esModule = true; exports.default = 'its default'; exports.b = 2;").unwrap();
    std::fs::write(dir.join("node_modules/x/package.json"), r#"{"name":"x","main":"index.js"}"#).unwrap();
    std::fs::write(dir.join("package.json"), "{}").unwrap();
    for file in ["a.js", "a.mjs"] {
        std::fs::write(dir.join(file), "import x, { b } from 'x'; import * as all from 'x'; console.log(typeof x, b, typeof all.default);").unwrap();
    }
    for (file, interop, want) in [
        ("a.js", None, "string 2 string"),
        ("a.mjs", None, "object 2 object"),
        ("a.js", Some("default"), "object 2 object"),
        ("a.mjs", Some("compat"), "string 2 string"),
    ] {
        let mut args = vec!["--external", "x"];
        args.extend(interop.map(|mode| ["--interop", mode]).into_iter().flatten());
        assert_eq!(prints(&dir, file, &args), want, "{file} {interop:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
