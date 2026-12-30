// What a variable holds before and after it is assigned: every way to declare one, to assign it, to read it around that, and places for all of
// it, each combination a program of its own. The minified program must give what the source gives.
//   node tools/run-bindings.mjs [--keep]
import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { availableParallelism, tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const bin = process.env.RATHKIT_PACK_BIN ?? join(root, 'target', 'release', process.platform === 'win32' ? 'rkp.exe' : 'rkp');
const dir = mkdtempSync(join(tmpdir(), 'rathkit-bindings-'));

const declared = { none: 'let x;', one: 'let x = 1;', object: 'let x = { a: 1 };', novalue: 'var x;', string: "let x = 's';", nothing: 'let x = null;', later: 'let x; x = 3;' };
const assigned = { set: 'x = i;', add: 'x += i;', count: 'x++;', or: 'x ||= i;', nullish: 'x ??= i;', list: '[x] = [i];', fields: '({ x } = { x: i });', loop: 'for (x of [i]);', maybe: 'if (i) x = i;', inside: '(() => { x = i; })();' };
const read = {
  returned: (set) => `const p = x; ${set} return p;`,
  listed: (set) => `const p = x; ${set} return [p, p];`,
  pushed: (set) => `const r = [x]; ${set} r.push(x); return r;`,
  twice: (set) => `const p = x; const q = p; ${set} return [p, q, x];`,
  called: (set) => `const g = () => x; const a = g(); ${set} return [a, g()];`,
  compared: (set) => `const p = x === undefined; ${set} return [p, x === undefined];`,
  closure: (set) => `const p = x; const g = () => p; ${set} return g();`,
  typed: (set) => `const t = typeof x; ${set} return t + typeof x;`,
  chosen: (set) => `const p = x ? 1 : 2; ${set} return p + (x ? 1 : 2);`,
  looped: (set) => `const o = []; for (let k = 0; k < 2; k++) { const p = x; ${set} o.push(p); } return o;`,
  hooked: (set) => `const p = x; ${set} if (i) idle(i); idle(p); return [p, x]; function idle(v) { hook?.(v); }`,
};
const placed = {
  module: (declare, body) => `${declare}\nexport function run(i) { ${body} }\nexport function get() { return x; }`,
  alone: (declare, body) => `${declare}\nexport function run(i) { ${body} }`,
  closure: (declare, body) => `export const run = (() => { ${declare} return function (i) { ${body} }; })();`,
  function: (declare, body) => `export function run(i) { ${declare} ${body} }`,
};

const cases = [];
for (const [a, declare] of Object.entries(declared)) for (const [b, set] of Object.entries(assigned)) for (const [c, reads] of Object.entries(read)) for (const [d, place] of Object.entries(placed)) cases.push([`${a}-${b}-${c}-${d}`, `let hook = null;\n${place(declare, reads(set))}\n`]);
mkdirSync(join(dir, 'out'));
writeFileSync(join(dir, 'package.json'), '{ "type": "module" }');
for (const [name, text] of cases) writeFileSync(join(dir, `${name}.js`), text);

let next = 0;
const failures = [];
await Promise.all(Array.from({ length: availableParallelism() }, async () => {
  while (next < cases.length) {
    const [name] = cases[next++];
    const code = await new Promise((done) => spawn(bin, ['bundle', `${name}.js`, '--outfile', `out/${name}.js`, '--minify', '--no-config'], { cwd: dir, stdio: 'ignore' }).on('error', done).on('close', done));
    if (code !== 0) failures.push(`${name}: the build failed (${code})`);
  }
}));

const shown = (value) => JSON.stringify(value, (_, v) => (v === undefined ? 'undefined' : Number.isNaN(v) ? 'NaN' : v));
const play = async (file) => {
  try {
    const module = await import(pathToFileURL(join(dir, file)).href);
    return [5, 0, 'z', undefined, 8].map((i) => `${shown(module.run(i))} ${shown(module.get?.())}`).join('  ');
  } catch (error) {
    return `${error.constructor.name}: ${error.message}`;
  }
};
for (const [name] of cases) {
  const [wanted, got] = [await play(`${name}.js`), await play(`out/${name}.js`)];
  if (wanted !== got) failures.push(`${name}\n  the source gives ${wanted}\n  minified it gives ${got}`);
}
for (const failure of failures.slice(0, 20)) console.log(`FAIL ${failure}`);
console.log(failures.length ? `${failures.length} of ${cases.length} programs differ (${dir})` : `all ${cases.length} programs give the same`);
if (!failures.length && !process.argv.includes('--keep')) try { rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch {}
process.exit(failures.length ? 1 : 0);
