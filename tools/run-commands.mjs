// The commands of webpack and Rspack with Pack (`rkp exec webpack build`): each project is built and served by the command itself and by the command with
// Pack, and the files, the exit codes, the pages in a browser and what a change does to an open page are compared.
//
//   pnpm install --dir test-deps-commands --frozen-lockfile --ignore-scripts          (RATHKIT_COMMANDS_DEPS names another folder)
//   node tools/run-commands.mjs [PATH OF rkp]
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { browserKind, findBrowser, openBrowser } from './lib/browsers.mjs';

const root = dirname(import.meta.dirname);
const bin = resolve(process.argv[2] ?? process.env.RATHKIT_PACK_BIN ?? join(root, 'target', 'release', process.platform === 'win32' ? 'rkp.exe' : 'rkp'));
const deps = process.env.RATHKIT_COMMANDS_DEPS ?? join(root, 'test-deps-commands');
if (!existsSync(join(deps, 'node_modules'))) {
  console.log('webpack and Rspack are not installed: pnpm install --dir test-deps-commands --frozen-lockfile --ignore-scripts');
  process.exit(1);
}
const work = realpathSync.native(mkdtempSync(join(tmpdir(), 'commands-')));
let failed = 0;
let checks = 0;
const check = (name, ok, detail = '') => {
  checks++;
  if (ok) return;
  failed++;
  console.log(`FAIL ${name}${detail ? `: ${detail}` : ''}`);
};
const { NODE_ENV: _, ...env } = process.env;
const run = (cwd, command, args) => new Promise((done) => {
  const child = spawn(command, args, { cwd, env: { ...env, NO_COLOR: '1' } });
  let output = '';
  for (const stream of [child.stdout, child.stderr]) stream.setEncoding('utf8').on('data', (text) => (output += text));
  child.on('error', (error) => done({ code: -1, output: String(error) }));
  child.on('close', (code) => done({ code, output }));
});

const tools = {
  webpack: { from: join(deps, 'node_modules'), command: 'webpack', main: 'webpack-cli/bin/cli.js' },
  'Rspack 2': { from: join(deps, 'node_modules'), command: 'rspack', main: '@rspack/cli/bin/rspack.js' },
  'Rspack 1': { from: join(deps, 'rspack-1', 'node_modules'), command: 'rspack', main: '@rspack/cli/bin/rspack.js' },
};
const files = (command) => ({
  'package.json': '{ "name": "shop" }',
  [`${command}.config.js`]: `const path = require('node:path');
module.exports = (env, argv) => ({
  mode: argv.mode ?? 'production', entry: { main: './src/index.js', about: './src/about.js' }, devtool: false,
  output: { path: path.resolve(__dirname, env.out ?? 'dist'), filename: 'js/[name].js', chunkFilename: 'js/[name].js', clean: true },
  module: { rules: [{ test: /\\.txt$/, type: 'asset/source' }] },
  plugins: [new (require(${JSON.stringify(command === 'webpack' ? 'webpack' : '@rspack/core')}).DefinePlugin)({ NAME: JSON.stringify(env.name ?? 'none') })],
  devServer: { static: './public', ...(env.cold && { hot: false }), client: { overlay: false } },
});\n`,
  'bad.config.js': "module.exports = { mode: 'development', entry: './src/bad.js' };\n",
  'public/index.html': '<!doctype html><title>Commands</title><body><script src="/js/main.js"></script></body>',
  'src/index.js': "import text from './words.txt';\nimport('./later.js' /* webpackChunkName: \"later\" */).then((later) => { document.body.append([NAME, text, later.default].join()); });\n",
  'src/later.js': "export default 'later';\n", 'src/about.js': "console.log('about');\n", 'src/words.txt': 'words', 'src/bad.js': "import './nothing.js';\n",
});
const freePort = () => new Promise((done) => {
  const server = createServer().listen(0, '127.0.0.1', () => { const { port } = server.address(); server.close(() => done(port)); });
});
const started = [];
const start = async (cwd, command, args, port) => {
  const child = spawn(command, args, { cwd, env: { ...env, NO_COLOR: '1' } });
  const own = { child, port, output: '', closed: new Promise((done) => child.once('close', done)) };
  for (const stream of [child.stdout, child.stderr]) stream.setEncoding('utf8').on('data', (text) => (own.output += text));
  started.push(own);
  for (const stop = Date.now() + 20000; Date.now() < stop && child.exitCode === null; await new Promise((done) => setTimeout(done, 50))) {
    if ((await fetch(`http://localhost:${port}/js/main.js`).catch(() => null))?.ok) break;
  }
  return own;
};
const listed = (dir) => (existsSync(dir) ? readdirSync(dir, { recursive: true }) : []).map((file) => String(file).replaceAll('\\', '/')).filter((file) => file.includes('.')).sort().join(' ');

