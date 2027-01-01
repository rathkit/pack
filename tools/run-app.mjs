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
  const run = spawnSync(bin, ['bundle', '--app', '--config', 'vite.config.js', ...args], { cwd: dir, encoding: 'utf8', timeout: 120000 });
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
    check(`each environment has its folder${label}`, built.files.join(' ').replace(/-[0-9a-z]{8}\.css/g, '-HASH.css') === 'client/assets/client-HASH.css client/assets/client-HASH.css.map client/client.js client/client.js.map server/server.js worker/worker.js', built.files.join(' '));
    check(`the config is read once, and the hooks see every build${label}`, built.log.join('|').replace(/-[0-9a-z]{8}\.css/g, '-HASH.css') === 'config 1|configResolved 1 client,ssr,worker vite.config.js|client asset:assets/client-HASH.css,asset:assets/client-HASH.css.map,asset:client.js.map,chunk:client.js|seen client:client.js,client:from,client:style.css,ssr:from,ssr:hidden.js,ssr:server.js|post', built.log.join('|'));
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
  check('a sheet has the address of its image from the base of the site', sheet && /url\(\/app\/assets\/big\.[0-9a-z]{8}\.png\)/.test(readFileSync(join(built.dir, 'dist', sheet), 'utf8')), sheet && readFileSync(join(built.dir, 'dist', sheet), 'utf8'));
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

// What a framework's config says of all its builds, and of the addresses in them (this is how SvelteKit uses Vite).
{
  const built = app('kit', {
    'src/start.js': "import big from './big.png'; export const go = () => import('./page.js').then((m) => m.name); export { big };",
    'src/page.js': "import './page.css'; import { shared } from './shared.js'; export const name = 'page ' + shared;",
    'src/other.js': "import { shared } from './shared.js'; import './shared.css'; import { version } from '#version'; export default [shared, version];",
    'src/shared.js': "import './shared.css'; export const shared = ['shared'].join();",
    'src/page.css': 'p { background: url(./big.png) }',
    'src/shared.css': 'b { color: teal }',
    'src/big.png': 'x'.repeat(9000),
    'static/robots.txt': 'all',
    'static/deep/icon.txt': 'icon',
    'version.js': "export const version = 'v1';",
    'vite.config.js': `export default {
  base: '/site/', publicDir: 'static',
  build: { rolldownOptions: { external: ['#version'], output: { entryFileNames: 'app/[name].js', chunkFileNames: 'app/chunks/[name].js', assetFileNames: 'app/assets/[name][extname]', paths: { '#version': '../../../../version.js' } } } },
  experimental: { renderBuiltUrl: (file, { hostType, ssr }) => (hostType === 'js' && !ssr ? { relative: true } : hostType === 'css' ? '/cdn/' + file : undefined) },
  environments: {
    client: { build: { outDir: 'dist/client', rolldownOptions: { preserveEntrySignatures: 'strict', input: { 'pages/_page+[id]': 'src/start.js', 'pages/other': 'src/other.js' } } } },
    ssr: { build: { outDir: 'dist/server', rolldownOptions: { input: { index: 'src/start.js' } } } },
  },
};`,
  });
  check("the config's own build settings are those of every environment", built.status === 0 && built.files.includes('client/app/pages/other.js') && built.files.includes('server/app/index.js'), built.stderr + built.files.join(' '));
  check('what a file name may not have is left out of it', built.files.includes('client/app/pages/_page__id_.js'), built.files.join(' '));
  check('the public folder is copied beside every environment, as in Vite', ['client', 'server'].every((dir) => built.files.includes(`${dir}/robots.txt`) && built.files.includes(`${dir}/deep/icon.txt`)), built.files.join(' '));
  if (built.status === 0) {
    const sheet = built.files.filter((f) => f.endsWith('.css')).map((f) => readFileSync(join(built.dir, 'dist', f), 'utf8')).join('\n');
    check('renderBuiltUrl gives the address in a sheet', sheet.includes('/cdn/app/assets/big.png'), sheet);
    // A page with one of the sheets in it already. A sheet is loaded a moment after it is asked for, or not at all.
    const said = node(built.dir, `
      const links = [], log = [];
      const link = (rel, href) => ({ rel, href, remove() { links.splice(links.indexOf(this), 1); } });
      const from = (await import('node:url')).pathToFileURL('dist/client/app').href + '/';
      globalThis.document = {
        querySelector: () => null,
        querySelectorAll: (which) => links.filter((l) => which.includes(l.rel)),
        createElement: () => link(),
        head: { appendChild(l) { links.push(l); if (l.rel === 'stylesheet') setTimeout(() => { log.push(l.href.slice(from.length)); l.href.includes(globalThis.broken) ? l.onerror() : l.onload(); }, 5); } },
      };
      const start = await import('./dist/client/app/pages/_page__id_.js');
      console.log(start.big.slice(from.length), (await import('./dist/client/app/pages/other.js')).default.join());
      globalThis.broken = 'page.css';
      await start.go().then(() => console.log('no error'), (e) => console.log(/style sheet .*page\\.css/.test(e.message)));
      globalThis.broken = 'nothing'; log.length = 0;
      console.log(await start.go(), log.join());
      log.length = 0;
      console.log(await start.go(), log.length);
      delete globalThis.document;
      console.log(await start.go());
      const server = await import('./dist/server/app/index.js');
      console.log(await server.go(), server.big);`);
    check("a lazy page's sheets are loaded before it, once each", said.stdout === 'assets/big.png shared,v1\ntrue\npage shared assets/page.css\npage shared 0\npage shared\npage shared /site/app/assets/big.png\n', said.stdout + said.stderr);
  }
}

