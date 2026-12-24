// Tests for what `rkp serve --hmr` leaves out: a module that a package without side effects only passes on (`export { a } from "./a.js"`) is
// not read until something asks for a name of it. The page must get every value it imports, now and after each edit that asks for others.
//   node tools/run-unasked.mjs [--seed N] [--packages N]
import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, renameSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { tmpdir } from 'node:os';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const bin = process.env.RATHKIT_PACK_BIN ?? join(root, 'target', 'release', 'rkp');
const option = (name, fallback) => (process.argv.includes(name) ? Number(process.argv[process.argv.indexOf(name) + 1]) : fallback);
const top = mkdtempSync(join(tmpdir(), 'unasked-'));
let checks = 0;
let failed = 0;
const check = (ok, what, detail = '') => {
  checks++;
  if (!ok) {
    failed++;
    console.log(`FAIL ${what}${detail ? '\n  ' + detail : ''}`);
  }
};
const until = async (condition, ms = 20000) => {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const found = await condition();
    if (found) return found;
    await new Promise((r) => setTimeout(r, 5));
  }
  return null;
};

// What the package's module is called, for a module of one: its path in `node_modules`, with `/` on every system.
const inPackage = (id) => id.replaceAll('\\', '/').split('/node_modules/')[1];

// Serves `files` (a name to its text), runs the page here, then makes each edit of `main.js` and applies the update as the page's client would.
// `visit(step, result)` sees after each: what the page put in `globalThis.got`, and the names of the package's modules it has.
let pages = 0;
const session = async (files, mains, visit) => {
  const dir = join(top, `p${pages}`);
  const write = (name, text) => {
    mkdirSync(dirname(join(dir, name)), { recursive: true });
    const temporary = join(dir, `.${name.replaceAll('/', '_')}.tmp`);
    writeFileSync(temporary, text);
    renameSync(temporary, join(dir, name));
  };
  for (const [name, text] of Object.entries(files)) write(name, text);
  write('index.html', '<!doctype html><script type="module" src="/main.js"></script>\n');
  write('main.js', mains[0]);
  const child = spawn(bin, ['serve', 'main.js', '--hmr', '--no-config', '--port', '0'], { cwd: dir, stdio: ['ignore', 'pipe', 'pipe'] });
  let log = '';
  child.stdout.on('data', (d) => (log += d));
  child.stderr.on('data', (d) => (log += d));
  const controller = new AbortController();
  try {
    const port = await until(() => /(?:localhost|127\.0\.0\.1):(\d+)/.exec(log)?.[1]);
    if (!port) throw new Error('the server did not start: ' + log);
    const base = `http://127.0.0.1:${port}`;
    const messages = [];
    fetch(base + '/__rathkit/events', { signal: controller.signal }).then(async (response) => {
      let buffer = '';
      for await (const chunk of response.body) {
        buffer += Buffer.from(chunk).toString();
        let at;
        while ((at = buffer.indexOf('\n\n')) >= 0) {
          messages.push(JSON.parse(buffer.slice(0, at).replace(/^data: /, '')));
          buffer = buffer.slice(at + 2);
        }
      }
    }).catch(() => {});
    await until(() => messages.some((m) => m.type === 'connected'));
    const load = async () => {
      const text = await (await fetch(base + '/bundle.js')).text();
      const page = join(dir, `page${pages++}.mjs`);
      writeFileSync(page, text);
      globalThis.got = undefined;
      await import(pathToFileURL(page).href);
      return new Set([...text.matchAll(/__r\.def\(("(?:[^"\\]|\\.)*")/g)].map((m) => inPackage(JSON.parse(m[1]))).filter(Boolean));
    };
    globalThis.location = { reload() {} };
    let has = await load();
    await visit(0, { got: globalThis.got, has, log });
    for (let step = 1; step < mains.length; step++) {
      const from = messages.length;
      globalThis.got = undefined;
      write('main.js', mains[step]);
      const message = await until(() => messages.slice(from).find((m) => ['hmr', 'full-reload', 'error'].includes(m.type)));
      if (message?.type === 'hmr' && (await globalThis.__rathkit_hmr.update(message)) === true) {
        has = new Set(has);
        for (const id of Object.keys(message.modules)) if (inPackage(id)) has.add(inPackage(id));
        for (const id of message.removed) has.delete(inPackage(id));
        await visit(step, { got: globalThis.got, has, message, log });
      } else {
        await visit(step, { got: undefined, has, message, log });
      }
      // The page as someone who opens it now gets it.
      await load();
      await visit(step, { got: globalThis.got, has, log, opened: true });
    }
  } finally {
    controller.abort();
    child.kill();
    await new Promise((r) => (child.exitCode !== null || child.signalCode !== null ? r() : child.on('exit', r)));
  }
};
const accept = '\nif (import.meta.hot) import.meta.hot.accept();\n';

// What each kind of passing on does.
{
  const leaf = (name) => `export const ${name} = '${name}';\n`;
  const pkg = (sideEffects) => JSON.stringify({ name: 'icons', version: '1.0.0', type: 'module', main: './index.js', sideEffects });
  const files = {
    'node_modules/icons/index.js': `
export { a } from './a.js';
export { b as bee } from './b.js';
export { default as D } from './d.js';
export * from './more.js';
export * as ns from './ns.js';
export * from './effect.js';
import './bare.js';
export { bare } from './bare.js';
import { used } from './used.js';
export { used };
export { unused } from './used-too.js';
export const own = 'own ' + used;
`,
    'node_modules/icons/a.js': leaf('a'),
    'node_modules/icons/b.js': "import { deep } from './deep.js';\nexport const b = 'b ' + deep;\n",
    'node_modules/icons/deep.js': leaf('deep'),
    'node_modules/icons/d.js': "export default 'D';\n",
    'node_modules/icons/more.js': "export { x } from './x.js';\nexport * from './evenmore.js';\n",
    'node_modules/icons/x.js': leaf('x'),
    'node_modules/icons/evenmore.js': "export const y = 'y';\nexport { z } from './z.js';\n",
    'node_modules/icons/z.js': leaf('z'),
    'node_modules/icons/ns.js': "export const n = 'n';\nexport { m } from './m.js';\n",
    'node_modules/icons/m.js': leaf('m'),
    'node_modules/icons/effect.js': "globalThis.effects = (globalThis.effects ?? 0) + 1;\nexport const effect = 'effect';\n",
    'node_modules/icons/bare.js': leaf('bare'),
    'node_modules/icons/used.js': leaf('used'),
    'node_modules/icons/used-too.js': leaf('unused'),
  };
  const always = ['index', 'effect', 'bare', 'used'];
  const steps = [
    [`import { a } from 'icons';\nglobalThis.got = [a];`, ['a'], ['a']],
    [`import { a, bee } from 'icons';\nglobalThis.got = [a, bee];`, ['a', 'b deep'], ['a', 'b', 'deep']],
    [`import { a, bee, y, z } from 'icons';\nglobalThis.got = [a, bee, y, z];`, ['a', 'b deep', 'y', 'z'], ['a', 'b', 'deep', 'more', 'evenmore', 'z']],
    [`import { ns, D, own } from 'icons';\nglobalThis.got = [ns.n, ns.m, D, own];`, ['n', 'm', 'D', 'own used'], ['d', 'ns', 'm']],
    [`export { a } from 'icons';\nglobalThis.got = [];`, [], []],
    [`import * as all from 'icons';\nglobalThis.got = Object.keys(all).sort();`, ['D', 'a', 'bare', 'bee', 'effect', 'ns', 'own', 'unused', 'used', 'x', 'y', 'z'], ['a', 'b', 'deep', 'd', 'more', 'x', 'evenmore', 'z', 'ns', 'm', 'used-too']],
    [`import('icons').then((all) => { globalThis.got = Object.keys(all).length; });\nglobalThis.got = 12;`, 12, ['a', 'b', 'deep', 'd', 'more', 'x', 'evenmore', 'z', 'ns', 'm', 'used-too']],
  ];
  files['node_modules/icons/package.json'] = pkg(['./effect.js']);
  await session(files, steps.map(([main]) => main + accept), (step, { got, has, message, opened }) => {
    const [main, want, modules] = steps[step];
    check(JSON.stringify(got) === JSON.stringify(want), `step ${step}${opened ? ', opened anew' : ''}: the values`, `${main}\n  wanted ${JSON.stringify(want)}\n  got    ${JSON.stringify(got)}\n  ${JSON.stringify(message)?.slice(0, 600)}`);
    const wanted = [...always, ...modules].map((n) => `icons/${n}.js`).sort();
    check(JSON.stringify([...has].sort()) === JSON.stringify(wanted), `step ${step}: the modules`, `wanted ${wanted}\n  has    ${[...has].sort()}`);
  });
  // A package that says nothing of side effects is read whole.
  await session({ ...files, 'node_modules/icons/package.json': pkg(undefined) }, [steps[0][0] + accept], (_, { got, has }) => {
    check(JSON.stringify(got) === '["a"]' && has.size === 16 - 1, 'a package with side effects is read whole', `${JSON.stringify(got)} ${[...has]}`);
  });
}

// Random packages: files that pass names on to one another in circles too, each name defined in one file.
let state = option('--seed', 1);
const random = (n) => ((state = (Math.imul(state, 1103515245) + 12345) >>> 0), (state >>> 8) % n);
for (let round = 0; round < option('--packages', 25); round++) {
  const count = 4 + random(9);
  const lines = Array.from({ length: count }, () => []);
  // For each file, the names it exports and the values they have.
  const known = Array.from({ length: count }, () => new Map());
  for (let i = count - 1; i >= 0; i--) {
    for (let k = random(3); k >= 0; k--) {
      lines[i].push(`export const v${i}_${k} = 'v${i}_${k}';`);
      known[i].set(`v${i}_${k}`, `v${i}_${k}`);
    }
    for (let k = 0, j; k < 3 && i + 1 < count; k++) {
      j = i + 1 + random(count - i - 1);
      const names = [...known[j].keys()].filter((n) => n !== 'default');
      const kind = random(5);
      if (kind < 2) {
        const name = names[random(names.length)];
        const as = `r${i}_${k}`;
        lines[i].push(`export { ${name} as ${as} } from './f${j}.js';`);
        known[i].set(as, known[j].get(name));
      } else if (kind === 2) {
        // Two stars that give one name must give the same binding: here every name has one definition.
        lines[i].push(`export * from './f${j}.js';`);
        for (const name of names) if (!known[i].has(name)) known[i].set(name, known[j].get(name));
      } else if (kind === 3) {
        const name = names[random(names.length)];
        const as = `i${i}_${k}`;
        lines[i].push(`import { ${name} as ${as} } from './f${j}.js';`, `export { ${as} };`);
        known[i].set(as, known[j].get(name));
      } else if (!known[i].has('default')) {
        const name = names[random(names.length)];
        lines[i].push(`export { ${name} as default } from './f${j}.js';`);
        known[i].set('default', known[j].get(name));
      }
    }
  }
  // A circle: the last file passes on names of the first that no one can ask for by mistake.
  lines[count - 1].push(`export { v0_0 as around } from './f0.js';`);
  known[0].set('around0', 'v0_0');
  lines[0].push(`export { around as around0 } from './f${count - 1}.js';`);
  const files = { 'node_modules/lib/package.json': JSON.stringify({ name: 'lib', version: '1.0.0', type: 'module', main: './f0.js', sideEffects: false }) };
  lines.forEach((text, i) => (files[`node_modules/lib/f${i}.js`] = text.join('\n') + '\n'));
  const wants = [];
  const mains = Array.from({ length: 5 }, (_, step) => {
    const names = [...known[0].keys()].filter(() => random(3) === 0);
    if (!names.length) names.push('v0_0');
    wants.push(names.map((n) => known[0].get(n)).concat(step));
    return `import { ${names.map((n, i) => `${n} as x${i}`).join(', ')} } from 'lib';\nglobalThis.got = [${names.map((_, i) => `x${i}`).join(', ')}, ${step}];${accept}`;
  });
  await session(files, mains, (step, { got, message, opened, log }) => {
    check(JSON.stringify(got) === JSON.stringify(wants[step]), `package ${round}, step ${step}${opened ? ', opened anew' : ''}`, `${mains[step]}\n  wanted ${JSON.stringify(wants[step])}\n  got    ${JSON.stringify(got)}\n  ${JSON.stringify(message)?.slice(0, 500)}\n${lines.map((l, i) => `f${i}: ${l.join(' ')}`).join('\n')}\n${log.slice(-400)}`);
  });
}

rmSync(top, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
if (failed) {
  console.log(`unasked: ${failed} of ${checks} checks failed`);
  process.exit(1);
}
console.log(`unasked: all ${checks} checks pass`);
process.exit(0);