const serving = {};
await Promise.all(Object.entries(tools).map(async ([name, { from, command, main }]) => {
  const project = (who) => {
    const dir = join(work, `${name.replace(' ', '-')}-${who}`);
    for (const [file, text] of Object.entries(files(command))) {
      mkdirSync(dirname(join(dir, file)), { recursive: true });
      writeFileSync(join(dir, file), text);
    }
    // (Each package by its real path: on Windows a relative link, as pnpm makes them, leads elsewhere behind a linked folder.)
    for (const entry of readdirSync(from).filter((name) => name === '.bin' || !name.startsWith('.'))) {
      for (const name of entry.startsWith('@') ? readdirSync(join(from, entry)).map((each) => join(entry, each)) : [entry]) {
        mkdirSync(dirname(join(dir, 'node_modules', name)), { recursive: true });
        symlinkSync(realpathSync(join(from, name)), join(dir, 'node_modules', name), 'junction');
      }
    }
    return dir;
  };
  const ways = [['own', (...args) => [process.execPath, [join(from, main), ...args]]], ['pack', (...args) => [bin, ['exec', command, ...args]]]];
  serving[name] = await Promise.all(ways.map(async ([who, call]) => {
    const dir = project(who);
    // (Rspack's own command reads `--env` as webpack's does.)
    const built = await run(dir, ...call('build', '--env', 'name=given', '--env', 'out=made'));
    const bad = await run(dir, ...call('build', '--config', 'bad.config.js'));
    const port = await freePort();
    const server = await start(dir, ...call('serve', '--mode', 'development', '--port', String(port)), port);
    const other = await freePort();
    const cold = await start(dir, ...call('serve', '--mode', 'development', '--env', 'cold', '--port', String(other)), other);
    const text = existsSync(join(dir, 'made/js/main.js')) ? readFileSync(join(dir, 'made/js/main.js'), 'utf8') : '';
    return { dir, servers: [server, cold], built, bad, files: listed(join(dir, 'made')), named: text.includes('given'), byPack: text.includes('rkpChunks_shop') };
  }));
  const [own, pack] = serving[name];
  check(`${name}: build writes the same files`, own.files !== '' && own.files === pack.files && own.built.code === 0 && pack.built.code === 0, `\n--- its own (${own.built.code})\n${own.files}\n--- Pack (${pack.built.code})\n${pack.files}\n${pack.built.output.slice(0, 1500)}`);
  check(`${name}: --env reaches the configuration`, own.named && pack.named);
  check(`${name}: it was Pack that built`, pack.byPack);
  check(`${name}: a build with an error ends with the same code`, own.bad.code !== 0 && own.bad.code === pack.bad.code && /nothing/.test(pack.bad.output), `${own.bad.code} and ${pack.bad.code}\n${pack.bad.output.slice(0, 1500)}`);
}));

const kind = browserKind();
const browser = findBrowser(kind);
const show = browser ? await openBrowser(kind, browser) : null;
if (!show) console.log(`commands: no ${kind} browser found (see tools/lib/browsers.mjs); the pages are not compared`);
let errors = [];
show?.onEvent((event) => { if (event.type === 'exception' || (event.type === 'console' && event.level === 'error') || (event.type === 'response' && event.status >= 400 && !event.url?.endsWith('/favicon.ico'))) errors.push(JSON.stringify(event).slice(0, 500)); });
for (const [name, both, which] of show ? Object.entries(serving).flatMap(([name, both]) => [[`${name} with hot`, both, 0], [`${name} without hot`, both, 1]]) : []) {
  const said = [];
  for (const { dir, servers } of both) {
    const { port } = servers[which];
    const seen = async (wanted) => {
      let got = '';
      for (const stop = Date.now() + 10000; Date.now() < stop && !got.includes(wanted); await new Promise((done) => setTimeout(done, 30))) got = String(await show.evaluate('document.body ? document.body.innerText : ""').catch(() => ''));
      return got.trim();
    };
    errors = [];
    await show.navigate(`http://localhost:${port}/`);
    const first = await seen('later');
    writeFileSync(join(dir, 'src/later.js'), "export default 'changed';\n");
    const second = await seen('changed');
    said.push({ text: `${first} / ${second}`, output: `${errors.join('\n')}\n${servers[which].output}` });
    writeFileSync(join(dir, 'src/later.js'), "export default 'later';\n");
  }
  check(`${name}: the page of its server is the same, and a change reaches it`, said[0].text === 'none,words,later / none,words,changed' && said[0].text === said[1].text, `\n--- its own\n${said[0].text}\n--- Pack\n${said[1].text}\n${said[1].output.slice(0, 1500)}`);
}
await show?.close();
for (const { child } of started) child.kill('SIGINT');
const stopped = await Promise.all(started.map(({ closed }) => Promise.race([closed.then(() => true), new Promise((done) => setTimeout(done, 8000, false))])));
check('the servers stop when they are told', stopped.every(Boolean), stopped.join());
for (const { child } of started) if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
rmSync(work, { recursive: true, force: true, maxRetries: 5 });
console.log(failed === 0 ? `all ${checks} checks of the commands pass` : `${failed} of ${checks} checks of the commands fail`);
process.exit(failed === 0 ? 0 : 1);