// How an environment's output is cut into files: one script with one sheet (as SvelteKit's `inline` and its service worker), or by groups.
{
  const files = {
    'src/start.js': "import big from './big.png'; import './start.css'; import { a } from './lib/a.js'; if (import.meta.hot) import.meta.hot.accept(); export const go = () => import('./page.js').then((m) => m.name); export { big, a };",
    'src/page.js': "import './page.css'; import { b } from './lib/b.js'; export const name = 'page ' + b;",
    'src/lib/a.js': "import { deep } from '../deep.js'; export const a = ['a'].join() + deep;",
    'src/lib/b.js': "export const b = ['b'].join();",
    'src/deep.js': "export const deep = ['deep'].join();",
    'src/start.css': 'b { color: teal }',
    'src/page.css': 'p { background: url(./big.png) }',
    'src/big.png': 'x'.repeat(9000),
  };
  const names = "entryFileNames: '[name].js', chunkFileNames: 'chunks/[name].js', assetFileNames: 'assets/[name][extname]'";
  const built = app('one', { ...files, 'vite.config.js': `export default {
  base: './', build: { rolldownOptions: { output: { ${names} } } },
  plugins: [{ name: 'see', generateBundle(_, bundle) { if (this.environment.name === 'client') console.error('SEEN', Object.values(bundle).filter((f) => f.type === 'asset').map((f) => f.names.join()).sort().join(' ')); } }],
  environments: {
    client: { build: { outDir: 'dist/client', cssCodeSplit: false, rolldownOptions: { preserveEntrySignatures: 'strict', input: 'src/start.js', output: { format: 'iife', name: 'site.app', codeSplitting: false } } } },
    worker: { consumer: 'client', build: { outDir: 'dist/worker', rolldownOptions: { input: { worker: 'src/lib/a.js' }, output: { inlineDynamicImports: true } } } },
    ssr: { build: { outDir: 'dist/server', cssCodeSplit: false, emitAssets: true, rolldownOptions: { input: { index: 'src/start.js' } } } },
  },
};` });
  check('an environment can be one script with one sheet', built.status === 0 && built.files.filter((f) => !f.startsWith('server/')).sort().join(' ') === 'client/assets/big.png client/assets/style.css client/start.js worker/worker.js', built.stderr + built.files.join(' '));
  check('plugins know a sheet by its name', built.stderr.includes('SEEN big.png style.css'), built.stderr);
  check('a server has one sheet as well', built.files.filter((f) => f.startsWith('server/') && f.endsWith('.css')).join() === 'server/assets/style.css' && built.files.includes('server/chunks/page.js'), built.files.join(' '));
  if (built.status === 0) {
    const script = readFileSync(join(built.dir, 'dist/client/start.js'), 'utf8');
    check('a build has no hot modules', !script.includes('import.meta'), script);
    const said = node(built.dir, `
      import { runInThisContext } from 'node:vm'; import { readFileSync } from 'node:fs';
      const run = (document) => { globalThis.document = document; runInThisContext(readFileSync('dist/client/start.js', 'utf8')); return site.app; };
      const app = run({ baseURI: 'https://a.b/deep/', currentScript: { tagName: 'SCRIPT', src: 'https://a.b/js/start.js' } });
      console.log(app.big, app.a, await app.go());
      console.log(run({ baseURI: 'https://a.b/deep/', currentScript: { tagName: 'IMG', src: 'https://c.d/' } }).big, run({ baseURI: 'https://a.b/deep/', currentScript: null }).big);`);
    check('a classic script has a global name with dots and knows its address', said.stdout === 'https://a.b/js/assets/big.png adeep page b\nhttps://a.b/deep/assets/big.png https://a.b/deep/assets/big.png\n', said.stdout + said.stderr);
  }
  const grouped = (name, output) => {
    const made = app(name, { ...files, 'vite.config.js': `export default { environments: { client: { build: { outDir: 'dist', rolldownOptions: { preserveEntrySignatures: 'strict', input: { index: 'src/start.js' }, output: { ${names}, ${output} } } } } } };` });
    const said = node(made.dir, "import('./dist/index.js').then(async (m) => console.log(m.a, await m.go()))");
    const holds = Object.fromEntries(made.files.filter((f) => f.endsWith('.js')).map((f) => [f, ['a', 'b', 'deep'].filter((w) => readFileSync(join(made.dir, 'dist', f), 'utf8').includes(`["${w}"]`) || readFileSync(join(made.dir, 'dist', f), 'utf8').includes(`['${w}']`)).join('+')]));
    return `${said.stdout.trim()} ${Object.entries(holds).filter(([, v]) => v).map(([f, v]) => `${f}=${v}`).sort().join(' ')}${made.status === 0 ? '' : made.stderr}`;
  };
  const expect = (name, got, wanted) => check(name, got === wanted, got);
  expect('a group with a pattern has what its modules import', grouped('pattern', "codeSplitting: { groups: [{ name: 'lib', test: /[\\\\/]lib[\\\\/]/ }] }"), 'adeep page b chunks/lib.js=a+b+deep');
  expect('a group can leave out what its modules import', grouped('bare', "codeSplitting: { groups: [{ name: 'lib', test: 'lib/a.js', includeDependenciesRecursively: false }, { name: 'rest', test: (id) => id.endsWith('deep.js') }] }"), 'adeep page b chunks/lib.js=a chunks/page.js=b chunks/rest.js=deep');
  expect('a group of a higher priority goes first', grouped('first', "codeSplitting: { groups: [{ name: 'lib', test: 'lib/' }, { name: 'deep', test: 'deep', priority: 2 }] }"), 'adeep page b chunks/deep.js=deep chunks/lib.js=a+b');
  expect('a group too small is left out', grouped('small', "codeSplitting: { groups: [{ name: 'lib', test: 'lib/', minSize: 100000 }] }"), 'adeep page b chunks/page.js=b index.js=a+deep');
  expect('a function names groups', grouped('named', "codeSplitting: { groups: [{ name: (id) => id.match(/lib.(\\w)/)?.[1] }] }"), 'adeep page b chunks/a.js=a+deep chunks/b.js=b');
  expect('manualChunks names groups', grouped('manual', "manualChunks: (id) => (id.includes('lib/') ? 'lib' : undefined)"), 'adeep page b chunks/lib.js=a+b+deep');
}

