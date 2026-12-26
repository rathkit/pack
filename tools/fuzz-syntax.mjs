#!/usr/bin/env node
// Differential fuzzing of --minify (its syntax rewrites in particular): random programs built
// from the constructs the rewrites touch (booleans, undefined, odd number spellings, quoted keys,
// bracket access, `new`, braces and the dangling else, declaration runs, arrows with one return,
// literal conditions, line breaks standing for semicolons) are run as they are and minified,
// and must print the same.
//
//   node tools/fuzz-syntax.mjs [--seed N] [--programs N] [--keep]
import { spawnSync } from "node:child_process";
import { mkdtempSync, writeFileSync, rmSync, existsSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { tmpdir } from "node:os";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const bin = process.env.RATHKIT_PACK_BIN ?? join(root, "target", "release", "rkp");
if (!existsSync(bin)) {
  console.error(`${bin} does not exist: build it (cargo build --release) or set RATHKIT_PACK_BIN`);
  process.exit(2);
}
const arg = (name, fallback) => {
  const i = process.argv.indexOf(name);
  return i < 0 ? fallback : Number(process.argv[i + 1]);
};
let state = arg("--seed", 1) >>> 0 || 1;
const rand = (n) => {
  state ^= state << 13;
  state >>>= 0;
  state ^= state >>> 17;
  state ^= state << 5;
  state >>>= 0;
  return state % n;
};
const pick = (list) => list[rand(list.length)];
const chance = (n) => rand(n) === 0;

const numbers = ["0", "1", "2", "10", "100", "1000", "1.0", "0.5", ".5", "5.", "0x10", "0b11", "0o7", "1e3", "1_000", "2.50", "0.00015", "120000", "1.5e3"];
const strings = ['"a"', "'b'", '"it\'s"', "'say \"hi\"'", '""'];
const keys = ["k", "m", "if", "x-y", "7", "class"];

function expr(scope, depth) {
  const leaf = () =>
    pick([
      () => pick(["true", "false", "undefined", "null", "void 0"]),
      () => pick(numbers),
      () => pick(strings),
      () => (scope.length ? pick(scope) : "1"),
      () => (scope.length ? pick(scope) : "2"),
    ])();
  if (depth <= 0) return leaf();
  const sub = () => expr(scope, depth - 1);
  return pick([
    leaf,
    () => `(${sub()} + ${sub()})`,
    () => `(${sub()} === ${sub()})`,
    () => `(${sub()} ?? ${sub()})`,
    () => `(${sub()} || ${sub()})`,
    () => `(${sub()} && ${sub()})`,
    () => `(!${sub()})`,
    () => `typeof ${sub()}`,
    () => `(${pick(["true", "false", sub()])} ? ${sub()} : ${sub()})`,
    () => `({ ${chance(2) ? '"k"' : "k"}: ${sub()}, ${pick(['"m"', "m", '"x-y"', '"if"', "7", '"7"'])}: ${sub()} })`,
    () => `({ k: ${sub()}, m: ${sub()} })[${pick(['"k"', '"m"', "'k'"])}]`,
    () => `({ k: ${sub()}, "m": ${sub()} }).${pick(["k", "m"])}`,
    () => `(${sub()})?.[${pick(['"toString"', '"length"'])}]`,
    () => `new C(${sub()})${pick(["", "", ".v", ".get()"])}`,
    () => `(new C(${sub()})).v`,
    () => `String(${pick(["true", "false", "undefined"])}.toString?.())`,
    () => `(${pick(["", "async "]) === "" ? "" : ""}(x) => { return ${expr([...scope, "x"], depth - 1)}; })(${sub()})`,
    () => `((x) => { return { v: x }; })(${sub()}).v`,
    () => `((x, y) => { return x, y; })(${sub()}, ${sub()})`,
    () => `[${sub()}, ${sub()}]`,
    () => `\`t\${${sub()}}\``,
    () => `(${pick(numbers)}).toString()`,
  ])();
}

let counter = 0;
function statement(scope, depth, inLoop) {
  const name = () => `v${counter++}`;
  const sub = (d = 2) => expr(scope, d);
  const terminated = (text) => (chance(3) ? text + "\n" : text + ";");
  const choices = [
    () => {
      const n = name();
      const kind = pick(["var", "let", "const"]);
      scope.push(n);
      return terminated(`${kind} ${n} = ${sub()}`);
    },
    () => terminated(`r += String(${sub()})`),
    () => terminated(`r += String(${sub()}) + ","`),
    () => `return ${sub()};`,
    () => `return ${pick(["undefined", "void 0", sub()])};`,
    // A value made and returned at once is returned where it is made, and what makes it is not left out as unread.
    () => {
      const n = name();
      return `${pick(["var", "let", "const"])} ${n} = ${pick(["{ k: a, m: () => b }", "[a, b]", "{ k: () => a }", "{ k: a }"])};\n  return ${n};`;
    },
    // A call that becomes the object of what `new` is applied to: `new (f().K)()`, never `new f().K()`.
    () => {
      const n = name();
      const made = name();
      return `const ${n} = ${pick(["mk(a)", "mk(b)", "(r += 'n', mk(a))"])};\n  const ${made} = new ${pick([`${n}.K`, `${n}.L.K`, `(${n}.L).K`])}();\n  r += String(${made}.v);`;
    },
    // A value that starts like a declaration, read at the start of a statement (`if (!n) f()` is `n || f()`).
    () => {
      const n = name();
      return `${pick(["const", "let", "var"])} ${n} = ${pick(["(function () { return b; }(1))", "({ k: a }).k", "(class { static n = 4; }).n", "(function () { return a; })()", "(async function () { return 1; }).length"])};\n  if (${pick(["!", "", "!!"])}${n}) r += 'z'${pick([";", "\n"])}`;
    },
    // A value that is made, then read once by the statement after it (what the minifier writes where it is read): the order of what
    // happens must stay, whether the read is first, after an effect, behind a short circuit, a callee, a method, or a getter.
    () => {
      const n = name();
      const make = pick([sub(1), "a", "b", "(r += 'm', 1)", "[a, b]", "{ k: a }", "`t${a}`", "r.length", "({ get g() { r += 'G'; return 1; } }).g"]);
      const user = pick([
        `r += String(${n})`,
        `r += String(${n} + b)`,
        `r += String(b + ${n})`,
        `r += String(b = 3, ${n})`,
        `r += String((r += 'u'), ${n})`,
        `r += String(a && ${n})`,
        `r += String(a ? ${n} : 0)`,
        `r += String(${n} && a)`,
        `r += typeof ${n}`,
        `r += String(${n}.length)`,
        `r += String(typeof ${n} === "function" ? ${n}() : ${n})`,
        `r += String([${n}, (a = b, 1)])`,
        `r += String({ k: ${n}, m: (r += 'o', 1) })`,
        `r += \`x\${${n}}y\${(b = 2)}\``,
        `r += String(${n}), r += String(${n})`,
        `${pick(["a", "b"])} = ${n}`,
        `r += String(new C(${n}).v)`,
      ]);
      // A function is only called or measured: its text and its inferred name change with the names in the program.
      const fn = chance(5);
      if (fn) return `const ${n} = ${pick(["function () { return b; }", "(() => a)", "function* () {}", "class { m() {} }"])};\n  ${pick([`r += typeof ${n}`, `r += ${n}.length`, `r += String(${n} === ${n})`, `r += String(typeof ${n} === "function" && ${n}.length)`])};`;
      return `${pick(["const", "let"])} ${n} = ${make};\n  ${user};`;
    },
    // A function whose body ends with `return`, written with a `;` or a line break, called at once.
    () => {
      const call = pick(["(function (x) { BODY })(a)", "((x) => { BODY })(b)", "(function* (x) { BODY }).call(a).next()", "({ m(x) { BODY } }).m(a)"]);
      const body = `r += String(x)${pick([";\n  ", "\n  "])}${pick(["", "if (x) r += 'i'\n  "])}return${pick([";", "\n  ", " undefined;", " void 0\n  ", " undefined\n  "])}`;
      return call.replace("BODY", body) + pick([";", "\n"]);
    },
    // Guards with one jump, and returns after them: the guards become one, or the returns do, and not both of the same `if`.
    () => {
      const guard = () => `if (${pick(["a", "!b", "a === 1", "b > a", "(a, b)"])}) ${pick(["return R;", "{ return R\n }"]).replace("R", pick(["0", "0", "r", "b"]))}`;
      const end = pick(["return r;", "if (b) return r; else return a;", "if (b > 1) { return a } else { return r + 1 }", "if (a) return r;"]);
      return `r += String((() => { ${Array.from({ length: 1 + rand(3) }, guard).join(" ")} ${end} })());`;
    },
    // What a known condition leaves, where a statement or an arrow's body starts.
    () => {
      const left = pick(["false || ", "(false) || ", "true && ", "null ?? ", "(void 0 && (void 0).k) || "]);
      const right = pick(["function () { return r += 'f'; }", "{ k: (r += 'k') }", "{ k: (r += 'k') }.k.length", "class { static n = (r += 's'); }", "function () { return b; }.length", "(r += 'p')"]);
      return pick([`${left}${right};`, `r += typeof (() => ${left}${right})();`, `var ${name()} = ${left}${right};`]);
    },
    // A block arrow whose statements end at a line break and that becomes an expression, as an argument, in brackets, or in a list.
    () => {
      const body = `{\n    if (n > 1) {\n      return ${pick(["n * 2", "a", "n"])}\n    } else {\n      return ${pick(["n", "b", "[n]"])}\n    }\n  }`;
      return pick([
        `r += String([1, 2, 3].map(n => ${body}))`,
        `r += String([[1, 2, 3].map(n => ${body}), 0].length)`,
        `r += String(Math.max(...[1, 2].map(n => ${body}), 0))`,
      ]) + pick([";", "\n"]);
    },
  ];
  if (depth > 0) {
    const body = () => block(scope, depth - 1, inLoop);
    choices.push(
      () => `if (${pick(["true", "false", "a", "!a", "b > 1", sub(1)])}) ${body()}`,
      () => `if (${pick(["true", "false", "a", "b > 1", "(a)"])}) ${body()} else ${body()}`,
      () => `if (${pick(["true", "false", "a"])}) ${body()} else if (${pick(["b", "false", "true"])}) ${body()}`,
      () => `if (a) if (${pick(["b", "true", "false"])}) ${single(scope, depth - 1, inLoop)} else ${single(scope, depth - 1, inLoop)}`,
      () => `if (a) { if (b) ${single(scope, depth - 1, inLoop)} } else ${single(scope, depth - 1, inLoop)}`,
      () => `if (a) for (let i = 0; i < 2; i++) { if (b > i) ${single(scope, depth - 1, true)} } else ${single(scope, depth - 1, inLoop)}`,
      () => `for (let i = 0; i < 3; i++) ${body().replace(/^\{/, "{ ")}`,
      () => `{ let n = 3; while (n-- > 0) ${block(scope, depth - 1, true)} }`,
      // Declarations in front of a loop: they start it (`for (var n = 3; n-- > 0;)`) when they are `var`, and not otherwise.
      () => `{ ${pick(["var", "let"])} n = 3${pick(["", ", m = 1", `;\n var m = ${sub(1)}`])}; while (n-- > 0) ${block(scope, depth - 1, true)} }`,
      () => `{ var n = ${pick(["3", "'x' in {x: 1} ? 2 : 0", "(() => 2)()"])}; ${pick(["", "var m;"])} while (n-- > 0) ${single(scope, depth - 1, true)} r += n; }`,
      () => `lab: for (const i of [1, 2, 3]) { if (i === 2) ${pick(["continue lab;", "break lab;"])} r += i; }`,
      () => `try { ${statement(scope, depth - 1, inLoop)} } catch (e) { r += "E"; }`,
      () => `switch (b) { case 1: ${single(scope, depth - 1, false)} break; default: r += "d"; }`,
      () => `do { r += "o"; } while (false)`,
      () => `var ${name()} = ${sub(1)}\n  var ${name()} = ${sub(1)}`,
      () => `let ${name()} = ${sub(1)};\n  let ${name()} = ${sub(1)};\n  const ${name()} = ${sub(1)}`,
    );
  }
  if (inLoop) choices.push(() => `if (${pick(["a", "b > 1"])}) ${pick(["break;", "continue;"])}`);
  return pick(choices)();
}

// A statement that can stand alone after `if (...)`, with or without braces.
function single(scope, depth, inLoop) {
  const s = statement([...scope], depth, inLoop);
  // Declarations cannot stand alone.
  if (/^(let|const)\b/.test(s)) return `{ ${s} }`;
  return chance(2) ? s : `{ ${s} }`;
}

function block(scope, depth, inLoop) {
  if (chance(3)) return single(scope, depth, inLoop);
  const inner = [...scope];
  const count = 1 + rand(3);
  const parts = [];
  for (let i = 0; i < count; i++) parts.push(statement(inner, depth, inLoop));
  // A statement ending without `;` needs the line break after it.
  return `{\n    ${parts.join("\n    ")}\n  }`;
}

function program() {
  counter = 0;
  const scope = ["a", "b"];
  const fns = [];
  const count = 2 + rand(3);
  for (let f = 0; f < count; f++) {
    const body = [];
    const inner = [...scope];
    for (let i = 0; i < 2 + rand(4); i++) body.push(statement(inner, 2, false));
    fns.push(`function f${f}(a, b) {\n  let r = "";\n  ${body.join("\n  ")}\n  return r;\n}`);
    if (chance(2)) fns.push(`const g${f} = (a, b) => { return f${f}(a, b) };`);
    if (chance(3)) fns.push(`const h${f} = (a, b) => { return [f${f}(a, b), ${expr(scope, 2)}] };`);
  }
  let out = `class C { constructor(v) { this.v = v; } get() { return this.v; } }\nconst mk = (v) => ({ K: class { constructor() { this.v = v; } }, L: { K: class { constructor() { this.v = v; } } } });\nconst show = (f, ...args) => { try { const r = f(...args); console.log(typeof r === "string" ? r : JSON.stringify(r)); } catch (e) { console.log("threw", e && e.constructor && e.constructor.name); } };\n`;
  out += fns.join("\n") + "\n";
  const names = fns.map((f) => /^(?:function|const) (\w+)/.exec(f)[1]);
  for (const n of names) for (const args of ["1, 0", "0, 2", "true, 3", "undefined, 1", '"x", 0']) out += `show(${n}, ${args});\n`;
  return out;
}

const dir = mkdtempSync(join(tmpdir(), "fuzz-syntax-"));
let failures = 0, invalid = 0;
const programs = arg("--programs", 300);
for (let p = 0; p < programs; p++) {
  const source = program();
  const file = join(dir, `p${p}.mjs`);
  writeFileSync(file, source);
  const expected = spawnSync("node", ["--no-warnings", file], { encoding: "utf8", timeout: 20000 });
  if (expected.status !== 0) {
    invalid++; // the generator wrote something that does not run
    continue;
  }
  for (const flags of [["--minify"], ["--minify", "--keep-names"], ["--minify-syntax"]]) {
    const out = join(dir, `p${p}.min.mjs`);
    const b = spawnSync(bin, ["bundle", file, "--outfile", out, ...flags], { encoding: "utf8" });
    let problem = null;
    if (b.status !== 0) problem = `bundler failed: ${b.stderr.trim().slice(0, 300)}`;
    else {
      const got = spawnSync("node", ["--no-warnings", out], { encoding: "utf8", timeout: 20000 });
      if (got.status !== 0 || got.stdout !== expected.stdout) problem = got.status !== 0 ? `crashed: ${got.stderr.split("\n").slice(0, 4).join(" | ")}` : "output differs";
    }
    if (problem) {
      failures++;
      console.log(`FAIL seed ${arg("--seed", 1)} program ${p} (${flags.join(" ")}): ${problem}`);
      console.log(`  kept ${file}`);
      break;
    }
  }
  if (failures > 5) break;
}
console.log(`${programs - invalid} programs, ${failures} disagreements (${invalid} generated programs did not run and were skipped)`);
if (!failures && !process.argv.includes("--keep")) rmSync(dir, { recursive: true, force: true });
process.exit(failures ? 1 : 0);
