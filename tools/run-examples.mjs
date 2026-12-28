// The projects under examples/ build and run as their README says: each is copied, given the packages it names, and its own `build` script is run.
// Then what npm/pack/AGENTS.md states as facts is tried.
//   node tools/run-examples.mjs
import { spawn, spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { delimiter, dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { tmpdir } from 'node:os';
import { testModules, installHint } from './lib/test-deps.mjs';
import { checkPage, findBrowser } from './lib/browser-check.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const bin = process.env.RATHKIT_PACK_BIN ?? join(root, 'target', 'release', process.platform === 'win32' ? 'rkp.exe' : 'rkp');
if (!existsSync(join(testModules, 'react'))) {
  console.log(`examples: skipped (run ${installHint} first)`);
  process.exit(0);
}
const tmp = mkdtempSync(join(tmpdir(), 'examples-'));
let checks = 0;
const check = (ok, what, detail = '') => {
  checks++;
  if (!ok) throw new Error(`${what}${detail === '' ? '' : `\n${typeof detail === 'string' ? detail : JSON.stringify(detail)}`}`);
};
const env = { ...process.env, RATHKIT_PACK_BIN: bin };
/** A copy of a project with node_modules: this package as it is published, and the packages package.json names. */
const install = (name, from) => {
  const dir = join(tmp, name);
  if (from) cpSync(from, dir, { recursive: true });
  const modules = join(dir, 'node_modules');
  mkdirSync(join(modules, '@rathkit'), { recursive: true });
  cpSync(join(root, 'npm', 'pack'), join(modules, '@rathkit', 'pack'), { recursive: true });
  const { dependencies, devDependencies } = from ? JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8')) : {};
  for (const p of Object.keys({ ...dependencies, ...devDependencies })) if (p !== '@rathkit/pack') symlinkSync(join(testModules, p), join(modules, p), 'junction');
  mkdirSync(join(modules, '.bin'));
  const launcher = join(modules, '@rathkit', 'pack', 'bin', 'rkp.js');
  if (process.platform === 'win32') writeFileSync(join(modules, '.bin', 'rkp.cmd'), `@node "${launcher}" %*\r\n`);
  else writeFileSync(join(modules, '.bin', 'rkp'), `#!/bin/sh\nexec node "${launcher}" "$@"\n`, { mode: 0o755 });
  return dir;
};
/** Runs a command line as a script of package.json is run. */
const shell = (dir, line) => spawnSync(line, { cwd: dir, shell: true, encoding: 'utf8', timeout: 120000, env: { ...env, PATH: join(dir, 'node_modules', '.bin') + delimiter + process.env.PATH } });
const script = (dir, name) => JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8')).scripts[name];
const built = (name) => {
  const dir = install(name, join(root, 'examples', name));
  const run = shell(dir, script(dir, 'build'));
  check(run.status === 0 && !/warning/i.test(run.stderr), `${name}: the build script`, run);
  return { dir, run };
};
/** What TypeScript reports about a project with these settings. */
const tsc = (dir, config) => {
  writeFileSync(join(dir, 'tsconfig.check.json'), JSON.stringify(config));
  return spawnSync(process.execPath, [join(testModules, 'typescript', 'bin', 'tsc'), '--noEmit', '-p', 'tsconfig.check.json'], { cwd: dir, encoding: 'utf8' }).stdout;
};
const node = (dir, code) => spawnSync(process.execPath, ['--input-type=module', '-e', code], { cwd: dir, encoding: 'utf8', timeout: 30000 });

let failed;
const children = [];
try {
  const examples = readdirSync(join(root, 'examples'), { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => e.name).sort();
  check(examples.join() === 'library,page,script,server', 'every example is checked here', examples);
  for (const name of examples) check(readFileSync(join(root, 'examples', 'README.md'), 'utf8').includes(`[${name}](${name})`), `${name} is in examples/README.md`);

  {
    const { dir } = built('page');
    const files = readdirSync(join(dir, 'dist'), { recursive: true }).map(String);
    check(files.includes('index.html') && files.filter((f) => f.endsWith('.js')).length >= 2 && files.some((f) => f.endsWith('.css')), 'page: a page, two scripts or more and a style sheet', files);
    if (findBrowser()) {
      const result = await checkPage(join(dir, 'dist'), { text: 'About', selector: 'img' });
      check(result.ok, 'page: it shows in a browser', result);
    } else console.log('examples: no browser found, the page is built and not opened');
    // React's types are not in test-deps, so what follows from their absence is left out (TS7016: no types for a module, TS7026: no JSX elements).
    const types = tsc(dir, { extends: './tsconfig.json', include: ['src'] });
    check(types.includes('TS7016') && types.split('\n').every((line) => !/^\S.*error/.test(line) || /TS7016|TS7026/.test(line)), 'page: its types are right', types);
  }
  {
    const { dir } = built('library');
    const manifest = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'));
    check(manifest.exports && manifest.types, 'library: package.json names what was written', manifest);
    const user = join(tmp, 'user');
    mkdirSync(join(user, 'node_modules'), { recursive: true });
    symlinkSync(dir, join(user, 'node_modules', 'example-library'), 'junction');
    const run = node(user, "import { createRequire } from 'node:module'; import { slug } from 'example-library'; console.log(slug('Hello, World!'), createRequire(process.cwd() + '/x.js')('example-library').slug('A b', { separator: '_' }));");
    check(run.stdout === 'hello-world a_b\n', 'library: import and require', run);
    writeFileSync(join(user, 'use.ts'), "import { slug, type SlugOptions } from 'example-library';\nconst o: SlugOptions = { separator: '.' };\nexport const s: string = slug('a', o);\n// @ts-expect-error a number is no text\nslug(1);\n");
    const types = tsc(user, { compilerOptions: { strict: true, module: 'nodenext', target: 'es2022', types: [] }, files: ['use.ts'] });
    check(types === '', 'library: its types', types);
  }
  {
    const { dir } = built('server');
    const child = spawn(process.execPath, ['--enable-source-maps', 'dist/server.mjs'], { cwd: dir, env: { ...process.env, PORT: '0' }, stdio: ['ignore', 'pipe', 'inherit'] });
    children.push(child);
    const port = await new Promise((resolve, reject) => {
      let text = '';
      child.stdout.on('data', (d) => {
        text += d;
        const at = /listening on (\d+)/.exec(text);
        if (at) resolve(at[1]);
      });
      child.on('exit', () => reject(new Error(`server: it stopped\n${text}`)));
    });
    const answer = await (await fetch(`http://127.0.0.1:${port}/?name=Ada`)).json();
    check(answer.version === '1.0.0' && answer.text === 'Hello, Ada', 'server: it answers', answer);
  }
  {
    const { dir, run } = built('script');
    check(run.stdout === '2 files, 2 modules\n', 'script: what it prints', run);
    check(node(dir, "await import('./dist/main.mjs')").stdout === 'apples: 3\npears: 5\n', 'script: the program');
    writeFileSync(join(dir, 'src', 'main.js'), "import './not-there.js';\n");
    const broken = shell(dir, script(dir, 'build'));
    check(broken.status === 1 && /src[\\/]main\.js:1:1: Cannot find '\.\/not-there\.js'/.test(broken.stderr), 'script: an error names its place', broken);
  }
  {
    // What AGENTS.md says.
    const guide = readFileSync(join(root, 'npm', 'pack', 'AGENTS.md'), 'utf8');
    const dir = install('facts');
    for (const [name, text] of Object.entries({
      'package.json': '{ "type": "module" }',
      'index.html': '<!doctype html><title>x</title><script type="module" src="./src/main.ts"></script>',
      'src/main.ts': "import text from './a.txt';\nconst n: number = 'not a number';\nconsole.log(n, text, import.meta.env.MODE, process.env.NODE_ENV);\n",
      'src/server.ts': "import fs from 'node:fs';\nconsole.log(typeof fs.readFileSync, import.meta.env.MODE);\n",
      'src/index.ts': 'export const one: number = 1;\n',
      'src/a.txt': 'text of a',
      'vite.config.ts': "export default { define: { FROM_VITE: '1' } };\n",
    })) {
      mkdirSync(dirname(join(dir, name)), { recursive: true });
      writeFileSync(join(dir, name), text);
    }
    symlinkSync(join(testModules, 'typescript'), join(dir, 'node_modules', 'typescript'), 'junction');
    const lines = [...guide.matchAll(/^\| a[^|]* \| `(rkp bundle .+)` \|$/gm)].map((m) => m[1]);
    check(lines.length === 5, 'the guide has five builds', lines);
    for (const line of lines) {
      const run = shell(dir, line + (line.includes('main.ts') || line.includes('index.html') ? ' --loader .txt=text' : ''));
      check(run.status === 0, `the guide: ${line}`, run);
    }
    const page = node(dir, "await import('./dist/app.js')");
    check(page.stdout === 'not a number text of a production production\n', 'the guide: types are not checked, the mode, NODE_ENV, --loader', page);
    check(node(dir, "await import('./dist/server.mjs')").stdout === 'function production\n', 'the guide: a program for Node');
    const printed = shell(dir, 'rkp bundle src/server.ts');
    check(printed.status === 0 && printed.stdout.includes('readFileSync'), 'the guide: without an output the bundle is printed', printed);
    check(shell(dir, 'rkp bundle index.html').status !== 0, 'the guide: a page needs --outdir');
    check(shell(dir, 'rkp bundle src/server.ts --outfiel x.js').status === 2, 'the guide: a wrong command line is exit code 2');
    check(shell(dir, 'rkp bundle src/nothing.ts --outfile x.js').status === 1, 'the guide: a failed build is exit code 1');
    for (const file of guide.matchAll(/`([\w.]+\.d\.ts)`/g)) check(existsSync(join(root, 'npm', 'pack', file[1])), `the guide: ${file[1]} is in the package`);
    const files = JSON.parse(readFileSync(join(root, 'npm', 'pack', 'package.json'), 'utf8')).files;
    check(files.includes('AGENTS.md'), 'the guide is in the package', files);
  }
} catch (error) {
  failed = error;
}
for (const child of children) child.kill();
if (failed) {
  console.log(`FAIL examples: ${failed.message}\nkept ${tmp}`);
  process.exit(1);
}
try { rmSync(tmp, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 }); } catch {}
console.log(`examples: all ${checks} checks pass`);
process.exit(0);