// A worker is a program of the page: the build for the browser makes it, named as `worker.rolldownOptions` says, and a server starts none. One that a
// server asks for by name (`?worker&url`) is the same file.
{
  const files = {
    'main.js': "import Inline from './w.js?worker&inline'; export const start = () => [new Worker(new URL('./w.js', import.meta.url), { type: 'module' }), new Inline()];",
    'w.js': "import { shared } from './shared.js'; const [{ late }, data] = await Promise.all([import('./late.js'), import('./data.json')]); postMessage(shared + ' ' + late + ' ' + data.default.text);",
    'late.js': "import { shared } from './shared.js'; export const late = 'LATE_CODE after ' + shared;",
    'shared.js': "export const shared = 'shared by both'.repeat(2);",
    'data.json': '{ "text": "LATE_DATA" }',
  };
  const config = (worker) => `export default { worker: ${worker}, environments: { client: { build: { outDir: 'dist', rolldownOptions: { preserveEntrySignatures: 'strict', input: 'main.js' } } } } };`;
  for (const [what, worker, split] of [['', '{ format: "es" }', true], [' unless it is not an ES module', '{}', false], [' unless the config says one file', '{ format: "es", rolldownOptions: { output: { codeSplitting: false } } }', false]]) {
    const built = app(`worker-files-${split}-${what.length}`, { ...files, 'vite.config.js': config(worker) }, '--minify');
    const script = built.files.find((f) => /assets\/w-[0-9a-z]{8}\.js$/.test(f));
    const text = script ? readFileSync(join(built.dir, 'dist', script), 'utf8') : '';
    check(`a worker loads later what it asks for with import()${what}`, built.status === 0 && !!script && split === !/LATE_/.test(text), built.stderr + built.files.join(' ') + text.slice(0, 300));
    const said = script ? node(built.dir, `globalThis.postMessage = console.log; await import('./dist/${script}');`) : { stdout: '', stderr: '' };
    check(`that worker runs${what}`, said.stdout === 'shared by bothshared by both LATE_CODE after shared by bothshared by both LATE_DATA\n', said.stdout + said.stderr);
    check(`every script has its extension${what}`, built.files.every((f) => f.endsWith('.js')), built.files.join(' '));
    // The text of an inline worker is in the page's script, where no file is beside it.
    const page = readFileSync(join(built.dir, 'dist', built.files.find((f) => /main-?[0-9a-z]*\.js$/.test(f))), 'utf8');
    check(`an inline worker is whole${what}`, /LATE_CODE/.test(page) && /LATE_DATA/.test(page), page.slice(0, 300));
  }
}
{
  const built = app('workers', {
    'start.js': "export const start = () => new Worker(new URL('./worker.js', import.meta.url), { type: 'module' });",
    'server.js': "import url from './worker.js?worker&url'; import { start } from './start.js'; export { url, start };",
    'data.bin': 'data beside',
    'worker.js': "import { where } from 'where'; const message = import.meta.env.SSR ? 'server' : 'page'; postMessage(message + ' ' + where + ' ' + process.env.NODE_ENV + ' ' + new URL('./data.bin', import.meta.url).href.split('/dist/')[1].replace(/-[0-9a-z]{8}/, ''));",
    'node_modules/where/package.json': '{ "name": "where", "type": "module", "exports": { "node": "./node.js", "browser": "./browser.js", "default": "./node.js" } }',
    'node_modules/where/node.js': "export const where = 'node';",
    'node_modules/where/browser.js': "export const where = 'browser';",
    'vite.config.js': `export default { build: { assetsInlineLimit: 0 }, worker: { rolldownOptions: { output: { entryFileNames: 'work/[name]-[hash].js' } } }, environments: {
      client: { build: { outDir: 'dist/client', rolldownOptions: { input: 'start.js' } } },
      ssr: { build: { outDir: 'dist/server', emitAssets: true, rolldownOptions: { input: 'server.js' } } },
      alone: { consumer: 'server', build: { outDir: 'dist/alone', emitAssets: true, rolldownOptions: { input: 'start.js' } } },
    } };`,
  }, '--minify');
  const workers = built.files.filter((f) => f.includes('work/worker-'));
  check('a server has a worker it asks for by name, and no other', built.status === 0 && !built.files.some((f) => f.startsWith('alone/') && f.includes('worker')) && workers.length === 2 && /\/work\/worker-[0-9a-z]{8}\.js$/.test(workers[0]) && workers[0].replace(/^\w+\//, '') === workers[1].replace(/^\w+\//, ''), built.stderr + built.files.join(' '));
  if (workers.length) {
    const said = node(built.dir, `globalThis.postMessage = console.log; await import('./dist/${workers.find((f) => f.startsWith('server/'))}');`);
    check('a worker of a server build is a program of the page', said.stdout === 'page browser production server/assets/data.bin\n', said.stdout + said.stderr);
  }
}

// A `config` hook gets what the hooks before it returned, and may wrap it.
{
  const built = app('wrapped', { 'client.js': 'console.log(1);', 'vite.config.js': `export default { plugins: [
    { name: 'builds', config: () => ({ builder: { async buildApp(builder) { console.error('inner'); await builder.build(builder.environments.client); } }, environments: { client: { build: { outDir: 'dist', rolldownOptions: { input: 'client.js' } } } } }) },
    { name: 'wraps', config: { order: 'post', handler: ({ builder: { buildApp } = {} }) => ({ builder: { async buildApp(builder) { console.error('before'); await buildApp?.(builder); console.error('after'); } } }) } },
  ] };` });
  const order = built.stderr.split('\n').filter((line) => /^(before|inner|after)$/.test(line)).join(' ');
  check('a config hook wraps the buildApp of another plugin', built.status === 0 && order === 'before inner after', built.stderr);
}

// An entry with a query: the file is found without it, and hooks see the whole name.
{
  const built = app('queried', { 'page.js': "export const page = 'page';", 'vite.config.js': `export default {
    environments: { client: { build: { outDir: 'dist', rolldownOptions: { input: ['page.js?route'], preserveEntrySignatures: 'exports-only' } } } },
    plugins: [{ name: 'route', transform: (code, id) => (id.endsWith('page.js?route') ? code + " export const route = 'route';" : null) }],
  };` });
  const file = built.files.find((f) => f.endsWith('.js'));
  const said = file ? node(built.dir, `const m = await import('./dist/${file}'); console.log(m.page, m.route);`) : built;
  check('an entry can have a query', built.status === 0 && /^[^?]+$/.test(file ?? '?') && said.stdout === 'page route\n', built.stderr + built.files.join() + said.stdout + said.stderr);
}

// `NODE_ENV` is there before the config is read, so what a config loads does not decide it for the page.
{
  const built = app('node-env', { 'client.js': 'console.log(process.env.NODE_ENV);', 'vite.config.js': "process.env.NODE_ENV ??= 'development';\nexport default { environments: { client: { build: { outDir: 'dist', rolldownOptions: { input: 'client.js' } } } } };" });
  check('a config that defaults NODE_ENV does not make a development build', built.files.length > 0 && readFileSync(join(built.dir, 'dist', built.files[0]), 'utf8').includes('"production"'), built.stderr);
}

// Plugins without `enforce: 'pre'` get JavaScript, as in Vite; a module they leave alone is bundled from its source.
{
  const built = app('compiled', {
    'start.tsx': "import { Kind } from './kind'; import type { Shape } from './nowhere'; const h = (t: string, p: object) => t + JSON.stringify(p); export const page = <h1 id=\"a\">{Kind.B satisfies number}</h1> as Shape;",
    'kind.ts': 'export enum Kind { A, B }',
    'node_modules/react/package.json': '{ "name": "react", "type": "module", "exports": { "./jsx-runtime": "./jsx.js" } }',
    'node_modules/react/jsx.js': 'export const jsx = (tag, props) => tag + JSON.stringify(props); export const jsxs = jsx; export const Fragment = "";',
    'vite.config.js': `const seen = (name, enforce) => ({ name, enforce, transform(code, id) { if (/\\.tsx?$/.test(id)) console.error(name, id.split(/[\\\\/]/).pop(), /satisfies|enum/.test(code) ? 'source' : 'js'); } });
      export default { environments: { client: { build: { outDir: 'dist', rolldownOptions: { input: 'start.tsx', preserveEntrySignatures: 'exports-only' } } } },
      plugins: [seen('normal'), seen('first', 'pre'), { name: 'adds', enforce: 'post', transform: (code, id) => (id.endsWith('.tsx') ? { code: code + ' export const added = _jsx("i", {});', map: null } : null) }] };`,
  });
  const lines = built.stderr.split('\n').filter((line) => /^(first|normal) /.test(line)).sort().join();
  check('plugins get JavaScript unless they come first', lines === 'first kind.ts source,first start.tsx source,normal kind.ts js,normal start.tsx js', built.stderr);
  const file = built.files.find((f) => f.endsWith('.js'));
  const said = file ? node(built.dir, `const m = await import('./dist/${file}'); console.log(m.page, m.added);`) : built;
  check('what a plugin makes of the JavaScript is bundled', said.stdout === 'h1{"id":"a","children":1} i{}\n', built.stderr + said.stdout + said.stderr);
  check('an enum no plugin changed is still written as its values', file && !readFileSync(join(built.dir, 'dist', file), 'utf8').includes('Kind'), file && readFileSync(join(built.dir, 'dist', file), 'utf8'));
}

// So does a project with a compiler for style sheets: what Pack does for those comes before the plugins, and is no reason to compile a script.
{
  const built = app('jsx-kept', {
    'start.jsx': 'export const page = <h1/>;',
    'a.less': '@c: red; h1 { color: @c }',
    'main.js': "import './a.less'; export { page } from './start.jsx';",
    'node_modules/less/package.json': '{ "name": "less", "main": "less.js" }',
    'node_modules/less/less.js': "module.exports = { render: async (text) => ({ css: text.replace('@c: red;', '').replace('@c', 'red'), imports: [] }) };",
    'vite.config.js': `export default { environments: { client: { build: { outDir: 'dist', rolldownOptions: { input: 'main.js', preserveEntrySignatures: 'exports-only' } } } },
      plugins: [{ name: 'own-jsx', enforce: 'pre', transform: (code, id) => (id.endsWith('.jsx') ? { code: code.replace('<h1/>', '"own"'), map: null } : null) }] };`,
  });
  const file = built.files.find((f) => f.endsWith('.js'));
  const said = file ? node(built.dir, `const m = await import('./dist/${file}'); console.log(m.page);`) : built;
  const sheet = built.files.find((f) => f.endsWith('.css'));
  check('a plugin that compiles JSX itself gets it as written beside a compiler for style sheets', said.stdout === 'own\n', built.stderr + said.stderr);
  check('and the style sheet is compiled', sheet && /color: ?red/.test(readFileSync(join(built.dir, 'dist', sheet), 'utf8')), built.stderr);
}

// Hooks run in the order they ask for (`order`), Vite's own steps between them; the shapes here are those of Nuxt's plugins.
{
  const input = (file, more = '') => `environments: { client: { build: { outDir: 'dist', rolldownOptions: { input: '${file}', preserveEntrySignatures: 'exports-only' } } } }${more}`;
  const says = (built, code) => {
    const file = built.files.find((f) => f.endsWith('.js'));
    const run = file ? node(built.dir, `const m = await import('./dist/${file}'); ${code}`) : built;
    return run.stdout + (run.status === 0 ? '' : run.stderr);
  };
  const ordered = app('ordered', { 'a.js': "export { x } from 'virtual:x'; export const own = 'own';", 'vite.config.js': `export default { ${input('a.js')}, plugins: [
    { name: 'late', resolveId: { order: 'post', handler: (id) => (id === 'virtual:x' ? '\\0late' : null) }, transform: { order: 'post', handler: (code, id) => (id.endsWith('a.js') ? code.replace("'2'", "'3'") : null) } },
    { name: 'plain', resolveId: (id) => (id === 'virtual:x' ? '\\0plain' : null), load: (id) => (id === '\\0first' ? "export const x = 'plain';" : null), transform: (code, id) => (id.endsWith('a.js') ? code.replace("'1'", "'2'") : null) },
    { name: 'first', enforce: 'post', resolveId: { order: 'pre', handler: (id) => (id === 'virtual:x' ? '\\0first' : null) }, load: { order: 'pre', handler: (id) => (id === '\\0first' ? "export const x = 'first';" : null) }, transform: { order: 'pre', handler: (code, id) => (id.endsWith('a.js') ? code.replace("'own'", "'1'") : null) } },
  ] };` });
  check('hooks run in the order they ask for', ordered.status === 0 && says(ordered, 'console.log(m.x, m.own);') === 'first 3\n', ordered.stderr);

  // One plugin keeps its answers, the other asks again from another folder: that must not wait for itself.
  const pinned = app('pinned', {
    'a.js': "export { a } from 'dep'; export { b } from 'lost';",
    'node_modules/dep/package.json': '{ "name": "dep", "type": "module", "exports": "./index.js" }',
    'node_modules/dep/index.js': "export const a = 'dep';",
    'vite.config.js': `import { join } from 'node:path'; const kept = new Map(); const asked = []; process.on('exit', () => {});
      export default { ${input('a.js')}, plugins: [
      { name: 'keeps', enforce: 'pre', resolveId: { order: 'pre', filter: { id: /^dep$/ }, handler(id, importer, options) {
        if (!kept.has(id)) kept.set(id, this.resolve(id, join(process.cwd(), 'package.json'), { ...options, skipSelf: true }));
        return kept.get(id);
      } } },
      { name: 'last', enforce: 'post', async resolveId(id) {
        if (!/^\\w/.test(id)) return null;
        console.error('last was asked for ' + id);
        if (id === 'lost') return '\\0lost';
        return this.resolve(id, join(process.cwd(), 'elsewhere/'), { skipSelf: true });
      }, load: (id) => (id === '\\0lost' ? "export const b = 'found';" : null) },
    ] };`,
  });
  check('a plugin that comes last is asked for what was not found', pinned.status === 0 && says(pinned, 'console.log(m.a, m.b);') === 'dep found\n' && !pinned.stderr.includes('last was asked for dep') && pinned.stderr.includes('last was asked for lost'), `${pinned.signal} ${pinned.stderr}`);

  // The block of a component is a module whose language is at the end of its name; its map leads to the component.
  const component = "<b>\nexport default ('typed' as string);\n</b>\n";
  const blocks = app('blocks', { 'a.js': "import text from './page.part'; export { text };", 'page.part': component, 'vite.config.js': `
    const script = 'page.part?part&type=script&lang.ts';
    export default { ${input('a.js')}, build: { sourcemap: true }, plugins: [{ name: 'parts',
      load(id) { if (id.endsWith(script)) return { code: "export default ('typed' as string);", map: { version: 3, sources: [id.split('?')[0]], sourcesContent: [${JSON.stringify(component)}], names: [], mappings: 'AACA' } }; },
      resolveId(id, importer) { if (id.includes('?part')) return id; },
      transform(code, id) {
        if (id.endsWith('page.part')) return { code: 'export { default } from ' + JSON.stringify(id + '?part&type=script&lang.ts') + '; globalThis.made = 1;', map: { mappings: '' } };
        if (id.endsWith(script) && code.includes('as string')) throw new Error('not compiled');
        if (id.endsWith(script)) return { code: code + '\\n', map: { version: 3, sources: [id], names: [], mappings: 'AAAA' } };
      } }] };` });
  check('the TypeScript block of a component is compiled', blocks.status === 0 && says(blocks, 'console.log(m.text);') === 'typed\n', blocks.stderr);
  const mapFile = blocks.files.find((f) => f.endsWith('.map'));
  const map = mapFile ? JSON.parse(readFileSync(join(blocks.dir, 'dist', mapFile), 'utf8')) : { sources: [] };
  const parts = map.sources.flatMap((source, at) => (source.includes('page.part') ? [[source, map.sourcesContent[at]]] : []));
  check('the map of a component names it once, with its own text', parts.length === 1 && !parts[0][0].includes('?') && parts[0][1] === component, JSON.stringify(parts));

  // A sheet stays whatever a plugin says of its side effects; asked for with `?inline` it is the text of the finished sheet.
  const sheets = app('sheets', {
    'a.js': "import './kept.css'; export { default as text } from './part.css?inline'; export { default as kept } from './dot.png?inline';",
    'kept.css': 'p { color: teal }\n',
    'part.css': '@import "./base.css" screen;\n.a { background: url("./dot.png?x#y") }\n',
    'base.css': '.base { margin: 0px }\n',
    'dot.png': 'png',
    'vite.config.js': `export default { ${input('a.js')}, plugins: [{ name: 'pure', async resolveId(id, importer, options) { if (id.endsWith('kept.css')) return { ...(await this.resolve(id, importer, options)), moduleSideEffects: false }; }, load(id) { if (id.endsWith('kept.css')) return 'p { color: teal }'; } }] };`,
  }, '--minify');
  const sheet = sheets.files.find((f) => f.endsWith('.css'));
  check('a style sheet stays whatever a plugin says of its side effects', sheet && readFileSync(join(sheets.dir, 'dist', sheet), 'utf8').includes('teal'), sheets.stderr + sheets.files.join());
  check('?inline is the text of the finished sheet', says(sheets, 'console.log(m.text); console.log(m.kept);') === '@media screen{.base{margin:0}}.a{background:url("data:image/png;base64,cG5n#y")}\ndata:image/png;base64,cG5n\n', says(sheets, 'console.log(m.text); console.log(m.kept);'));

  // What Vite itself supplies.
  const preload = app('preload', { 'a.js': "import 'vite/modulepreload-polyfill'; console.log('page');", 'vite.config.js': `export default { environments: { client: { build: { outDir: 'dist/client', rolldownOptions: { input: 'a.js' } } }, ssr: { build: { outDir: 'dist/server', rolldownOptions: { input: 'a.js' } } } } };` });
  const [page, server] = ['client/', 'server/'].map((side) => preload.files.filter((f) => f.startsWith(side) && f.endsWith('.js')).map((f) => readFileSync(join(preload.dir, 'dist', f), 'utf8')).join(''));
  check('vite/modulepreload-polyfill is a module, empty on a server', preload.status === 0 && page.includes('modulepreload') && server.includes('page') && !server.includes('modulepreload'), preload.stderr);

  // `outputOptions` may add to the output, whose settings the other hooks read; a group with the tag `$initial` takes what the entry loads at once.
  const grouped = app('grouped', {
    'a.js': "import './a.css'; import { one, both } from './one.js'; import('./later.js'); console.log(one, both());",
    'a.css': 'p { color: teal }\n',
    'one.js': "import './one.css'; import dot from './dot.png'; export const one = 'one of the first ' + dot; export const again = () => import('./both.js'); export { both } from './both.js';",
    'both.js': "import { one } from './one.js'; export const both = () => 'both ways ' + one;",
    'dot.png': 'png',
    'one.css': 'b { color: red }\n',
    'later.js': "import { one } from './one.js'; console.log('loaded later', one);",
    'vite.config.js': `export default { ${input('a.js').replace("input: 'a.js'", "input: 'a.js', output: { assetFileNames: (file) => 'files/' + file.names[0].split('.')[0] + '.[hash].[ext]' }")}, plugins: [{ name: 'groups',
      outputOptions: (options) => ({ ...options, codeSplitting: { groups: [{ name: 'first', tags: ['$initial'] }] } }),
      generateBundle(options, bundle) { console.error('groups', Object.keys(options.codeSplitting)[0], typeof options.assetFileNames, options.assetFileNames({ names: ['x.css'] })); } }] };`,
  });
  const text = (f) => readFileSync(join(grouped.dir, 'dist', f), 'utf8');
  const first = grouped.files.filter((f) => f.endsWith('.js') && text(f).includes('one of the first'));
  check('a group takes what an entry loads at once', grouped.status === 0 && first.length === 1 && /first/.test(first[0]) && !text(first[0]).includes('loaded later') && !grouped.stderr.includes('warning'), grouped.stderr + grouped.files.join());
  // Neither the tag nor what a group's modules import counts what an index file passes on and only another page uses.
  const kitFiles = {
    'a.js': "import { shown } from 'kit'; import { half } from './half.js'; import('./later.js'); console.log(shown, half);",
    'half.js': "import { shown } from 'kit'; export const half = 'half ' + shown;",
    'later.js': "import { calendar } from 'kit'; console.log(calendar);",
    'node_modules/kit/package.json': '{ "name": "kit", "type": "module", "sideEffects": false, "exports": "./index.js" }',
    'node_modules/kit/index.js': "export * from './shown.js'; export { calendar } from './calendar.js';",
    'node_modules/kit/shown.js': "export const shown = 'shown at once';",
    'node_modules/kit/calendar.js': "export const calendar = 'a calendar';",
  };
  for (const [at, [what, group]] of [['the tag $initial', "{ name: 'first', tags: ['$initial'] }"], ['what a group imports', "{ name: 'first', test: /half/ }"]].entries()) {
    const kit = app(`kit${at}`, { ...kitFiles, 'vite.config.js': `export default { ${input('a.js')}, plugins: [{ name: 'groups', outputOptions: (options) => ({ ...options, codeSplitting: { groups: [${group}] } }) }] };` });
    const having = (part) => kit.files.filter((f) => f.endsWith('.js') && readFileSync(join(kit.dir, 'dist', f), 'utf8').includes(part)).join();
    check(`${what}: a part of a package that only another page uses stays out`, kit.status === 0 && /first/.test(having('shown at once')) && /later/.test(having('a calendar')), kit.stderr + kit.files.join() + ' ' + having('a calendar'));
  }
  // The only entry is in the file of what it loads at once, and that file is the entry's: it says what is loaded later.
  const only = (name, signatures) => app(name, { 'a.js': "import { one } from './one.js'; export const start = 'the entry ' + one; import('./later.js').then((m) => console.log(m.later, one));", 'one.js': "export const one = 'loaded at once';", 'later.js': "import { one } from './one.js'; export const later = 'later ' + one;",
    'vite.config.js': `export default { ${input('a.js').replace('build: {', 'build: { manifest: true,').replace("'exports-only'", signatures)}, plugins: [{ name: 'groups', outputOptions: (options) => ({ ...options, codeSplitting: { groups: [{ name: 'first', tags: ['$initial'] }] } }) }] };` });
  const alone = only('alone', 'false');
  const listed = alone.files.includes('.vite/manifest.json') ? JSON.parse(readFileSync(join(alone.dir, 'dist/.vite/manifest.json'), 'utf8')) : {};
  check('the only entry is in the file of what it loads at once', alone.status === 0 && alone.files.filter((f) => f.endsWith('.js')).length === 2 && listed['a.js']?.isEntry && listed['a.js'].dynamicImports?.join() === 'later.js' && !listed['a.js'].imports, alone.stderr + alone.files.join() + JSON.stringify(listed));
  check('it runs once, and exports only what the rest of the app reads', node(alone.dir, `const m = await import('./dist/${listed['a.js']?.file}'); await new Promise((r) => setTimeout(r, 50)); console.log(Object.keys(m).length, m.start);`).stdout === 'later loaded at once loaded at once\n1 undefined\n', readFileSync(join(alone.dir, 'dist', listed['a.js']?.file ?? 'a.js'), 'utf8'));
  // As Nuxt does, so that the files that import the entry stay the same when only its name changes.
  const renamed = app('renamed', { 'a.js': "import { one } from './one.js'; import('./later.js').then((m) => console.log(m.later, one));", 'one.js': "export const one = 'one';", 'later.js': "import { one } from './one.js'; export const later = 'later ' + one;",
    'vite.config.js': `export default { ${input('a.js').replace("preserveEntrySignatures: 'exports-only'", 'preserveEntrySignatures: false')}, plugins: [{ name: 'entry-name', outputOptions: (options) => ({ ...options, codeSplitting: { groups: [{ name: 'first', tags: ['$initial'] }] } }),
      renderChunk(code, chunk, options, meta) {
        if (meta.chunks[chunk.fileName] !== chunk) throw new Error('not among the chunks: ' + chunk.fileName);
        const entry = Object.values(meta.chunks).find((c) => c.isEntry)?.fileName;
        if (chunk.imports.includes(entry)) return { code: code.replace(/(["'])[./]*a\\.js\\1/, '"#entry"'), map: null };
      } }] };` });
  const importing = renamed.files.filter((f) => f.endsWith('.js') && readFileSync(join(renamed.dir, 'dist', f), 'utf8').includes('"#entry"'));
  check('renderChunk hooks are told of all the chunks', renamed.status === 0 && importing.length === 1 && /later/.test(importing[0]), renamed.stderr + renamed.files.join());
  {
    // Small files are in what refers to them, as Vite writes them.
    const small = (name, limit, more = '') => app(name, {
      'a.js': "import './a.css'; import icon from './icon.svg'; import words from './words.svg'; import dot from './dot.png'; import big from './big.svg'; import own from './own.png?no-inline'; import asked from './big.svg?inline'; import { again } from './again.js'; export { icon, words, dot, big, own, asked, again }; export const url = new URL('./data.bin', import.meta.url).href;",
      'again.js': "import icon from './icon.svg'; export const again = icon;",
      'a.css': 'a { background: url("./icon.svg") } b { background: url(./big.svg) }',
      'icon.svg': '<svg xmlns="http://www.w3.org/2000/svg"\n  width="10%">\n  <path fill="#fff" d="M0 0"/>\n</svg>\n', 'words.svg': '<svg><text>a</text></svg>', 'dot.png': 'dot', 'own.png': 'own', 'data.bin': 'data', 'big.svg': `<svg>${'<g/>'.repeat(1100)}</svg>`,
      'vite.config.js': `export default { build: { ${limit} }, environments: { client: { build: { outDir: 'dist/client', rolldownOptions: { input: 'a.js', preserveEntrySignatures: 'exports-only' } } }, ssr: { build: { outDir: 'dist/server', emitAssets: true, rolldownOptions: { input: 'a.js' } } } }${more} };`,
    }, '--minify');
    const kinds = (built) => built.files.filter((f) => !/\.(js|css)$/.test(f)).map((f) => f.replace(/-[0-9a-z]{8}\./, '.')).join(' ');
    const inside = small('inside', '');
    const values = (side) => JSON.parse(node(inside.dir, `const m = await import('./dist/${inside.files.find((f) => f.startsWith(side) && f.endsWith('.js'))}'); console.log(JSON.stringify({ ...m }));`).stdout || '{}');
    const [client, server] = [values('client'), values('server')];
    const icon = "data:image/svg+xml,%3csvg%20xmlns='http://www.w3.org/2000/svg'%20width='10%25'%3e%3cpath%20fill='%23fff'%20d='M0%200'/%3e%3c/svg%3e";
    check('small files are data URLs in the script', inside.status === 0 && client.icon === icon && client.again === icon && client.words === `data:image/svg+xml;base64,${btoa('<svg><text>a</text></svg>')}` && client.dot === `data:image/png;base64,${btoa('dot')}` && client.url === `data:application/octet-stream;base64,${btoa('data')}` && client.asked.startsWith('data:image/svg+xml,%3csvg%3e%3cg/'), inside.stderr + JSON.stringify(client).slice(0, 700));
    check('others are files, and none is written that is not used', /^\/assets\/big-\w{8}\.svg$/.test(client.big) && /^\/assets\/own-\w{8}\.png$/.test(client.own) && kinds(inside) === 'client/assets/big.svg client/assets/own.png server/assets/big.svg server/assets/data.bin server/assets/own.png', inside.files.join(' '));
    check('a server has the same addresses as the page, and the files it may open', ['icon', 'words', 'dot', 'big', 'own', 'asked'].every((k) => client[k] && client[k] === server[k]) && /^file:.*data-\w{8}\.bin$/.test(server.url), JSON.stringify(server).slice(0, 700));
    const styles = inside.files.find((f) => f.startsWith('client/') && f.endsWith('.css'));
    const style = styles ? readFileSync(join(inside.dir, 'dist', styles), 'utf8') : '';
    check('a small file is a data URL in a sheet', style.includes(`url("${icon.replaceAll("'", '%27')}")`) && /url\(\/assets\/big-\w{8}\.svg\)/.test(style), style.slice(0, 500));
    check('assetsInlineLimit: 0 leaves every file a file', kinds(small('files', 'assetsInlineLimit: 0')).split(' ').filter((f) => f.startsWith('client/')).length === 6);
    const chosen = small('chosen', "assetsInlineLimit: (file, content) => (file.endsWith('dot.png') && content.length === 3 ? false : file.endsWith('big.svg') ? true : undefined)");
    check('a function decides, or leaves it to the size', kinds(chosen) === 'client/assets/dot.png client/assets/own.png server/assets/data.bin server/assets/dot.png server/assets/own.png', chosen.stderr + kinds(chosen));
  }
  const strict = only('strict', "'strict'");
  check('an entry that has to export what it says and no more keeps a file of its own', strict.files.filter((f) => f.endsWith('.js')).length === 3 && says(strict, 'console.log(Object.keys(m).join());').startsWith('start\n'), strict.stderr + strict.files.join());
  check('hooks read the output options of the config', grouped.stderr.includes('groups groups function files/x.[hash].[ext]') && grouped.files.some((f) => /^files\/.*\.css$/.test(f)), grouped.stderr + grouped.files.join());

  // A plugin that asks for a package of a server build hears that the server loads it.
  const packages = app('server-packages', {
    'a.js': "export { a } from 'dep'; export { b } from 'mine'; export { deep } from 'plain/part/deep'; export { inner } from 'plain/folder'; export { nested } from 'nested/part';",
    'node_modules/plain/package.json': '{ "name": "plain", "type": "module", "main": "index.js" }',
    'node_modules/plain/part/deep.js': "export const deep = 'deep';",
    'node_modules/plain/folder/index.js': "export const inner = 'inner';",
    // As vue/server-renderer: a folder with a package.json of its own, in a package that lists what may be asked for.
    'node_modules/nested/package.json': '{ "name": "nested", "exports": { "./part": "./part/index.mjs" } }',
    'node_modules/nested/part/package.json': '{ "module": "index.mjs" }',
    'node_modules/nested/part/index.mjs': "export const nested = 'nested';",
    ...Object.fromEntries(['dep', 'mine'].flatMap((name) => [[`node_modules/${name}/package.json`, `{ "name": "${name}", "type": "module", "exports": "./index.js" }`], [`node_modules/${name}/index.js`, `export const ${name === 'dep' ? 'a' : 'b'} = 'text of ${name}';`]])),
    'vite.config.js': `export default { ssr: { noExternal: ['mine'] }, environments: { ssr: { build: { outDir: 'dist', rolldownOptions: { input: 'a.js' } } } }, plugins: [{ name: 'asks', enforce: 'pre', async resolveId(id, importer, options) {
      if (!/^(?:dep|mine)$/.test(id)) return null;
      const found = await this.resolve(id, importer, { ...options, skipSelf: true });
      console.error('asked', id, found.external, found.id === id);
      return found;
    } }] };`,
  });
  const output = packages.files.filter((f) => f.endsWith('.js')).map((f) => readFileSync(join(packages.dir, 'dist', f), 'utf8')).join('');
  const served = packages.files.find((f) => f.endsWith('.js'));
  const all = served ? node(packages.dir, `const m = await import('./dist/${served}'); console.log(m.a, m.b, m.deep, m.inner, m.nested);`) : packages;
  check('a server finds a file of a package that has no exports', output.includes('plain/part/deep.js') && output.includes('plain/folder/index.js') && all.stdout === 'text of dep text of mine deep inner nested\n', all.stderr + output);
  check('a server names a file as the exports of its package do', /["']nested\/part["']/.test(output), output);
  check('this.resolve says which packages a server loads', packages.stderr.includes('asked dep true true') && packages.stderr.includes('asked mine false false') && output.includes('text of mine') && !output.includes('text of dep'), packages.stderr + output);
}

// `rkp exec`: a framework's own command, whose calls of Vite's `createBuilder` and `build` are answered. (This Vite only resolves a config.)
{
  const dir = join(top, 'exec');
  const files = {
    'package.json': '{ "type": "module" }',
    'node_modules/vite/package.json': '{ "name": "vite", "type": "module", "exports": "./dist/node/index.js" }',
    'node_modules/vite/dist/node/index.js': `export const version = 'the real one';
      export const createBuilder = () => { throw new Error('the real createBuilder'); };
      export const build = createBuilder;
      export const mergeConfig = (a, b) => ({ ...a, ...b });
      export const loadConfigFromFile = async () => null;
      export const resolveConfig = async (config) => ({ ...config, plugins: [], build: { outDir: 'dist', ...config.build }, environments: Object.fromEntries(Object.entries(config.environments ?? { client: {} }).map(([name, own]) => [name, { consumer: name === 'client' ? 'client' : 'server', define: {}, resolve: {}, ...own, build: { outDir: 'dist', ...config.build, ...own.build } }])) });`,
    'a.js': "console.log('the first page');",
    'b.js': "console.log('the second page');",
    'framework.js': `import { build, createBuilder, version } from 'vite';
      const app = (name) => ({ configFile: false, environments: { client: { build: { outDir: 'out/' + name, rolldownOptions: { input: name + '.js' } } } } });
      const result = await build(app('a'));
      const builder = await createBuilder(app('b'));
      await builder.build(builder.environments.client);
      console.log('framework', version, process.argv[2], [result].flat()[0].output.length);`,
    'fails.js': 'process.exit(3);',
  };
  for (const [file, text] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, file)), { recursive: true });
    writeFileSync(join(dir, file), text);
  }
  const exec = (...args) => spawnSync(bin, ['exec', ...args], { cwd: dir, encoding: 'utf8', timeout: 120000 });
  const ran = exec('framework.js', 'build');
  const written = (name) => (existsSync(join(dir, 'out', name)) ? readdirSync(join(dir, 'out', name), { recursive: true }).filter((f) => String(f).endsWith('.js')).map((f) => readFileSync(join(dir, 'out', name, String(f)), 'utf8')).join('') : '');
  check('exec answers build and createBuilder, one after another', ran.status === 0 && written('a').includes('the first page') && written('b').includes('the second page'), ran.stdout + ran.stderr);
  check('the rest of Vite is the real one, and the command gets its arguments', ran.stdout.includes('framework the real one build 1'), ran.stdout + ran.stderr);
  check('exec ends as the command does', exec('fails.js').status === 3);
  // Vite's own command line takes `createBuilder` from a file inside Vite: as version 8 writes it, as older ones do, and in a way we do not know.
  const commandLine = (take) => `${take.top ?? ''}
const run = async () => {
  ${take.inside ?? ''}
  const builder = await createBuilder({ configFile: false, build: { watch: process.argv[3] === '--watch' ? {} : null }, environments: { client: { build: { outDir: 'out/' + process.argv[2], rolldownOptions: { input: 'a.js' } } } } }, null);
  await builder.buildApp();
  await builder.runDevTools();
};
run().catch((error) => { console.error(error.message); process.exit(5); });
`;
  writeFileSync(join(dir, 'node_modules/vite/dist/node/inner.js'), "const E = () => { throw new Error('the inner createBuilder'); };\nconst n = { P: { createBuilder: E } };\nexport { E, n };\n");
  const cli = (name, take, ...args) => {
    writeFileSync(join(dir, 'node_modules/vite/dist/node/cli.js'), commandLine(take));
    return exec('node_modules/vite/dist/node/cli.js', name, ...args);
  };
  const eight = { top: 'import { n as other, E as createBuilder } from "./inner.js";' };
  const seven = { inside: 'const { createBuilder } = await import("./inner.js").then(function(n) { return n.P; });' };
  for (const [name, take] of Object.entries({ eight, seven })) {
    const ran = cli(name, take);
    check(`Vite's own command line builds with Pack (${name})`, ran.status === 0 && written(name).includes('the first page'), ran.stdout + ran.stderr);
  }
  const watched = cli('watched', eight, '--watch');
  check("vite build --watch stays Vite's", watched.status === 5 && watched.stderr.includes('the inner createBuilder'), watched.stderr);
  const unknown = cli('unknown', { top: 'import * as all from "./inner.js"; const createBuilder = all.E;' });
  check('a command line it does not know is left alone, and that is said', unknown.status === 5 && unknown.stderr.includes('rkp bundle --app'), unknown.stderr);
  const none = exec('nothing');
  check('exec says when there is no such command', none.status !== 0 && none.stderr.includes('there is no nothing in node_modules/.bin'), none.stderr);
}

// Pages that come from plugins, as Storybook has them: the `config` hook writes to the config it is given, the page is a file elsewhere under
// another name, and its script is a module of the plugin.
{
  const page = '<!doctype html>\n<html><head><title>[TITLE]</title></head>\n<body><!-- entry --></body></html>\n';
  const plugin = `import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
const template = fileURLToPath(new URL('./template/view.html', import.meta.url));
let page;
export default {
  resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) } },
  plugins: [{
    name: 'pages',
    config(config, { command }) {
      config.build ||= {};
      config.build.rolldownOptions = { ...config.build.rolldownOptions, input: template };
      config.define = { ...config.define, WRITTEN: JSON.stringify('into the config of a ' + command) };
      return { resolve: { alias: [{ find: '#more', replacement: fileURLToPath(new URL('./src/more.js', import.meta.url)) }] } };
    },
    configResolved(config) { page = config.root.replaceAll('\\\\', '/') + '/pages/view.html'; },
    resolveId: (id) => (id === template ? page : id === 'virtual:/app.js' ? '\\0virtual:/app.js' : null),
    load: (id) => (id.replaceAll('\\\\', '/') === page ? readFileSync(template, 'utf8') : id === '\\0virtual:/app.js' ? "import { one } from '@/one.js'; import { more } from '#more'; console.log(one, more, WRITTEN);" : null),
    transformIndexHtml: { order: 'pre', handler: (html) => html.replace('<!-- entry -->', '<script type="module" src="virtual:/app.js"></script>') },
  }, {
    name: 'title',
    transformIndexHtml: (html, { path, bundle }) => html.replace('[TITLE]', path + ' ' + Object.keys(bundle).length),
  }],
};
`;
  const made = app('pages', { 'template/view.html': page, 'src/one.js': "export const one = 'one';\n", 'src/more.js': "export const more = 'more';\n", 'vite.config.js': plugin });
  const html = existsSync(join(made.dir, 'dist/pages/view.html')) ? readFileSync(join(made.dir, 'dist/pages/view.html'), 'utf8') : '';
  const script = html.match(/src="\/(assets\/view-[\w-]+\.js)"/)?.[1];
  check('a page of a plugin is built, at its place in the project', made.status === 0 && html.includes('<title>/pages/view.html 1</title>') && script && made.files.includes(script), `${made.files.join()} ${html} ${made.stderr}`);
  check('its script is a module of the plugin, and what a hook writes into the config counts', script && node(join(made.dir, 'dist'), `import './${script}'`).stdout.trim() === 'one more into the config of a build', script && readFileSync(join(made.dir, 'dist', script), 'utf8'));

  const plain = app('index', { 'index.html': '<!doctype html><script type="module" src="/main.js"></script>\n', 'main.js': "console.log('main');\n", 'public/robots.txt': 'all\n', 'vite.config.js': 'export default { build: { copyPublicDir: false } };\n' });
  check('without an input, the page of the project is built', plain.status === 0 && plain.files.includes('index.html') && plain.files.some((f) => /^assets\/index-.+\.js$/.test(f)), plain.files.join() + plain.stderr);
  check('the public folder is left out when the config says so', !plain.files.includes('robots.txt'), plain.files.join());
  const nothing = app('nothing', { 'main.js': '', 'vite.config.js': 'export default {};\n' });
  check('a project with no page and no input fails', nothing.status !== 0 && nothing.stderr.includes('index.html'), nothing.stderr);
}

// Vite's `build.emptyOutDir`: what an earlier build left goes, but only once this one has files to write, and only where it is safe.
{
  const old = { 'dist/client/assets/old-abc.js': 'old', 'dist/client/.git/HEAD': 'kept', 'dist/client/server/old.js': 'old', 'dist/client/server/deep/old.js': 'old', 'public/robots.txt': 'all\n' };
  const both = (build = {}) => `export default { build: ${JSON.stringify(build)}, builder: {}, environments: { client: { build: { outDir: 'dist/client', rolldownOptions: { input: 'client.js' } } }, ssr: { build: { outDir: 'dist/client/server', rolldownOptions: { input: 'server.js' } } } } };\n`;
  const small = { 'client.js': "console.log('client');\n", 'server.js': "console.log('server');\n" };
  const emptied = app('emptied', { ...small, ...old, 'vite.config.js': both() });
  check('old files of the output folder are gone', emptied.status === 0 && !emptied.files.some((f) => f.includes('old')) && emptied.files.includes('client/client.js') && emptied.files.includes('client/server/server.js'), emptied.files.join() + emptied.stderr);
  check('a repository in it stays, and the public files are there', emptied.files.includes('client/.git/HEAD') && emptied.files.includes('client/robots.txt'), emptied.files.join());
  const kept = app('kept', { ...small, ...old, 'vite.config.js': both({ emptyOutDir: false }) });
  check('emptyOutDir: false keeps them', kept.status === 0 && kept.files.includes('client/assets/old-abc.js') && kept.files.includes('client/server/deep/old.js'), kept.files.join() + kept.stderr);
  const failing = app('failing', { ...small, ...old, 'client.js': "import './nowhere.js';\n", 'server.js': "import './nowhere.js';\n", 'vite.config.js': both() });
  check('a build that fails removes nothing', failing.status !== 0 && failing.files.includes('client/assets/old-abc.js') && failing.files.includes('client/server/old.js'), failing.files.join());

  const folder = app('folder', { ...small, 'index.html': '<script type="module" src="/client.js"></script>\n', 'vite.config.js': "export default { build: { outDir: 'made/here', sourcemap: true } };\n" });
  check('the output folder of the config is used', folder.status === 0 && existsSync(join(folder.dir, 'made/here/index.html')) && !folder.files.length && readdirSync(join(folder.dir, 'made/here/assets')).some((f) => f.endsWith('.map')), folder.stdout + folder.stderr);

  const outside = (name, build) => {
    const dir = join(top, name);
    mkdirSync(join(dir, 'elsewhere'), { recursive: true });
    writeFileSync(join(dir, 'elsewhere', 'mine.txt'), 'mine');
    const run = app(`${name}/project`, { 'client.js': small['client.js'], 'vite.config.js': `export default { environments: { client: { build: { outDir: ${JSON.stringify(build.outDir)}, rolldownOptions: { input: 'client.js' } } } }, build: ${JSON.stringify({ emptyOutDir: build.emptyOutDir })} };\n` });
    return { ...run, mine: existsSync(join(dir, 'elsewhere', 'mine.txt')), whole: existsSync(join(run.dir, 'client.js')) };
  };
  const away = outside('away', { outDir: '../elsewhere' });
  check('a folder outside the project is not emptied, and that is said', away.status === 0 && away.mine && away.stderr.includes('is not emptied'), away.stderr);
  const asked = outside('asked', { outDir: '../elsewhere', emptyOutDir: true });
  check('unless the config asks for it', asked.status === 0 && !asked.mine, asked.stderr);
  const own = outside('own', { outDir: '.', emptyOutDir: true });
  check('the folder of the project itself is never emptied', own.whole && own.stderr.includes('holds the project'), own.stderr);
}

// The hooks between reading modules and writing files, and the texts plugins put around a chunk.
{
  const dir = join(top, 'around');
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, 'a.js'), "console.log('a');\n");
  writeFileSync(join(dir, 'rollup.config.mjs'), `const said = (name) => console.log('hook ' + name);
export default { output: { banner: '/* config banner */' }, plugins: [
  { name: 'one', buildEnd: () => said('buildEnd'), renderStart(output, input) { said(['renderStart', typeof output.entryFileNames, input.plugins.length > 1, typeof this.emitFile].join(' ')); }, renderChunk: () => (said('renderChunk'), null), generateBundle: () => said('generateBundle'),
    banner: '/* text banner */', footer: (chunk) => '/* after ' + chunk.fileName + ' */' },
  { name: 'two', renderStart: { order: 'pre', handler: () => said('renderStart first') }, banner() { return '/* banner of ' + this.meta?.rollupVersion?.length + ' */'; }, intro: () => '/* intro */', outro: () => '/* outro */' },
] };\n`);
  const run = spawnSync(bin, ['bundle', 'a.js', '--config', 'rollup.config.mjs', '--outdir', 'dist'], { cwd: dir, encoding: 'utf8' });
  const hooks = [...`${run.stdout}${run.stderr}`.matchAll(/hook (.*)/g)].map((m) => m[1].trim()).join(', ');
  check('renderStart is called, before the hooks that see files', run.status === 0 && hooks === 'buildEnd, renderStart first, renderStart string true function, renderChunk, generateBundle', hooks + run.stderr);
  const [file] = existsSync(join(dir, 'dist')) ? readdirSync(join(dir, 'dist')) : [];
  const text = file ? readFileSync(join(dir, 'dist', file), 'utf8') : '';
  const order = ['/* config banner */', '/* text banner */', '/* banner of ', '/* intro */', "console.log", '/* outro */', `/* after ${file} */`].map((part) => text.indexOf(part));
  check('banner, intro, outro and footer of plugins are around the code', order.every((at, i) => at >= 0 && (i === 0 || at > order[i - 1])), text);
}

