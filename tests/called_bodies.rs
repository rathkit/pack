//! A function that is called where it is written, and is more than a value, takes its arguments by name; where what it returns is returned, its body
//! is written in place of the call.

use rathkit_pack::minify::{Options, minify, verify};
use std::process::Command;

fn small(source: &str) -> String {
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    verify(source, &options).unwrap_or_else(|e| panic!("{source}: {e}"));
    minify(source, &options).unwrap().trim_end().to_string()
}

/// The bundle of `source`, looked at twice, and what both print.
fn bundle(name: &str, source: &str) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("rkp-called-bodies-{}-{name}", std::process::id()));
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
    let text = std::fs::read_to_string(dir.join("o.js")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(a, b, "{text}");
    (text, b)
}

#[test]
fn a_function_with_a_body_takes_its_arguments_by_name() {
    assert_eq!(small("export function run(a, b) { const r = ((x, y) => { for (;;) g(x); return h(y, x) })(a, b); return [r, r] }"), "export function run(e,t){let n=(()=>{for(;;)g(e);return h(t,e)})();return[n,n]}");
    // What changes a parameter would change the name outside.
    let kept = small("export function run(a) { const r = (x => { x = g(x); return h(x, x) })(a); return [r, r, a] }");
    assert!(kept.contains("(e=>") && kept.contains(")(e)"), "{kept}");
}

#[test]
fn a_name_that_stands_for_a_parameter_does_not_outlive_it() {
    // `self` is written as the parameter it is, and that is `this`.
    let out = small("function patch(w, x) { const self = w; if (x.a) return; x.b = function () { self.stop(); }; x.c = self.d; } export class C { constructor(options) { const x = options.x; patch(this, x); this.x = x; } }");
    assert!(out.contains("(this,"), "{out}");
}

#[test]
fn a_function_inside_does_not_take_the_name_of_an_argument() {
    // The names of `inner` are chosen after those of where it is called.
    let source = "function inner(list, k) { return list.map(m => { const line = m.line || 0; return t(k, line, m, line) }) } export function run(all) { return all.map((one, index) => h(index) + inner(one.list, index)) }";
    let out = small(source);
    assert!(!out.contains("inner"), "{out}");
}

#[test]
fn a_body_is_written_where_its_value_is_returned() {
    let head = "const log = x => { console.log(x); return x };\n";
    let (out, _) = bundle("return", &format!("{head}function f(p, q) {{ let r = log(p); if (r > 1) return q; log(q); return [p, r] }}\nexport function run(a, b) {{ log('run'); return f(a, b) }}\nlog(run(1, 2)); log(run(3, 4));"));
    assert!(!out.contains("})()"), "{out}");
    // What follows a call that may return nothing would run.
    let (out, printed) = bundle("falls", &format!("{head}function f(p) {{ if (log(p) > 1) {{ log('more'); return p }} log('less') }}\nexport function run(a) {{ switch (a) {{ case 1: case 5: return f(a); default: log('default') }} log('end') }}\nlog(run(1)); log(run(5)); log(run(2));"));
    assert!(out.contains("})()"), "{out}");
    assert_eq!(printed.matches("end").count(), 1);
}

#[test]
fn a_body_does_not_declare_a_parameter_of_the_function_around_it() {
    let source = "const log = x => { console.log(x); return x };\nfunction f(t) { let name = t.a, rest = log(t.b); if (name) return rest + name; log(rest); return name }\nlog([{ a: 1, b: 2 }, { a: 0, b: 3 }].map(t => f(t)).join());";
    bundle("parameter", source);
}

#[test]
fn a_call_that_became_a_part_of_an_expression_stays_a_call() {
    let out = small("export function run(a, b) { if (a.x) f(b); g(a); function f(p) { let q = p.q; if (q) h(q); for (const e of q) h(e) } }");
    assert!(out.contains("&&(()=>{"), "{out}");
}

/// The `;` of the statement after it stays, where the block around both is written without its braces.
#[test]
fn a_statement_after_the_body_keeps_its_end() {
    let out = small("export function run(a, b) { let r = ''; if (true) { ((x) => { r += g(x); x.k() })(a); if (a) { r += h(a); return k(r); const c = 1\n } } return r }");
    assert!(!out.contains("=>") && out.ends_with(",k(n)}return n}"), "{out}");
}

