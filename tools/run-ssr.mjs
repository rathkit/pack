// Tests for server builds (`rkp bundle --ssr`) and the environments of a Vite config (`--environment NAME`).
// One small project is built for the page and for the server; the server's program is run with Node and renders
// the page, which must name the same class names and files as the page's build.
//   node tools/run-ssr.mjs
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { tmpdir } from 'node:os';

const repository = join(dirname(fileURLToPath(import.meta.url)), '..');
const bin = process.env.RATHKIT_PACK_BIN ?? join(repository, 'target', 'release', 'rkp');
const dir = mkdtempSync(join(tmpdir(), 'ssr-'));
let failed = 0;
let checks = 0;
const check = (name, ok, detail = '') => {
  checks++;
  if (ok) return;
  failed++;
  console.log(`FAIL ${name}${detail ? `: ${detail}` : ''}`);
};
const write = (name, text) => {
  mkdirSync(dirname(join(dir, name)), { recursive: true });
  writeFileSync(join(dir, name), text);
};
const pack = (name, fields, files) => {
  write(`${name}/package.json`, JSON.stringify({ name: name.split('node_modules/').pop(), version: '1.0.0', type: 'module', ...fields }));
  for (const [file, text] of Object.entries(files)) write(`${name}/${file}`, text);
};

write('package.json', JSON.stringify({ name: 'app', type: 'module' }));
// Installed: Node loads it itself, so the server's program and the page's renderer share one copy of its state.
pack('node_modules/state', { exports: { node: './node.js', default: './browser.js' } }, { 'node.js': "export const where = 'node'; export const state = { count: 0 };", 'browser.js': "export const where = 'browser'; export const state = { count: 0 };" });
// Installed, and only this package can see `inner`; the config has it bundled.
pack('node_modules/ui', { main: 'index.js' }, { 'index.js': "import { inner } from 'inner'; import { state } from 'state'; export const ui = () => `ui+${inner}+${++state.count}`;" });
pack('node_modules/ui/node_modules/inner', { main: 'index.js' }, { 'index.js': "export const inner = 'inner';" });
// Installed, but not a script Node can read.
pack('node_modules/theme', { exports: { './theme.css': './theme.css', './data': './data.json' } }, { 'theme.css': 'p { margin: 0 }', 'data.json': '{ "size": 7 }' });
// A package of the same repository, linked into node_modules.
pack('packages/linked', { main: 'index.js' }, { 'index.js': "export const linked = 'linked source';" });
symlinkSync(join(dir, 'packages/linked'), join(dir, 'node_modules/linked'), 'junction');

write('logo.svg', `<svg xmlns="http://www.w3.org/2000/svg">${'<!-- a picture -->'.repeat(400)}</svg>`);
write('app.module.css', '.title { color: teal; background: url(./logo.svg) }');
write('app.js', `
import 'theme/theme.css';
import data from 'theme/data';
import styles from './app.module.css';
import logo from './logo.svg';
import { linked } from 'linked';
import { where } from 'state';
import { ui } from 'ui';
import { side } from 'virtual:side';
export const render = () => JSON.stringify({ title: styles.title, logo: logo.split('/').pop(), linked, where, ui: ui(), size: data.size, side, ssr: import.meta.env.SSR, whole: import.meta.env['SS' + 'R'] });
if (!import.meta.env.SSR) document.title = 'only in the page';
`);
write('entry-client.js', "import { render } from './app.js';\nglobalThis.rendered = render();\n");
write('entry-server.js', "import { state } from 'state';\nimport { readFileSync } from 'node:fs';\nexport { render } from './app.js';\nexport const same = () => state.count;\nexport const reads = typeof readFileSync;\nexport const mode = () => process.env.NODE_ENV;\nexport const late = async () => (await import('./late.js')).late;\n");
write('late.js', "export const late = 'loaded later';\n");
write('entry-worker.js', "import { side } from 'virtual:side';\nimport { where } from 'state';\nconsole.log(side, where, import.meta.env.SSR);\n");
write('vite.config.js', `
import { appendFileSync } from 'node:fs';
const log = (line) => appendFileSync('hooks.log', line + '\\n');
export default ({ isSsrBuild }) => ({
  build: { ssr: isSsrBuild ? 'entry-server.js' : false },
  ssr: { noExternal: [/^u[i]$/] },
  environments: { worker: { build: { rollupOptions: { input: 'entry-worker.js' } }, resolve: { noExternal: true } }, page: { consumer: 'client' }, files: { build: { emitAssets: true, ssr: true } } },
  plugins: [
    {
      name: 'side',
      config: (config, { isSsrBuild }) => log('config ' + isSsrBuild),
      configEnvironment: (name, options) => log('configEnvironment ' + name + ' ' + options.consumer),
      configResolved: (config) => log('configResolved ' + !!config.build.ssr + ' ' + Object.entries(config.environments).map(([name, e]) => name + ':' + e.consumer + ':' + !!e.build.outDir).join()),
      resolveId(id, importer, options) { if (id === 'virtual:side') { log('resolveId ' + options.ssr); return '\\0side'; } },
      load(id, options) { if (id === '\\0side') { log('load ' + options.ssr); return 'export const side = ' + JSON.stringify(this.environment.name + '/' + this.environment.config.consumer); } },
      transform(code, id, options) { if (id === '\\0side') log('transform ' + options.ssr); },
    },
    { name: 'server-only', applyToEnvironment: (environment) => environment.config.consumer === 'server', buildStart() { log('server-only'); } },
    { name: 'swapped', applyToEnvironment: (environment) => ({ name: 'inside', buildStart() { log('inside ' + environment.name); } }), buildStart() { log('never'); } },
  ],
});
`);

