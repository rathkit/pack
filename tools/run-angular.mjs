// Tests for Angular under `rkp exec`: rebuilds of a bundle write what a build from nothing writes; an application is built with Pack in place of
// esbuild and shown in a browser; and its development server follows changes.
//   node tools/run-angular.mjs          BROWSER=firefox and the like as for the other tools
// Angular is installed apart from the other test packages, because it needs another TypeScript:
//   pnpm install --dir test-deps-angular --frozen-lockfile --ignore-scripts          (RATHKIT_ANGULAR_DEPS names another folder)
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { createServer as createSocket } from 'node:net';
import { dirname, extname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { tmpdir } from 'node:os';
import { browserKind, findBrowser, openBrowser } from './lib/browsers.mjs';

const repository = join(dirname(fileURLToPath(import.meta.url)), '..');
const bin = process.env.RATHKIT_PACK_BIN ?? join(repository, 'target', 'release', 'rkp');
const modules = join(process.env.RATHKIT_ANGULAR_DEPS ?? join(repository, 'test-deps-angular'), 'node_modules');
const dir = realpathSync.native(mkdtempSync(join(tmpdir(), 'angular-')));
let failed = 0;
let checks = 0;
const check = (name, ok, detail = '') => {
  checks++;
  if (ok) return;
  failed++;
  console.log(`FAIL ${name}${detail ? `: ${detail}` : ''}`);
};
const write = (files) => {
  for (const [file, text] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, file)), { recursive: true });
    writeFileSync(join(dir, file), text);
  }
};
const end = () => {
  console.log(failed ? `${failed} of ${checks} checks failed (${dir})` : `all ${checks} Angular checks pass`);
  if (!failed) try { rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch {} // Windows may still hold a file of a process that just ended
  process.exit(failed ? 1 : 0);
};

// A context builds again with the program it has, which keeps modules whose text is the same: the files must be those of a new program.
write({
  'again/package.json': '{ "type": "module" }',
  'again/again.mjs': `import fs from 'node:fs';
import path from 'node:path';
const exec = process.env.NODE_OPTIONS.match(/--import=(\\S+\\/)exec\\.mjs/)[1];
const { context } = await import(exec + 'angular.mjs');
const show = (result) => result.outputFiles.map((f) => path.basename(f.path) + ':\\n' + f.text).sort().join('\\n');
async function run(sourcemap, minify) {
  const root = path.resolve('src-' + (sourcemap ?? 'plain') + minify);
  fs.mkdirSync(root);
  const text = {
    'main.js': "import { a } from './a.js'; import { x } from './x.js'; import('./lazy.js').then((m) => m.go(a)); console.log(a, x, 'v0');",
    'x.js': "export const x = 'the file';",
    'y.js': "export const x = 'the other file';",
    'a.js': "import { b } from './b.js'; export const a = 'a0' + b();",
    'b.js': "export function b() { return 'b0'; }",
    'lazy.js': "import { b } from './b.js'; export const go = (x) => console.log('lazy0', x, b());",
  };
  for (const file in text) fs.writeFileSync(path.join(root, file), text[file]);
  // (A plugin that has nothing to say of an import now may have later: only what no filter matches is never asked about again.)
  let other = false;
  const plugin = { name: 'texts', setup(build) { build.onResolve({ filter: /x\\.js$/ }, () => (other ? { path: path.join(root, 'y.js') } : null)); build.onLoad({ filter: /\\.js$/ }, (args) => ({ contents: text[path.basename(args.path)], loader: 'js' })); } };
  const options = { entryPoints: { main: path.join(root, 'main.js') }, bundle: true, splitting: true, format: 'esm', outdir: path.join(root, 'out'), absWorkingDir: root, metafile: true, write: false, sourcemap, entryNames: '[name]', chunkNames: 'chunk-[hash]', plugins: [plugin], minify };
  const kept = await context({}, options);
  const changes = [[], ['main.js', 'v0', 'v1'], ['b.js', 'b0', 'b1'], ['lazy.js', 'lazy0', 'lazy1'], ['a.js', "'a0' + b()", "b() + 'a1'"], ['b.js', 'function b() {', 'function c() {} export function b() { c();'], ['main.js', 'v1', 'v0'], ['x.js'], ['x.js'], [],
    // (A build that fails in between: the text after it is compared with the one that was sent last, not with the one the program has.)
    ['b.js', 'c();', 'c(;', 'fails'], ['b.js', 'c(;', 'c(;', 'fails'], ['b.js', 'c(;', 'c();'], ['b.js', "'b1'", "'b2'"], ['b.js', 'c();', 'c(;', 'fails'], ['b.js', 'c(;', 'c(3);'], []];
  for (const [file, from, to, fails] of changes) {
    if (file === 'x.js') other = !other;
    else if (file) {
      if (!text[file].includes(from)) throw new Error('nothing to change in ' + file + ': ' + from);
      text[file] = text[file].replace(from, to);
    }
    if (fails) {
      if (await kept.rebuild().then(() => true, () => false)) throw new Error('a build of a broken file went well');
      continue;
    }
    const again = show(await kept.rebuild());
    if (again.includes('the other file') !== other) throw new Error('the answer to the import of x.js is not the one of now');
    const cold = await context({}, options, false);
    const fresh = show(await cold.rebuild());
    await cold.dispose();
    if (again !== fresh) throw new Error('after ' + file + ', ' + from + ' to ' + to + ':\\n' + again + '\\n--- from nothing\\n' + fresh);
  }
  await kept.dispose();
}
await Promise.all([run(undefined, false), run('linked', false), run(undefined, true), run('linked', true)]);
console.log('the same');
process.exit(0);
`,
});
const again = spawnSync(bin, ['exec', 'again.mjs'], { cwd: join(dir, 'again'), encoding: 'utf8', timeout: 120000 });
check('builds of a context that is kept write what a new one writes', again.status === 0 && again.stdout.includes('the same'), `${again.status} ${again.error ?? ''}\n${`${again.stdout}${again.stderr}`.slice(0, 3000)}`);

const [major, minor] = process.versions.node.split('.').map(Number);
if (!((major === 22 && minor >= 23) || (major === 24 && minor >= 15) || major >= 26)) {
  console.log(`angular: Angular does not run on Node ${process.versions.node}; only the rebuilds are checked`);
  end();
}
if (!existsSync(join(modules, '@angular/build'))) {
  console.log('angular: test-deps-angular is not installed; only the rebuilds are checked');
  if (process.env.CI) failed++;
  end();
}

const build = {
  builder: '@angular/build:application',
  options: { browser: 'src/main.ts', index: 'src/index.html', tsConfig: 'tsconfig.app.json', webWorkerTsConfig: 'tsconfig.worker.json', styles: ['src/styles.scss'], polyfills: ['zone.js'] },
  configurations: { production: { outputHashing: 'all' }, development: { optimization: false, extractLicenses: false, sourceMap: true } },
  defaultConfiguration: 'production',
};
const serve = { builder: '@angular/build:dev-server', options: { buildTarget: 'sample:build:development' } };
write({
  'package.json': '{ "name": "sample", "private": true, "dependencies": { "@angular/core": "*" } }',
  'angular.json': JSON.stringify({ version: 1, cli: { analytics: false, cache: { enabled: false } }, projects: { sample: { projectType: 'application', root: '', sourceRoot: 'src', architect: { build, serve } } } }),
  'tsconfig.json': JSON.stringify({ compilerOptions: { target: 'ES2022', module: 'preserve', skipLibCheck: true, isolatedModules: true, experimentalDecorators: true, importHelpers: true, types: [] }, files: [] }),
  'tsconfig.app.json': JSON.stringify({ extends: './tsconfig.json', include: ['src/**/*.ts'], exclude: ['src/**/*.worker.ts'] }),
  'tsconfig.worker.json': JSON.stringify({ extends: './tsconfig.json', compilerOptions: { lib: ['es2022', 'webworker'] }, include: ['src/**/*.worker.ts'] }),
  'src/index.html': '<!doctype html><html><head><meta charset="utf-8"><title>Sample</title><base href="/"></head><body><app-root></app-root></body></html>',
  'src/styles.scss': '$c: rebeccapurple;\nbody { color: $c; .inner { background: url("./dot.svg"); } }\n',
  'src/dot.svg': '<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"><circle r="4"/></svg>',
  'src/main.ts': `import { bootstrapApplication } from '@angular/platform-browser';
import { provideZoneChangeDetection } from '@angular/core';
import { provideRouter } from '@angular/router';
import { App } from './app/app';
bootstrapApplication(App, { providers: [provideZoneChangeDetection(), provideRouter([{ path: 'lazy', loadComponent: () => import('./app/lazy').then((m) => m.Lazy) }])] }).catch((e) => console.error(e));
`,
  'src/app/app.ts': `import { ChangeDetectionStrategy, Component, inject } from '@angular/core';
import { Router, RouterOutlet } from '@angular/router';
// (Eager: whatever zone.js sees is a reason to look at the fields again.)
@Component({ selector: 'app-root', changeDetection: ChangeDetectionStrategy.Eager, imports: [RouterOutlet], template: \`<h1>First {{ n }} worker {{ said }}</h1><p class="inner">x</p><router-outlet />\`, styles: \`h1 { color: rgb(1, 2, 3); }\` })
export class App {
  n = 0; said = 'waits';
  router = inject(Router);
  constructor() { void this.go(); }
  // Zone.js sees this only when \`await\` is written as generators.
  async go() {
    await new Promise((r) => setTimeout(r, 20));
    this.n = 1;
    await new Promise((r) => setTimeout(r, 20));
    this.n = 2;
    const worker = new Worker(new URL('./sum.worker', import.meta.url), { type: 'module' });
    worker.onmessage = ({ data }) => { this.said = data; };
    worker.postMessage([1, 2, 3]);
    await this.router.navigateByUrl('/lazy');
  }
}
`,
  'src/app/total.ts': 'export const total = (l: number[]) => l.reduce((a, b) => a + b, 0);\n',
  'src/app/sum.worker.ts': "import { total } from './total';\naddEventListener('message', ({ data }) => postMessage(`says ${total(data)}`));\n",
  'src/app/lazy.html': '<ul>@for (i of items(); track i) { <app-item [name]="i" /> }</ul><input [(ngModel)]="text"><b>{{ text }}</b>',
  'src/app/lazy.scss': 'ul { li, & { margin: 0; } background: url("../dot.svg"); }',
  'src/app/lazy.ts': `import { Component, signal, input } from '@angular/core';
import { FormsModule } from '@angular/forms';
@Component({ selector: 'app-item', template: \`<li>{{ name() }}</li>\` })
export class Item { name = input.required<string>(); }
@Component({ selector: 'app-lazy', imports: [Item, FormsModule], templateUrl: './lazy.html', styleUrl: './lazy.scss' })
export class Lazy { items = signal(['one', 'two']); text = 'typed'; }
`,
});
symlinkSync(realpathSync(modules), join(dir, 'node_modules'), 'junction');

const ng = 'node_modules/@angular/cli/bin/ng.js';
const env = { ...process.env, CI: '1', NO_COLOR: '1', NG_CLI_ANALYTICS: 'false' };
const built = spawnSync(bin, ['exec', ng, 'build'], { cwd: dir, encoding: 'utf8', timeout: 180000, env });
const said = `${built.stdout}${built.stderr}`.slice(-4000);
check('ng build ends well', built.status === 0, `${built.status} ${built.error ?? ''}\n${said}`);
const out = join(dir, 'dist/sample/browser');
const names = existsSync(out) ? readdirSync(out) : [];
check('the lazy file has the name of its module in the summary', /chunk-\w+\.js\s*\|\s*lazy\s*\|/.test(said), said);
check('names have the hashes of Angular', names.some((n) => /^main-[A-Z0-9]{8}\.js$/.test(n)), names.join());
const code = names.filter((n) => n.endsWith('.js')).map((n) => readFileSync(join(out, n), 'utf8')).join('\n');
check('no await is left for zone.js to miss', code && !/\bawait\b/.test(code));

const kind = browserKind();
const browser = findBrowser(kind);
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml' };
const server = createServer((request, response) => {
  const path = decodeURIComponent(new URL(request.url, 'http://x').pathname);
  const file = join(out, path === '/' ? 'index.html' : path);
  const found = existsSync(file) && extname(file);
  response.writeHead(found ? 200 : 404, { 'content-type': types[extname(file)] ?? 'application/octet-stream' });
  response.end(found ? readFileSync(file) : '');
});
await new Promise((done) => server.listen(0, '127.0.0.1', done));

const show = browser && !failed ? await openBrowser(kind, browser) : null;
if (!browser) console.log(`angular: no ${kind} browser found (see tools/lib/browsers.mjs); the pages are not shown`);
const errors = [];
show?.onEvent((e) => {
  if (e.url?.endsWith('/favicon.ico')) return; // some browsers ask for one
  if (e.type === 'exception' || (e.type === 'console' && e.level === 'error') || (e.type === 'response' && e.status >= 400)) errors.push(JSON.stringify(e).slice(0, 400));
});
const page = `(() => { const h = document.querySelector('h1'), l = document.querySelector('app-lazy'); if (!h || !l) return null; return [h.innerText, getComputedStyle(h).color, getComputedStyle(document.body).color, getComputedStyle(document.querySelector('.inner')).backgroundImage.startsWith('url('), l.querySelectorAll('li').length, l.querySelector('b').innerText].join(' | '); })()`;
const whole = (first) => `${first} 2 worker says 6 | rgb(1, 2, 3) | rgb(102, 51, 153) | true | 2 | typed`;
const shown = async (name, wanted) => {
  if (!show) return;
  let got = null;
  for (const stop = Date.now() + 20000; Date.now() < stop && got !== wanted; await new Promise((r) => setTimeout(r, 50))) got = await show.evaluate(page).catch(String);
  check(name, got === wanted, `${got}\n${errors.join('\n')}`);
};
if (show) await show.navigate(`http://127.0.0.1:${server.address().port}/`);
await shown('the built application is shown', whole('First'));

// The development server: a change is built and the page loads it, a type error is told, and the change after it is built.
const port = await new Promise((done) => { const s = createSocket().listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => done(port)); }); });
const dev = spawn(bin, ['exec', ng, 'serve', '--port', String(port), '--host', '127.0.0.1'], { cwd: dir, env, stdio: ['ignore', 'pipe', 'pipe'] });
let log = '';
dev.stdout.setEncoding('utf8').on('data', (t) => (log += t));
dev.stderr.setEncoding('utf8').on('data', (t) => (log += t));
const until = async (ready, time = 60000) => {
  for (const stop = Date.now() + time; Date.now() < stop && dev.exitCode === null; await new Promise((r) => setTimeout(r, 100))) if (await ready()) return true;
  return false;
};
const main = () => fetch(`http://127.0.0.1:${port}/main.js`).then((r) => r.text(), () => '');
const app = join(dir, 'src/app/app.ts');
const text = readFileSync(app, 'utf8');
check('ng serve starts', await until(async () => (await main()).includes('First')), log.slice(-3000));
if (show) await show.navigate(`http://127.0.0.1:${port}/`);
await shown('the application of ng serve is shown', whole('First'));
writeFileSync(app, text.replace('<h1>First', '<h1>Second'));
check('a change is built', await until(async () => (await main()).includes('Second'), 20000), log.slice(-3000));
await shown('the page has the change', whole('Second'));
check('the browser has no errors', !errors.length, errors.join('\n'));
writeFileSync(app, `${text}export const wrong: number = 'text';\n`);
check('a type error is told', await until(() => log.includes('TS2322'), 20000), log.slice(-3000));
writeFileSync(app, text.replace('<h1>First', '<h1>Third'));
check('the change after an error is built', await until(async () => (await main()).includes('Third'), 20000), log.slice(-3000));

await show?.close();
server.close();
if (process.platform === 'win32') spawnSync('taskkill', ['/pid', String(dev.pid), '/T', '/F']);
else dev.kill();
await Promise.race([new Promise((done) => (dev.exitCode === null && dev.signalCode === null ? dev.once('exit', done) : done())), new Promise((done) => setTimeout(done, 5000))]);
end();