/// A `var` that is given its value where it is declared, and is read only after that, is a `let` of the block that the body becomes.
#[test]
fn a_body_with_vars_is_written_in_place() {
    let body = |code: &str| small(&format!("export function run(a, b) {{ log(a); return (() => {{ {code} }})() }}"));
    for code in ["var t = a.t; g(t); return t", "var i = -1, n = a.n; while (++i < n) g(i); return n", "if (a) for (var k in a) g(k); return b", "for (var i = 0; i < 3; i++) g(i); return b"] {
        let out = body(code);
        assert!(!out.contains("=>") && !out.contains("var "), "{code}: {out}");
    }
    // Read before it is declared or outside the loop, kept by a function of a loop, declared twice, or not given a value in a loop.
    for code in ["g(t); var t = 1; return t", "for (var i = 0; i < 3; i++) g(i); return i", "for (var i = 0; i < 3; i++) g(() => i); return b", "if (a) { var t = 1; g(t) } var t = 2; return t", "for (const e of a) { var t; g(t); t = e } return b", "if (a) { var t = 1 } return t"] {
        let out = body(code);
        assert!(out.contains("(()=>{"), "{code}: {out}");
    }
}

/// `return a ? b : (() => { .. })()` as `if (a) return b; ..`.
#[test]
fn a_body_after_a_conditional_is_written_in_place() {
    let out = small("export function run(a, b) { log(a); return a.x ? g(b) : a.y ? b : (() => { let t = a.t; g(t); for (const e of t) g(e); return t })() }");
    assert!(!out.contains("(()=>") && out.contains(".x)return g(") && out.contains(".y)return "), "{out}");
}

/// The branches of `!a ? b : c` were to be written the other way round.
#[test]
fn a_body_after_a_negated_conditional_is_written_in_place() {
    let out = small("export function run(a, b) { log(a); return !a.x ? [] : k(a, b) } function k(t, p) { let r = []; for (const e of t) r.push(p(e)); return r }");
    assert!(out.contains("if(!") && out.contains(".x)return[];{let "), "{out}");
}

/// What a function of one expression does, where nothing reads what the call gives.
#[test]
fn a_call_of_one_expression_is_that_expression_where_its_result_goes_nowhere() {
    let body = "(() => { a.p = b.q })()";
    for code in [format!("{body}; log(a)"), format!("log(b); b.x && {body}; log(a)"), format!("b.x ? {body} : log(b)"), format!("log(b), {body}, log(a)"), format!("if (b.x) {body}; else log(b)")] {
        let out = small(&format!("export function run(a, b) {{ {code} }}"));
        assert!(!out.contains("=>"), "{code}: {out}");
    }
    // Where it is read it is nothing, and not what the expression gives.
    for code in [format!("log({body})"), format!("return b.x && {body}"), format!("const t = b.x ? {body} : 1; log(t, t)"), format!("return log(b), {body}"), format!("if ({body} || b.x) log(a)")] {
        let out = small(&format!("export function run(a, b) {{ {code} }}"));
        assert!(out.contains("=>{"), "{code}: {out}");
    }
}