// The files that tell of a build tell of all its environments, and of what is copied from `public/`.
{
  const config = (order) => `export default { environments: { ssr: { build: { outDir: 'dist/server', rolldownOptions: { input: 'only.js' } } }, client: { build: { outDir: 'dist/client' } } },
  builder: { async buildApp(b) { for (const name of ${JSON.stringify(order)}) await b.build(b.environments[name]); } } };\n`;
  const files = { 'index.html': '<!doctype html><script type="module" src="/page.js"></script>', 'page.js': "console.log('page');\n", 'only.js': "export const only = 'server';\n", 'public/robots.txt': 'x\n', 'public/deep/a.txt': 'y\n' };
  for (const order of [['ssr', 'client'], ['client', 'ssr']]) {
    const told = app(`told-${order[0]}`, { ...files, 'vite.config.js': config(order) }, '--list-files=list.txt', '--metafile', 'told/meta.json', '--depfile=deps.json');
    const read = (file) => (existsSync(join(told.dir, file)) ? readFileSync(join(told.dir, file), 'utf8') : '{}');
    const slashes = (file) => file.replaceAll('\\', '/');
    const disk = told.files.map((file) => `dist/${slashes(file).replace(/^.*?\bdist\//, '')}`).sort();
    const listed = read('list.txt').split('\n').filter(Boolean).map((file) => slashes(file).slice(slashes(file).lastIndexOf(`told-${order[0]}/`) + `told-${order[0]}/`.length)).sort();
    const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
    check(`--list-files names the files of every environment, ${order[0]} first`, told.status === 0 && disk.length === 7 && same(listed, [...disk, 'deps.json', 'told/meta.json'].sort()), `${listed} | ${disk} ${told.stderr}`);
    const meta = JSON.parse(read('told/meta.json'));
    check(`--metafile has every environment, ${order[0]} first`, same(Object.keys(meta.outputs ?? {}).sort(), disk) && same(Object.keys(meta.inputs ?? {}).sort(), ['only.js', 'page.js']) && meta.outputs['dist/client/robots.txt'].kind === 'public', JSON.stringify(meta));
    const deps = JSON.parse(read('deps.json'));
    check(`--depfile has every environment, ${order[0]} first`, ['only.js', 'page.js', 'index.html', 'public/robots.txt', 'public/deep/a.txt'].every((file) => deps.read?.includes(file)), JSON.stringify(deps.read));
  }
}

