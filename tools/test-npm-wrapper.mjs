// The npm packages work as installed: the launcher finds this machine's platform package, passes arguments
// and the exit code through, and no package has an install script or a dependency but the optional ones.
//   node tools/test-npm-wrapper.mjs
import { mkdtempSync, mkdirSync, cpSync, readFileSync, writeFileSync, rmSync, readdirSync, existsSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { createServer } from 'node:net';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { tmpdir } from 'node:os';
import { testModules } from './lib/test-deps.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const tmp = mkdtempSync(join(tmpdir(), 'npm-wrapper-'));
const made = join(tmp, 'made');
// RATHKIT_PACK_BIN (set by a shell that runs the corpus or benchmarks) would make the launcher skip the platform package the test looks for.
const { RATHKIT_PACK_BIN: _override, ...cleanEnv } = process.env;
const run = (cmd, args, options = {}) => spawnSync(cmd, args, { encoding: 'utf8', env: cleanEnv, ...options });
const fail = (message) => {
  console.log(`FAIL npm wrapper: ${message}`);
  process.exit(1);
};

// The platforms with a package (the list in make-npm-packages.mjs). On another one (Windows on arm64) there is nothing to launch yet.
const built = ['linux-x64', 'linux-arm64', 'darwin-x64', 'darwin-arm64', 'win32-x64'];
if (!built.includes(`${process.platform}-${process.arch}`)) {
  console.log(`skip npm wrapper: there is no package for ${process.platform}-${process.arch}`);
  process.exit(0);
}

const m = run(process.execPath, [join(root, 'tools', 'make-npm-packages.mjs'), '--out', made, '--local']);
if (m.status !== 0) fail(`cannot make the packages: ${m.stderr}${m.stdout}`);

// The launcher has one bin.
const bins = JSON.parse(readFileSync(join(made, 'pack', 'package.json'), 'utf8')).bin;
if (Object.keys(bins).join() !== 'rkp' || bins.rkp !== 'bin/rkp.js') fail(`the launcher's bins are ${JSON.stringify(bins)}`);

// What each package.json says.
for (const d of readdirSync(made)) {
  const manifest = JSON.parse(readFileSync(join(made, d, 'package.json'), 'utf8'));
  for (const key of ['dependencies', 'devDependencies', 'peerDependencies']) if (manifest[key] && Object.keys(manifest[key]).length) fail(`${manifest.name} has ${key}`);
  for (const key of ['preinstall', 'install', 'postinstall', 'prepare', 'prepublish', 'prepack']) if (manifest.scripts?.[key]) fail(`${manifest.name} has an install-time script: ${key}`);
  if (manifest.scripts) fail(`${manifest.name} has scripts`);
}

// Installed as npm lays them out: a scope folder in node_modules.
const project = join(tmp, 'project');
const scope = join(project, 'node_modules', '@rathkit');
mkdirSync(scope, { recursive: true });
for (const d of readdirSync(made)) cpSync(join(made, d), join(scope, d), { recursive: true });
const launcher = join(scope, 'pack', 'bin', 'rkp.js');
const version = /^version\s*=\s*"([^"]+)"/m.exec(readFileSync(join(root, 'Cargo.toml'), 'utf8'))[1];

const v = run(process.execPath, [launcher, '--version'], { cwd: project });
if (v.stdout.trim() !== `rkp ${version}`) fail(`--version printed ${JSON.stringify(v.stdout)} ${v.stderr}`);

writeFileSync(join(project, 'main.js'), 'console.log("hello " + (1 + 2));\n');
const b = run(process.execPath, [launcher, 'bundle', 'main.js', '--outfile', 'dist/out.mjs'], { cwd: project });
const r = b.status === 0 ? run(process.execPath, [join(project, 'dist', 'out.mjs')]) : b;
if (r.stdout.trim() !== 'hello 3') fail(`the bundle printed ${JSON.stringify(r.stdout)} ${b.stderr}`);

// The exit code of the program comes through.
const bad = run(process.execPath, [launcher, 'bundle', 'missing.js', '--outfile', 'dist/x.mjs'], { cwd: project });
if (bad.status === 0) fail('a failing build exited with 0');