/// Every kind of body in every kind of place.
#[test]
fn every_body_in_every_place() {
    let bodies = [
        "let t = log(p); if (t) return t + q; log(q); return [p, q, t]", "if (log(p)) return q; log('m'); return p", "if (log(p)) return; log(q)", "if (log(p)) return q; log('f')", "for (let i = 0; i < 2; i++) { if (log(i + p)) return i + q } return q",
        "const l = []; for (let i = 0; i < 2; i++) l.push(() => [i, p, q]); return l.map(f => f()).join()", "const self = p; log(q); return () => [self, p, q].join()", "var t = p; log(q); var u = t + q; return [t, u]", "function g(a) { return a + p } log(g(q)); return g(1)",
        "try { if (log(p)) return q } finally { log('end') } return p", "log(p); log(q)", "let e = q, t = p, n = log(e); return [e, t, n].map(e => e + t).join()", "log(p); if (log(q)) return undefined; log('u'); return void 0", "p = log(q); return [p, q]", "return q; log(p)",
    ];
    let places = [
        "return CALL", "log('x'); return CALL", "if (log('i')) return CALL; log('after'); return 7", "switch (log('s')) { case 1: return CALL; case 0: log('zero'); return 8 } log('end'); return 9", "CALL; log('after'); return 7", "log('b'); CALL", "if (log('i')) CALL; else log('no'); log('after')", "if (log('i')) CALL; log('after')", "log('t') && CALL; log('after')", "if (log('i')) return; CALL", "if (log('i')) { return CALL } log('after'); return 7", "if (log('i')) { CALL } log('after')", "if (log('i')) { log('y') } else { return CALL } log('after')", "for (const e of [1, 2]) { CALL }", "if (log('i')) { log('y'); return CALL } return 7",
        "for (const e of ['g', 'h']) { if (log(e)) return CALL } log('end')", "return ['v', 'w'].map(e => CALL)", "const r = CALL; log('m'); return r", "return log('t') ? CALL : 4", "let e = log('q'); { let e = log('r'); log(e); return CALL }",
    ];
    let arguments = ["a, b", "b, a", "a, 's'", "a", "c, b", "d, b", "this, b"];
    let mut source = String::from("let n = 0; const log = x => { console.log(String(x)); return ++n % 3 }; const show = v => typeof v == 'function' ? 'fn' + v('z') : Array.isArray(v) ? v.map(show).join() : String(v);\n");
    let mut runs = String::new();
    let mut count = 0;
    for body in bodies {
        for place in places {
            for given in arguments {
                source.push_str(&format!("function f{count}(p, q) {{ {body} }}\nconst o{count} = {{ toString() {{ return 'O' }}, run(a, b) {{ let c = 'c'; c += a; {}; let d = 1 }} }};\n", place.replace("CALL", &format!("f{count}({given})"))));
                runs.push_str(&format!("for (const x of [1, 6]) try {{ console.log({count}, show(o{count}.run(x, 'B' + x))) }} catch (e) {{ console.log({count}, e.name) }}\n"));
                count += 1;
            }
        }
    }
    bundle("every", &(source + &runs));
}

#[test]
fn a_body_that_is_a_statement_takes_no_semicolon() {
    // A `;` after its `}` is a statement of its own, and an `else` after that belongs to nothing.
    let bodies = [
        "(function(x){r+=String(x);if(x)r+='i'\nreturn undefined\n})(a)",
        "(function(){let q=r+b;r+=q;r+=q+a;if(b)r+='i'})()",
        "(()=>{for(const c of 'ab'){r+=c;if(b)r+=a}})()",
        "(()=>{if(b)r+='p';else for(const c of 'ab')r+=c})()",
        "(()=>{try{r+=a.b.c}catch{r+='t'}})()",
    ];
    let around = ["@", "while(n-- >0)@", "if(b)@", "for(const z of [1,2])@", "do @\nwhile(n-- >0)"];
    let after = ["\n", ";", "\nvar w\n", ";var w;", "\nvar w=typeof a\nvar v=(true?b:a)\n", "\n;;\n", "\nif(false)r+='no'\n", "\nr+='after'\n"];
    let outer = ["if(a){$}else if(b)r+='k'", "if(a){{$}}else r+='k'", "if(a)if(b){$}else r+='j';else r+='k'", "if(a)for(let y=0;y<2;y++){$}else r+='k'", "if(false){$}else r+='k'", "a:{$}r+='k'", "switch(a){case 1:$;default:r+='k'}"];
    let mut source = String::from("const all = [];\n");
    for body in bodies {
        for place in around {
            for end in after {
                for all in outer {
                    let statement = all.replace('$', &format!("var n=2;{}{end}", place.replace('@', body)));
                    let one = format!("function(a,b){{var r='';{statement}\nreturn r}}");
                    small(&format!("export const f = {one}"));
                    source.push_str(&format!("all.push({one});\n"));
                }
            }
        }
    }
    source.push_str("for (const f of all) for (const a of [0, 1, 'x']) for (const b of [0, 2]) console.log(f(a, b));\n");
    bundle("semicolon", &source);
}