const build = (out, ...args) => {
  rmSync(join(dir, 'hooks.log'), { force: true });
  const run = spawnSync(bin, ['bundle', ...args, '--outdir', out, '--config', 'vite.config.js'], { cwd: dir, encoding: 'utf8' });
  const log = existsSync(join(dir, 'hooks.log')) ? readFileSync(join(dir, 'hooks.log'), 'utf8').trim().split('\n') : [];
  return { ...run, log, files: existsSync(join(dir, out)) ? readdirSync(join(dir, out), { recursive: true }).sort() : [] };
};
const node = (code) => spawnSync(process.execPath, ['--input-type=module', '--no-warnings', '-e', code], { cwd: dir, encoding: 'utf8', env: { ...process.env, NODE_ENV: 'chosen-later' } });

for (const minify of [[], ['--minify']]) {
  const label = minify.length ? ' (minified)' : '';
  const page = build('dist/client', 'entry-client.js', '--platform-browser', ...minify);
  check(`the page builds${label}`, page.status === 0, page.stderr);
  check(`the page writes its style sheet and picture${label}`, page.files.some((f) => f.endsWith('.css')) && page.files.some((f) => f.endsWith('.svg')), page.files.join(' '));
  check(`hooks for the page${label}`, page.log.join('|') === 'config false|configEnvironment client undefined|configResolved false client:client:true,ssr:server:true,worker:server:true,page:client:true,files:server:true|inside client|resolveId false|load false|transform false', page.log.join('|'));
  // `build.ssr` of the config names the entry.
  const server = build('dist/server', '--ssr', ...minify);
  check(`the server builds${label}`, server.status === 0, server.stderr);
  check(`the server writes scripts and nothing else${label}`, server.files.length === 2 && server.files.includes('entry-server.js') && server.files.every((f) => f.endsWith('.js')), server.files.join(' '));
  check(`hooks for the server${label}`, server.log.join('|') === 'config true|configEnvironment ssr undefined|configResolved true client:client:true,ssr:server:true,worker:server:true,page:client:true,files:server:true|server-only|inside ssr|resolveId true|load true|transform true', server.log.join('|'));
  const code = readFileSync(join(dir, 'dist/server/entry-server.js'), 'utf8');
  const imports = [...code.matchAll(/(?:from|import)\s*"([^"]+)"/g)].map((m) => m[1]);
  check(`only installed packages and Node's modules are imported${label}`, [...new Set(imports)].sort().join(' ') === 'node:fs state', imports.join(' '));
  check(`the page's branch is gone${label}`, !code.includes('only in the page'));
  const run = node("globalThis.document = {}; const server = await import('./dist/server/entry-server.js'); const { state } = await import('state'); const text = server.render(); await import('./dist/client/bundle.js'); console.log(JSON.stringify({ server: JSON.parse(text), page: JSON.parse(globalThis.rendered), shared: state.count === 1 && server.same() === 1, reads: server.reads, mode: server.mode(), late: await server.late() }))");
  check(`both run${label}`, run.status === 0, run.stderr);
  if (run.status === 0) {
    const got = JSON.parse(run.stdout);
    const expected = { linked: 'linked source', ui: 'ui+inner+1', size: 7 };
    for (const [key, value] of Object.entries(expected)) check(`${key} of the server${label}`, got.server[key] === value, String(got.server[key]));
    check(`what is different on the server${label}`, [got.server.where, got.server.side, got.server.ssr, got.server.whole].join() === 'node,ssr/server,true,true', JSON.stringify(got.server));
    check(`what is different in the page${label}`, [got.page.where, got.page.side, got.page.ssr, got.page.whole].join() === 'browser,client/client,false,false', JSON.stringify(got.page));
    check(`class names and file names agree${label}`, got.server.title === got.page.title && got.server.logo === got.page.logo && page.files.some((f) => f.endsWith(got.page.logo)), JSON.stringify(got));
    check(`an installed package is shared with the program that runs the server${label}`, got.shared);
    check(`Node's own modules and process.env stay${label}`, got.reads === 'function' && got.mode === 'chosen-later' && got.late === 'loaded later', JSON.stringify(got));
  }
}