// What goes wrong is said, and the command fails.
{
  const broken = app('broken', { ...sources, 'server.js': "import './nowhere.js';\n", 'framework.js': plugin.replace('BUILD', ''), 'vite.config.js': "import { framework } from './framework.js';\nexport default { plugins: [framework()] };\n" });
  check('a build that fails fails the app', broken.status !== 0 && broken.stderr.includes('nowhere.js') && broken.stderr.includes('the build of the environment "ssr" failed'), broken.stderr);
  const thrown = app('thrown', { ...sources, 'vite.config.js': "export default { plugins: [{ name: 'bad', buildApp() { throw new Error('no such app'); } }] };\n" });
  check('a hook that throws fails the app', thrown.status !== 0 && thrown.stderr.includes('no such app'), thrown.stderr);
  // (Nothing of the build is left waiting for a process that is gone: the command ends once all that write to its output have.)
  const late = app('late', { ...sources, 'vite.config.js': "export default { environments: { client: { build: { outDir: 'dist', rolldownOptions: { input: 'client.js' } } } }, plugins: [{ name: 'bad', resolveId: () => new Promise(() => setTimeout(() => { throw new Error('too late'); })) }] };\n" });
  check('an error outside a hook ends the build', late.status !== 0 && late.signal === null && late.stderr.includes('too late'), `${late.signal} ${late.stderr}`);
  const refused = spawnSync(bin, ['bundle', '--app', 'client.js', '--config', 'vite.config.js'], { cwd: thrown.dir, encoding: 'utf8' });
  check('an entry with --app is refused', refused.status === 2 && refused.stderr.includes('--app builds every environment'), refused.stderr);
}

console.log(failed ? `${failed} of ${checks} checks failed (${top})` : `all ${checks} app build checks pass`);
if (!failed) try { rmSync(top, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch {} // Windows may still hold a file of a process that just ended
process.exit(failed ? 1 : 0);
