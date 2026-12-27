// Tests for `rkp bundle --app`: every environment of a Vite config, built as the plugins' `buildApp` hooks ask, with one set of plugins.
//   node tools/run-app.mjs
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { tmpdir } from 'node:os';

const repository = join(dirname(fileURLToPath(import.meta.url)), '..');
const bin = process.env.RATHKIT_PACK_BIN ?? join(repository, 'target', 'release', 'rkp');
const top = mkdtempSync(join(tmpdir(), 'app-'));
let failed = 0;
let checks = 0;
const check = (name, ok, detail = '') => {
  checks++;
  if (ok) return;
  failed++;
  console.log(`FAIL ${name}${detail ? `: ${detail}` : ''}`);
};
/** A project of these files, built: what the command said, the files of `dist`, and the lines plugins wrote to `hooks.log`. */
const app = (name, files, ...args) => {
  const dir = join(top, name);
  for (const [file, text] of Object.entries({ 'package.json': '{ "type": "module" }', ...files })) {
    mkdirSync(dirname(join(dir, file)), { recursive: true });
    writeFileSync(join(dir, file), text);
  }
  const run = spawnSync(bin, ['bundle', '--app', '--config', 'vite.config.js', ...args], { cwd: dir, encoding: 'utf8' });
  const list = (folder) => (existsSync(join(dir, folder)) ? readdirSync(join(dir, folder), { recursive: true, withFileTypes: true }).filter((e) => e.isFile()).map((e) => join(e.parentPath, e.name).slice(join(dir, folder).length + 1).replaceAll('\\', '/')).sort() : []);
  return { ...run, dir, files: list('dist'), log: existsSync(join(dir, 'hooks.log')) ? readFileSync(join(dir, 'hooks.log'), 'utf8').trim().split('\n') : [] };
};
const node = (dir, code) => spawnSync(process.execPath, ['--input-type=module', '--no-warnings', '-e', code], { cwd: dir, encoding: 'utf8' });

const sources = {
  'server.js': "import { from } from 'virtual:from';\nimport { hidden } from './hidden.js';\nexport const page = () => from + ' ' + import.meta.env.SSR + ' ' + hidden + ' ' + KNOWN;\n",
  'client.js': "import './style.css';\nimport { from } from 'virtual:from';\nconsole.log(from, import.meta.env.SSR, KNOWN);\n",
  'worker.js': "import { from } from 'virtual:from';\nconsole.log(from, KNOWN);\n",
  'hidden.js': "export const hidden = 'hidden';\n",
  'style.css': 'p { color: teal }\n',
};
const plugin = `
import { appendFileSync } from 'node:fs';
const log = (line) => appendFileSync('hooks.log', line + '\\n');
let instances = 0;
export const framework = () => {
  const seen = [];
  const me = ++instances;
  return {
    name: 'framework',
    config: { order: 'pre', handler: () => (log('config ' + me), { environments: {
      ssr: { build: { outDir: 'dist/server', rolldownOptions: { input: 'server.js' } }, define: { KNOWN: '"not yet"' } },
      client: { build: { outDir: 'dist/client', sourcemap: true, rolldownOptions: { input: 'client.js' } }, define: { KNOWN: '"not yet"' } },
      worker: { consumer: 'client', build: { outDir: 'dist/worker', rolldownOptions: { input: 'worker.js' } }, define: { KNOWN: '"worker"' } },
    } }) },
    configResolved: (config) => log('configResolved ' + me + ' ' + Object.keys(config.environments).join() + ' ' + config.configFile.split(/[\\\\/]/).pop()),
    resolveId: (id) => (id === 'virtual:from' ? '\\0from' : null),
    load(id) { if (id === '\\0from') return 'export const from = ' + JSON.stringify(this.environment.name) + ';'; },
    transform(code, id) { seen.push(this.environment.name + ':' + id.split(/[\\\\/]/).pop().replace('\\0', '')); },
    BUILD
  };
};
`;