// A platform with no package says so.
const lonely = join(tmp, 'lonely');
mkdirSync(join(lonely, 'bin'), { recursive: true });
cpSync(launcher, join(lonely, 'bin', 'rkp.js'));
cpSync(join(scope, 'pack', 'index.js'), join(lonely, 'index.js'));
for (const file of ['bridge.js', 'tools.js']) cpSync(join(scope, 'pack', file), join(lonely, file));
const none = run(process.execPath, [join(lonely, 'bin', 'rkp.js'), '--version'], { cwd: lonely });
if (none.status === 0 || !/there is no build for/.test(none.stderr)) fail(`a missing platform package gave ${none.status} ${none.stderr}`);

// (A free port: another copy of this test may run on the same machine.)
const port = await new Promise((done) => {
  const server = createServer().listen(0, '127.0.0.1', () => { const { port: free } = server.address(); server.close(() => done(free)); });
});
// The API: the same program, started with options. It is imported as installed, from an ES module.
writeFileSync(join(project, 'package.json'), JSON.stringify({ type: 'module' }));
writeFileSync(join(project, 'api-main.js'), 'import note from "./note.txt";\nimport "./style.css";\nconsole.log(__ANSWER__, note.trim());\n');
writeFileSync(join(project, 'note.txt'), 'a note\n');
writeFileSync(join(project, 'style.css'), 'p { color: red; }\n');
writeFileSync(join(project, 'index.html'), '<!doctype html><html><head></head><body><script type="module" src="./api-main.js"></script></body></html>\n');
writeFileSync(join(project, 'remote.js'), 'export const hello = () => "remote";\n');
writeFileSync(
  join(project, 'api.mjs'),
  `import { build, serve, run, rkp, version, binaryPath, BuildError } from '@rathkit/pack';
import { readFileSync, writeFileSync, mkdirSync, readdirSync, existsSync } from 'node:fs';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
const problems = [];
const check = (ok, what) => ok || problems.push(what);
check(typeof version() === 'string' && version().length > 0, 'version');
check(existsSync(binaryPath()), 'binaryPath');

// Options become flags: a define, a loader, minifying, a source map; the files written come back.
const one = await build({ entries: 'api-main.js', outfile: 'dist/one.mjs', define: { __ANSWER__: '42' }, loader: { '.txt': 'text' }, minify: true, sourcemap: true });
check(one.ok && one.files.some((f) => f.endsWith('one.mjs')), 'build files ' + JSON.stringify(one.files));
check(existsSync('dist/one.mjs.map'), 'a source map was asked for');
const ran = spawnSync(process.execPath, ['dist/one.mjs'], { encoding: 'utf8' });
check(ran.stdout.trim() === '42 a note', 'the output printed ' + JSON.stringify(ran.stdout));

// \`rkp\`: with options of its own it is \`build\`, and with the name of a tool first it takes what the tool's function takes.
const own = await rkp({ entries: 'remote.js', outdir: 'dist/own' });
check(own.ok && own.files.length === 1 && existsSync(own.files[0]), 'rkp(options) files ' + JSON.stringify(own.files));
for (const tool of ['webpack', 'rspack']) {
  const made = await new Promise((done) => {
    try { rkp(tool, { mode: 'production', entry: './remote.js', output: { path: process.cwd() + '/dist/' + tool } }, (error, stats) => done(error ?? stats)); } catch (error) { done(error); }
  });
  check(made.hasErrors?.() === false && existsSync('dist/' + tool + '/main.js') || /needs Node\\.js 22\\.15/.test(made.message), 'rkp(' + tool + ') ' + made);
}
const thrown = (...args) => { try { rkp(...args); return 'nothing'; } catch (error) { return error.constructor.name + ': ' + error.message; } };
check(/^TypeError: .*'webpak' is not a tool/.test(thrown('webpak', {})), 'an unknown tool: ' + thrown('webpak', {}));
check(/^TypeError: .*write rkp\\('webpack', options\\)/.test(thrown({ entry: './a.js', module: {} })), 'the options of a tool without its name: ' + thrown({ entry: './a.js', module: {} }));
// One text, with Pack's own options.
const text = await rkp.transform({ code: 'export const a: number = 1;', file: 'a.ts', sourcemap: true }).catch((error) => error);
check(/needs Node\\.js 22\\.15/.test(text.message) || /const a = 1/.test(text.code) && JSON.parse(text.map).sources[0] === 'a.ts', 'rkp.transform({ code }) ' + JSON.stringify(text));
check(/needs Node\\.js 22\\.15/.test(text.message) || (await rkp.transform({ code: 'let a = ;' }).catch((error) => error)) instanceof BuildError, 'a text that does not parse');
check(/^TypeError: .*needs the arguments/.test(thrown('webpack')), 'a name alone: ' + thrown('webpack'));

// Options of other kinds: text around the files, dropped calls, packages left out, extensions to try.
const wrapped = await build({ metafile: 'dist/meta.json', entries: 'api-main.js', outfile: 'dist/wrapped.mjs', define: { __ANSWER__: '1' }, loader: { '.txt': 'text' }, banner: { js: '// top', css: '/* top */' }, footer: '// bottom', drop: ['console'], pure: ['unusedHelper'], packages: 'external', resolveExtensions: ['.js', 'mjs'], preserveSymlinks: true });
const wrappedText = readFileSync('dist/wrapped.mjs', 'utf8');
check(wrapped.ok && wrappedText.startsWith('// top\\n') && wrappedText.includes('// bottom') && !wrappedText.includes('console.log'), 'banner, footer and drop ' + wrappedText);
check(readFileSync('dist/wrapped.css', 'utf8').startsWith('/* top */'), 'the css banner');
check(wrapped.metafile && wrapped.metafile.inputs['api-main.js'] && Object.keys(wrapped.metafile.outputs).includes('dist/wrapped.mjs'), 'the metafile in the result ' + JSON.stringify(wrapped.metafile && { inputs: Object.keys(wrapped.metafile.inputs), outputs: Object.keys(wrapped.metafile.outputs) }) + ' cwd ' + process.cwd());

// A page, with a folder of output.
const page = await build({ entries: 'index.html', outdir: 'dist/page' });
check(page.files.some((f) => f.endsWith('index.html')), 'page files ' + JSON.stringify(page.files));
check(/<script type="module" src="\\.\\/api-main\\.js">/.test(readFileSync('dist/page/index.html', 'utf8')), 'the page points at the built script: ' + readFileSync('dist/page/index.html', 'utf8'));

// The result lists every file the build wrote, and each of them is on disk: a page with a style sheet (the style sheet's stand-in script is not
// written), source maps and the metafile.
mkdirSync('sheetpage', { recursive: true });
writeFileSync('sheetpage/index.html', '<!doctype html><html><head><link rel="stylesheet" href="./style.css"></head><body><script type="module" src="./main.js"></script></body></html>\\n');
writeFileSync('sheetpage/style.css', 'h1 { color: red; }\\n');
writeFileSync('sheetpage/main.js', "console.log('page');\\n");
const listed = await build({ entries: 'sheetpage/index.html', outdir: 'sheetpage/out', sourcemap: true, metafile: 'sheetpage/meta.json' });
const onDisk = (dir) => readdirSync(dir, { recursive: true, withFileTypes: true }).filter((e) => e.isFile()).map((e) => join(e.parentPath ?? e.path, e.name));
check(listed.files.every((f) => existsSync(f)), 'every file listed exists ' + JSON.stringify(listed.files));
check(!listed.stdout.split('\\n').some((l) => /style\\.js\\b/.test(l)), 'the stand-in script of the style sheet is not printed: ' + listed.stdout);
const expected = [...onDisk('sheetpage/out'), join(process.cwd(), 'sheetpage/meta.json')].map((f) => join(process.cwd(), f.replace(process.cwd(), ''))).sort();
check(JSON.stringify([...listed.files].sort()) === JSON.stringify(expected), 'files are what the build wrote: ' + JSON.stringify(listed.files) + ' against ' + JSON.stringify(expected));
for (const kind of ['entry', 'map', 'html']) check(Object.values(listed.metafile.outputs).some((o) => o.kind === kind), 'the metafile has a ' + kind + ' output');
check(Object.keys(listed.metafile.outputs).every((k) => existsSync(k)), 'the keys of outputs are paths from the working folder: ' + Object.keys(listed.metafile.outputs));

// Federation options given as an object.
const fed = await build({ entries: 'remote.js', outdir: 'dist/fed', federation: { name: 'remote', filename: 'remoteEntry.js', exposes: { './hello': './remote.js' } } });
check(existsSync('dist/fed/remoteEntry.js') && fed.ok, 'federation options as an object');

// A failed build rejects with the errors the program reported; a typo in an option is a TypeError.
try {
  await build({ entries: 'missing.js', outfile: 'dist/x.mjs' });
  check(false, 'a missing entry did not fail');
} catch (error) {
  check(error instanceof BuildError && error.errors.length > 0 && error.status !== 0 && error.message === error.errors.join('\\n'), 'BuildError ' + error);
}
try {
  await build({ entries: 'api-main.js', outfile: 'dist/y.mjs', minfy: true });
  check(false, 'an unknown option was accepted');
} catch (error) {
  check(error instanceof TypeError && /minfy/.test(error.message), 'unknown option ' + error);
}
const raw = await run(['--version']);
check(raw.status === 0 && raw.stdout.startsWith('rkp '), 'run');

// The server answers and stops.
const server = await serve({ entries: 'api-main.js', port: ${port} });
const page2 = await fetch(server.url).then((r) => r.text());
check(/<script/.test(page2), 'the server served a page');
await server.close();

if (problems.length) { console.log(problems.join('\\n')); process.exit(1); }
console.log('api ok');
`,
);
const api = run(process.execPath, ['api.mjs'], { cwd: project, env: { ...process.env, RATHKIT_PACK_BIN: '' } });
if (api.status !== 0 || api.stdout.trim() !== 'api ok') fail(`the API: ${api.stdout}${api.stderr}`);