// An environment of the config: its own entry and its own rule for packages.
const worker = build('dist/worker', '--environment', 'worker');
check('an environment builds', worker.status === 0 && worker.files.join(' ') === 'entry-worker.js', worker.stderr + worker.files.join(' '));
check('an environment bundles what it asks for', !/(?:from|import)\s*"state"/.test(readFileSync(join(dir, 'dist/worker/entry-worker.js'), 'utf8')));
check('an environment runs', node("await import('./dist/worker/entry-worker.js')").stdout === 'worker/server node true\n', node("await import('./dist/worker/entry-worker.js')").stdout);
const client = build('dist/page', 'entry-worker.js', '--environment', 'page', '--platform-browser');
check('an environment may be for the browser', client.status === 0 && node("await import('./dist/page/bundle.js')").stdout === 'page/client browser false\n', client.stderr);

const files = build('dist/files', 'entry-server.js', '--environment', 'files');
check('an environment may write its style sheets and copied files', files.status === 0 && files.files.some((f) => f.endsWith('.css')) && files.files.some((f) => f.endsWith('.svg')), files.stderr + files.files.join(' '));

// Without a config, and what cannot be built.
const bare = spawnSync(bin, ['bundle', 'plain.js', '--ssr', '--outfile', 'dist/plain.mjs', '--no-config'], { cwd: (write('plain.js', "import { where } from 'state';\nimport { linked } from 'linked';\nconsole.log(where, linked, import.meta.env.SSR);\n"), dir), encoding: 'utf8' });
check('without a config', bare.status === 0 && node("await import('./dist/plain.mjs')").stdout === 'node linked source true\n', bare.stderr);
const refused = (args, text) => {
  const run = spawnSync(bin, args, { cwd: dir, encoding: 'utf8' });
  check(`refused: ${args.join(' ')}`, run.status !== 0 && run.stderr.includes(text), run.stderr);
};
write('index.html', '<script type="module" src="/entry-client.js"></script>');
refused(['bundle', 'index.html', '--ssr', '--outdir', 'dist/x'], 'a server build starts from a script');
refused(['bundle', 'plain.js', '--environment', 'worker', '--outdir', 'dist/x'], '--config');
refused(['bundle', 'plain.js', '--environment', 'nowhere', '--config', 'vite.config.js', '--outdir', 'dist/x'], 'no environment "nowhere" (it has client, ssr, worker, page, files)');
refused(['serve', 'plain.js', '--ssr'], 'are for a build');

console.log(failed ? `${failed} of ${checks} checks failed (${dir})` : `all ${checks} server build checks pass`);
if (!failed) try { rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch {} // Windows may still hold a file of a process that just ended
process.exit(failed ? 1 : 0);