// A framework: the server first, then the page with what the server's build showed, then the rest. All with one instance of the plugin.
{
  const hook = `async buildApp(builder) {
      const { output } = await builder.build(builder.environments.ssr);
      const chunk = output.find((f) => f.type === 'chunk' && f.isEntry);
      const modules = Object.keys(chunk.modules).map((id) => id.split(/[\\\\/]/).pop().replace('\\0', '')).sort().join();
      builder.environments.client.config.define.KNOWN = JSON.stringify('knows ' + modules);
      const client = await builder.build(builder.environments.client);
      log('client ' + client.output.map((f) => f.type + ':' + f.fileName).sort().join());
      log('seen ' + [...new Set(seen)].sort().join());
    },`;
  const config = "import { framework } from './framework.js';\nimport { appendFileSync } from 'node:fs';\nexport default () => ({ builder: { sharedConfigBuild: true }, plugins: [framework(), { name: 'last', buildApp: { order: 'post', async handler(builder) { if (!builder.environments.worker.isBuilt) await builder.build(builder.environments.worker); appendFileSync('hooks.log', 'post\\n'); } } }] });\n";
  for (const flags of [[], ['--minify']]) {
    const label = flags.length ? ' (minified)' : '';
    rmSync(join(top, `shared${flags.length}`), { recursive: true, force: true });
    const built = app(`shared${flags.length}`, { ...sources, 'framework.js': plugin.replace('BUILD', hook), 'vite.config.js': config }, ...flags);
    check(`an app builds${label}`, built.status === 0, built.stderr);
    check(`each environment has its folder${label}`, built.files.join(' ') === 'client/client.css client/client.css.map client/client.js client/client.js.map server/server.js worker/worker.js', built.files.join(' '));
    check(`the config is read once, and the hooks see every build${label}`, built.log.join('|') === 'config 1|configResolved 1 client,ssr,worker vite.config.js|client asset:client.css,chunk:client.js|seen client:client.js,client:from,client:style.css,ssr:from,ssr:hidden.js,ssr:server.js|post', built.log.join('|'));
    if (built.status !== 0) continue;
    const said = node(built.dir, "const { page } = await import('./dist/server/server.js'); console.log(page()); await import('./dist/client/client.js'); await import('./dist/worker/worker.js');");
    check(`the builds run, and the page has what the server's build showed${label}`, said.stdout === 'ssr true hidden not yet\nclient false knows from,hidden.js,server.js\nworker worker\n', said.stdout + said.stderr);
    // (`export { page }` and `console.log(a, b)` have spaces that minifying takes out.)
    const text = (file) => readFileSync(join(built.dir, 'dist', file), 'utf8');
    check(`only what is for the browser is minified${label}`, /export \{ /.test(text('server/server.js')) && /, /.test(text('client/client.js')) === !label, text('server/server.js') + text('client/client.js'));
  }
}

// No hook, and nothing shared: every environment is built, each with a config and plugins of its own, but for those that ask to be shared.
{
  const config = `import { framework } from './framework.js';\nimport { appendFileSync } from 'node:fs';\nexport default () => { let ends = 0; return { plugins: [framework(), { name: 'shared', sharedDuringBuild: true, closeBundle() { appendFileSync('hooks.log', 'end ' + ++ends + '\\n'); } }] }; };\n`;
  const built = app('apart', { ...sources, 'framework.js': plugin.replace('BUILD', ''), 'vite.config.js': config });
  check('without a hook every environment is built', built.status === 0 && built.files.filter((f) => f.endsWith('.js')).join(' ') === 'client/client.js server/server.js worker/worker.js', built.stderr + built.files.join(' '));
  check('each build has plugins of its own, but for a shared one', built.log.filter((l) => l.startsWith('config ')).join() === 'config 1,config 2,config 3,config 4' && built.log.filter((l) => l.startsWith('end')).join() === 'end 1,end 2,end 3', built.log.join('|'));
}

// The names a config gives: the keys of its input, with folders, and patterns, of which one is a function (as SvelteKit's are).
{
  const config = (chunk) => `export default { environments: {
    client: { build: { outDir: 'dist/client', rolldownOptions: { input: { 'entry/start': 'start.js', 'nodes/0': 'node.js' }, output: { entryFileNames: 'app/[name].[hash].js', chunkFileNames: ${chunk}, assetFileNames: 'app/assets/[name].[hash][extname]' } } } },
    ssr: { build: { outDir: 'dist/server', rolldownOptions: { input: { index: 'node.js', 'entries/page': 'start.js' }, output: { entryFileNames: '[name].js', chunkFileNames: 'chunks/[name].js' } } } },
  } };`;
  const files = {
    'start.js': "import { shared } from './shared.js';\nimport './start.css';\nconsole.log('start', shared);\nawait import('./special.js');\n",
    'node.js': "import { shared } from './shared.js';\nconsole.log('node', shared);\n",
    'shared.js': "export const shared = ['shared'].join();\n",
    'special.js': "console.log('special');\n",
    'start.css': 'p { background: url(./big.png) }\n',
    'big.png': 'x'.repeat(9000),
  };
  const built = app('names', { ...files, 'vite.config.js': config("(chunk) => (chunk.name === 'special' ? 'app/fixed.js' : 'app/chunks/[hash].js')") });
  const shape = built.files.map((f) => f.replace(/\b[0-9a-z]{8}(?=\.)/, 'HASH')).sort().join(' ');
  check('files are named as the config says', built.status === 0 && shape === 'client/app/assets/big.HASH.png client/app/assets/start.HASH.css client/app/chunks/HASH.js client/app/entry/start.HASH.js client/app/fixed.js client/app/nodes/0.HASH.js server/chunks/shared.js server/chunks/special.js server/entries/page.js server/index.js', shape + built.stderr);
  const start = built.files.find((f) => f.includes('entry/start'));
  const said = node(built.dir, `await import('./dist/${start}'); await import('./dist/server/entries/page.js');`);
  check('files with those names load one another', said.stdout === 'start shared\nspecial\nstart shared\nspecial\n', said.stdout + said.stderr);
  const sheet = built.files.find((f) => f.endsWith('.css'));
  check('a sheet finds its image from its folder', sheet && /url\(\.\/big\.[0-9a-z]{8}\.png\)/.test(readFileSync(join(built.dir, 'dist', sheet), 'utf8')), sheet && readFileSync(join(built.dir, 'dist', sheet), 'utf8'));
  const outside = app('outside', { ...files, 'vite.config.js': config("() => '../../[name].js'") });
  check('a name outside the output folder is refused', outside.status !== 0 && outside.stderr.includes('not one of a file in the output folder'), outside.stderr);
}

// Vite's manifest: which file each source became and what it loads. The expected text is what Vite 8.3.7 writes for this project, but for the hashes.
{
  const built = app('manifest', {
    'src/start.js': "import { shared } from './shared.js'; import './start.css'; import big from './big.png'; console.log('start', shared, big); import('./special.js'); import('./styled.js');",
    'src/node.js': "import { shared } from './shared.js'; import './both.css'; console.log('node', shared); export const x = 1;",
    'src/shared.js': "import './both.css'; export const shared = ['shared'].join();",
    'src/special.js': "console.log('special');",
    'src/styled.js': "import './lazy.css'; console.log('styled');",
    'src/start.css': 'p { background: url(./big.png) }',
    'src/both.css': 'b { color: teal }',
    'src/lazy.css': 'i { color: red }',
    'src/only.css': 'u { color: blue }',
    'src/big.png': 'x'.repeat(9000),
    'vite.config.js': `const seen = [];
const output = { entryFileNames: 'app/[name].[hash].js', chunkFileNames: 'app/chunks/[name].[hash].js', assetFileNames: 'app/assets/[name].[hash][extname]' };
export default { build: { manifest: true }, environments: {
  client: { build: { outDir: 'dist/client', rolldownOptions: { input: { 'entry/start': 'src/start.js', 'nodes/0': 'src/node.js', only: 'src/only.css' }, output } } },
  ssr: { build: { outDir: 'dist/server', manifest: 'server.json', rolldownOptions: { input: { index: 'src/node.js', page: 'src/start.js' }, output: { ...output, entryFileNames: '[name].js' } } } },
}, plugins: [{ name: 'see', generateBundle(_, bundle) { for (const f of Object.values(bundle)) if (f.type === 'chunk' && !(f.viteMetadata.importedCss instanceof Set)) throw new Error('no metadata'); } }] };`,
  });
  check('a build with a manifest works', built.status === 0, built.stderr);
  if (built.status === 0) {
    const read = (file) => JSON.parse(readFileSync(join(built.dir, 'dist', file), 'utf8').replace(/\.[0-9a-z]{8}(?=\.(?:js|css|png)")/g, '.HASH'));
    // (Names with a hash in them sort differently from build to build.)
    const sorted = (o) => JSON.stringify(Object.entries(o).sort(([a], [b]) => (a < b ? -1 : 1)));
    const same = (a, b) => sorted(a) === sorted(b);
    const client = read('client/.vite/manifest.json');
    const styled = { file: 'app/chunks/styled.HASH.js', name: 'styled', src: 'src/styled.js', isDynamicEntry: true, css: ['app/assets/styled.HASH.css'] };
    const special = { file: 'app/chunks/special.HASH.js', name: 'special', src: 'src/special.js', isDynamicEntry: true };
    const shared = { file: 'app/chunks/shared.HASH.js', name: 'shared', css: ['app/assets/shared.HASH.css'] };
    const start = { imports: ['_shared.HASH.js'], dynamicImports: ['src/special.js', 'src/styled.js'], css: ['app/assets/start.HASH.css'], assets: ['app/assets/big.HASH.png'] };
    check('the manifest is as Vite writes it', same(client, {
      '_shared.HASH.css': { file: 'app/assets/shared.HASH.css', src: '_shared.HASH.css' },
      '_shared.HASH.js': shared,
      'src/big.png': { file: 'app/assets/big.HASH.png', src: 'src/big.png' },
      'src/node.js': { file: 'app/nodes/0.HASH.js', name: 'nodes/0', src: 'src/node.js', isEntry: true, imports: ['_shared.HASH.js'] },
      'src/only.css': { file: 'app/assets/only.HASH.css', name: 'only', names: ['only.css'], src: 'src/only.css', isEntry: true },
      'src/special.js': special,
      'src/start.js': { file: 'app/entry/start.HASH.js', name: 'entry/start', src: 'src/start.js', isEntry: true, ...start },
      'src/styled.js': styled,
    }), JSON.stringify(client));
    // A server's build names the sheets and files of the page's, and does not write them.
    const server = read('server/server.json');
    check("a server's manifest names files it does not write", same(server, {
      '_shared.HASH.js': shared,
      'src/node.js': { file: 'index.js', name: 'index', src: 'src/node.js', isEntry: true, imports: ['_shared.HASH.js'] },
      'src/special.js': special,
      'src/start.js': { file: 'page.js', name: 'page', src: 'src/start.js', isEntry: true, ...start, css: ['app/assets/page.HASH.css'] },
      'src/styled.js': styled,
    }) && !built.files.some((f) => f.startsWith('server/') && /\.(?:css|png)$/.test(f)), JSON.stringify(server) + built.files.join(' '));
  }
}

// What goes wrong is said, and the command fails.
{
  const broken = app('broken', { ...sources, 'server.js': "import './nowhere.js';\n", 'framework.js': plugin.replace('BUILD', ''), 'vite.config.js': "import { framework } from './framework.js';\nexport default { plugins: [framework()] };\n" });
  check('a build that fails fails the app', broken.status !== 0 && broken.stderr.includes('nowhere.js') && broken.stderr.includes('the build of the environment "ssr" failed'), broken.stderr);
  const thrown = app('thrown', { ...sources, 'vite.config.js': "export default { plugins: [{ name: 'bad', buildApp() { throw new Error('no such app'); } }] };\n" });
  check('a hook that throws fails the app', thrown.status !== 0 && thrown.stderr.includes('no such app'), thrown.stderr);
  const refused = spawnSync(bin, ['bundle', '--app', 'client.js', '--config', 'vite.config.js'], { cwd: thrown.dir, encoding: 'utf8' });
  check('an entry with --app is refused', refused.status === 2 && refused.stderr.includes('--app builds every environment'), refused.stderr);
}

console.log(failed ? `${failed} of ${checks} checks failed (${top})` : `all ${checks} app build checks pass`);
if (!failed) try { rmSync(top, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch {} // Windows may still hold a file of a process that just ended
process.exit(failed ? 1 : 0);
