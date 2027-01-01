// Tests for Vite's `handleHotUpdate` and `hotUpdate` under `rkp serve --hmr`: a plugin says which modules a changed file means for the
// page, from the server's module graph. The built page runs in this process, and gets the updates a browser would.
//   node tools/run-hot-update.mjs
import { spawn } from 'node:child_process';
import { mkdtempSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { tmpdir } from 'node:os';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const bin = process.env.RATHKIT_PACK_BIN ?? join(root, 'target', 'release', 'rkp');
const dir = mkdtempSync(join(tmpdir(), 'hot-update-'));
// A file is put in place whole, so that the server never sees it half written.
const write = (name, text) => {
  const temporary = join(dir, `.${name}.tmp`);
  writeFileSync(temporary, text);
  renameSync(temporary, join(dir, name));
};
write('package.json', '{ "type": "module" }');
write('index.html', '<!doctype html><script type="module" src="/main.js"></script>');
write('messages.json', '{ "hello": "hello 1" }');
write('main.js', `
import { hello } from 'virtual:messages';
import { note } from './note.js';
import { clock } from './clock.js';
import { shown } from './view.js';
import './look.css';
globalThis.log = ['main ' + [hello, note, clock, shown].join()];
import.meta.hot.accept('virtual:messages', (m) => globalThis.log.push('messages ' + m.hello));
import.meta.hot.accept('./note.js', (m) => globalThis.log.push('note ' + m.note));
import.meta.hot.accept('./clock.js', (m) => globalThis.log.push('clock ' + m.clock));
import.meta.hot.accept('./view.js', (m) => globalThis.log.push('view ' + m.shown));
`);
write('look.css', 'body { color: red }\n');
write('note.js', "export const note = 'note 1';\n");
write('clock.js', 'globalThis.runs = (globalThis.runs ?? 0) + 1;\nexport const clock = globalThis.runs;\n');
write('view.js', "import { part } from './part.js';\nexport const shown = 'view 1 ' + part;\n");
write('part.js', "export const part = 'part 1';\n");
write('rathkit.config.mjs', `
import { readFileSync, appendFileSync } from 'node:fs';
import { resolve, basename } from 'node:path';
const log = (value) => appendFileSync('hooks.log', JSON.stringify(value) + '\\n');
export default {
  plugins: [
    {
      name: 'messages',
      buildStart() { this.addWatchFile(resolve('messages.json')); },
      resolveId: (id) => (id === 'virtual:messages' ? '\\0messages' : null),
      load: (id) => (id === '\\0messages' ? 'export const hello = ' + JSON.stringify(JSON.parse(readFileSync('messages.json', 'utf8')).hello) + ';' : null),
      async handleHotUpdate({ file, modules, server, read, timestamp }) {
        const graph = server.moduleGraph;
        const text = await read();
        log({ file: basename(file), modules: modules.map((m) => m.url), importers: modules.flatMap((m) => [...m.importers].map((i) => i.url)), time: typeof timestamp });
        if (file.endsWith('messages.json')) {
          const module = graph.getModuleById('\\0messages');
          graph.invalidateModule(module);
          return [module];
        }
        if (file.endsWith('look.css')) return modules;
        if (text.includes('quiet')) return [];
        // The clock is run again, and the note stays as it is.
        if (text.includes('clock')) return [await graph.getModuleByUrl('/clock.js')];
        // The part of a view is chosen, and the view itself is not: it gets there as what imports the part.
        if (file.endsWith('view.js')) return [...modules[0].importedModules];
      },
    },
    { name: 'newer', hotUpdate: { order: 'post', handler({ type, file, modules }) { log({ newer: type, environment: this.environment.name, modules: modules.map((m) => m.url) }); } }, handleHotUpdate() { log('never'); } },
  ],
};
`);

const child = spawn(bin, ['serve', 'main.js', '--hmr', '--port', '0'], { cwd: dir, stdio: ['ignore', 'pipe', 'pipe'] });
let output = '';
child.stdout.on('data', (d) => (output += d));
child.stderr.on('data', (d) => (output += d));
let failed = 0;
let checks = 0;
const check = (ok, what, detail = '') => {
  checks++;
  if (ok) return;
  failed++;
  console.log(`FAIL ${what}${detail ? `\n  ${detail}` : ''}`);
};
const until = async (condition, ms = 20000) => {
  const started = Date.now();
  while (Date.now() - started < ms) {
    if (await condition()) return true;
    await new Promise((r) => setTimeout(r, 25));
  }
  return false;
};
try {
  if (!(await until(() => /(?:localhost|127\.0\.0\.1):\d+/.test(output)))) throw new Error(`the server did not start: ${output}`);
  const base = `http://127.0.0.1:${/(?:localhost|127\.0\.0\.1):(\d+)/.exec(output)[1]}`;
  let response;
  if (!(await until(async () => (response = await fetch(`${base}/bundle.js`).catch(() => null))?.ok))) throw new Error(`the build was not served: ${output}`);
  const built = await response.text();
  const messages = [];
  const controller = new AbortController();
  fetch(`${base}/__rathkit/events`, { signal: controller.signal }).then(async ({ body }) => {
    let buffer = '';
    for await (const part of body) {
      buffer += Buffer.from(part).toString();
      let at;
      while ((at = buffer.indexOf('\n\n')) >= 0) {
        const line = buffer.slice(0, at).replace(/^data: /, '');
        buffer = buffer.slice(at + 2);
        try { messages.push(JSON.parse(line)); } catch {}
      }
    }
  }).catch(() => {});
  if (!(await until(() => messages.some((m) => m.type === 'connected')))) throw new Error('the page did not connect');
  globalThis.location = { reload() {} };
  write('page.mjs', built);
  await import(pathToFileURL(join(dir, 'page.mjs')).href);
  check(globalThis.log[0] === 'main hello 1,note 1,1,view 1 part 1', 'the page runs', JSON.stringify(globalThis.log));

  /** Changes a file, waits for the build, and applies what the page is sent: the names of its modules and what the program said. */
  const change = async (name, text) => {
    const from = messages.length;
    const said = globalThis.log.length;
    const builds = output.split('rebuilt in').length;
    write(name, text);
    if (!(await until(() => output.split('rebuilt in').length > builds))) throw new Error(`no build after ${name} changed: ${output}`);
    // A message is written to the page's connection before the line about the build, and may be read here after it.
    await until(() => messages.length > from, 300);
    const heard = messages.slice(from);
    for (const message of heard) if (message.type === 'hmr') await globalThis.__rathkit_hmr.update(message);
    return { types: heard.map((m) => m.type).join(), modules: heard.flatMap((m) => Object.keys(m.modules ?? {})).map((id) => id.split(/[\\/]/).pop().replace('\0', '')).sort().join(), log: globalThis.log.slice(said).join('; ') };
  };
  const expect = (what, got, modules, log) => check(got.types === (modules ? 'hmr' : '') && got.modules === modules && got.log === log, what, JSON.stringify(got));

  expect('a module made from a file is swapped when the plugin names it', await change('messages.json', '{ "hello": "hello 2" }'), 'messages', 'messages hello 2');
  expect('a module is run again though its text is the same, and the changed one is left out', await change('note.js', "export const note = 'note 2'; // clock\n"), 'clock.js', 'clock 2');
  expect('what was left out comes with the next update', await change('note.js', "export const note = 'note 3';\n"), 'note.js', 'note note 3');
  const styled = await change('look.css', 'body { color: blue }\n');
  check(styled.types === 'css-update' && styled.modules === '', 'a style sheet that the plugin names is swapped, and is no module for the page', JSON.stringify(styled));
  expect('no modules, no update', await change('note.js', "export const note = 'note 4'; // quiet\n"), '', '');
  expect('a file no plugin has an answer for, with what the page missed', await change('part.js', "export const part = 'part 2';\n"), 'note.js,part.js', 'note note 4; view view 1 part 2');
  expect('a module that imports a chosen one comes along', await change('view.js', "import { part } from './part.js';\nexport const shown = 'view 2 ' + part;\n"), 'part.js,view.js', 'view view 2 part 2');

  const { readFileSync } = await import('node:fs');
  const hooks = readFileSync(join(dir, 'hooks.log'), 'utf8').trim().split('\n').map((line) => JSON.parse(line));
  check(!hooks.includes('never'), 'a plugin with both hooks has the newer one called');
  check(JSON.stringify(hooks[2]) === JSON.stringify({ file: 'note.js', modules: ['/note.js'], importers: ['/main.js'], time: 'number' }), 'the hook gets the modules of the file, and who imports them', JSON.stringify(hooks[2]));
  check(JSON.stringify(hooks[1]) === JSON.stringify({ newer: 'update', environment: 'client', modules: ['/@id/__x00__messages'] }), '`hotUpdate` runs after, with what the one before left', JSON.stringify(hooks[1]));
  controller.abort();
} catch (error) {
  failed++;
  console.log(`FAIL ${error.stack}`);
}
child.kill();
await new Promise((resolve) => (child.exitCode !== null || child.signalCode !== null ? resolve() : child.on('exit', resolve)));
console.log(failed ? `${failed} failure(s) (${dir})\n${output}` : `all ${checks} hot update checks pass`);
if (!failed) try { rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch {} // Windows may still hold a file of a process that just ended
process.exit(failed ? 1 : 0);