// The types fit how it is used (when a TypeScript compiler is at hand: test-deps has one).
const tsc = join(testModules, 'typescript', 'bin', 'tsc');
if (existsSync(tsc)) {
  writeFileSync(join(project, 'use.mts'), `import { build, serve, type Options, BuildError } from '@rathkit/pack';
const typed: Options = { target: 'es2019', jsxDev: true, tsconfigRaw: { compilerOptions: {} }, inject: ['shim.js'], legalComments: 'linked', entryNames: '[name]-[hash]', chunkNames: 'c-[hash]', outExtension: { '.js': '.mjs' }, pure: ['a.b'], metafile: 'meta.json', entries: 'a.js', banner: { css: 'x' }, footer: 'y', drop: ['console', 'debugger'], packages: 'external', resolveExtensions: ['.ts'], preserveSymlinks: true, envDir: '.', envPrefix: ['A_'], envFiles: false, ssr: true, environment: 'ssr' };
await build({ entries: 'a.js', drop: ['alert'] });
// @ts-expect-error what is dropped is a name
await build({ entries: 'a.js', drop: [1] });
const options: Options = { entries: ['a.js'], outdir: 'dist', minify: { whitespace: true }, define: { A: '1' }, loader: { '.svg': 'dataurl' }, federation: { name: 'x' } };
const result = await build(options);
const files: string[] = result.files;
// @ts-expect-error a typo is not an option
await build({ entries: 'a.js', outfiel: 'x' });
// @ts-expect-error a loader that does not exist
await build({ entries: 'a.js', loader: { '.x': 'nope' } });
const server = await serve({ entries: 'a.js' });
const address: string = server.url;
void [files, address, BuildError, typed];
`);
  const t = run(process.execPath, [tsc, '--noEmit', '--strict', '--module', 'nodenext', '--moduleResolution', 'nodenext', '--target', 'es2022', '--skipLibCheck', 'false', 'use.mts'], { cwd: project });
  if (t.status !== 0) fail(`the types: ${t.stdout}${t.stderr}`);
}

console.log('npm wrapper: packages are plain, the launcher starts the program, passes arguments and exit codes, explains a missing build, and the API builds, serves and is typed');
rmSync(tmp, { recursive: true, force: true });
