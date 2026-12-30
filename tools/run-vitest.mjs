// Tests for Vitest under `rkp exec`: a project's tests give the same results as without Pack, test by test, and the modules are Pack's.
//   node tools/run-vitest.mjs
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { tmpdir } from 'node:os';

const repository = join(dirname(fileURLToPath(import.meta.url)), '..');
const bin = process.env.RATHKIT_PACK_BIN ?? join(repository, 'target', 'release', 'rkp');
const modules = join(process.env.RATHKIT_TEST_DEPS ?? join(repository, 'test-deps'), 'node_modules');
if (!existsSync(join(modules, 'vitest'))) {
  console.log('skipped: test-deps has no vitest');
  process.exit(process.env.CI ? 1 : 0);
}
// (`native`: Windows may name the folder in its short form, `RUNNER~1`, and then the same file has two names.)
const top = realpathSync.native(mkdtempSync(join(tmpdir(), 'vitest-')));
let failed = 0;
let checks = 0;
const check = (name, ok, detail = '') => {
  checks++;
  if (ok) return;
  failed++;
  console.log(`FAIL ${name}${detail ? `: ${detail}` : ''}`);
};

const files = {
  'package.json': '{ "type": "module" }',
  'vitest.config.js': `import { fileURLToPath } from 'node:url';
export default {
  resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) } },
  define: { __BUILD__: JSON.stringify('sample') },
  plugins: [
    { name: 'virtual', resolveId: (id) => (id === 'virtual:answer' ? '\\0answer' : null), load: (id) => (id === '\\0answer' ? 'export const answer = 42;' : null) },
    { name: 'changes', transform: { filter: { id: /changed\\.ts$/ }, handler: (code) => code.replace('as written', 'as changed') } },
  ],
  test: { include: ['test/*.test.ts', 'test/*.test.tsx'], setupFiles: ['./test/setup.ts'], css: true },
};
`,
  'src/math.ts': `export enum Mode { Fast = 1, Slow }
export const enum Level { Low = 3 }
export interface Shape { area(): number }
export abstract class Base { constructor(protected readonly name: string) {} label(): string { return this.name; } }
export class Square extends Base implements Shape {
  #side: number;
  static made = 0;
  constructor(side: number) { super('square'); this.#side = side; Square.made++; }
  area() { return this.#side ** 2; }
}
export const add = <T extends number>(a: T, b: T): number => a + b;
export let count = 0;
export const bump = () => { count++; };
export default function twice(n: number): number { return add(n, n); }
export type { Shape as S };
`,
  // Nothing but names passed on, and nothing but types.
  'src/index.ts': "export { add, Square } from './math';\nexport * as math from './math';\nexport * from './types';\nexport type { Shape } from './math';\n",
  'src/types.ts': 'export interface Name { first: string }\nexport type Names = Name[];\n',
  'src/api.ts': `import { add } from './math';
export async function load(id: number): Promise<{ id: number; sum: number }> { return { id, sum: add(id, 1) }; }
export const lazy = () => import('./math').then((m) => m.default(4));
export const fail = () => {
  const reason: string = 'on purpose';
  throw new Error(reason);
};
`,
  // Two modules that import each other.
  'src/even.ts': "import { odd } from './odd';\nexport const even = (n: number): boolean => n === 0 || odd(n - 1);\n",
  'src/odd.ts': "import { even } from './even';\nexport const odd = (n: number): boolean => n !== 0 && even(n - 1);\n",
  // No semicolons (issues 425 and 426).
  'src/bare.tsx': `/** @jsxRuntime classic @jsx h */
import { add } from './math'
export class Router {
  get!: number
  post!: number
  routes = add(1, 1)
}
export const log: number[] = []
const push = (n: number) => log.push(n)
const h = (tag: string, props: { id?: string } | null, ...children: unknown[]) => ({ tag, id: props?.id, children })
export const view = <b id="x">text</b>
add(1, 2) // a comment
push(add(2, 3))
`,
  'src/changed.ts': "export const text: string = 'as written';\n",
  'src/legacy.cjs': 'module.exports = { old: true, sum: (a, b) => a + b };\n',
  'src/names.module.css': '.button { color: teal }\n',
  'src/data.json': '{ "items": ["one", "two"] }\n',
  'src/view.tsx': `/** @jsxRuntime classic @jsx h */
import data from './data.json';
const h = (tag: string, props: Record<string, unknown> | null, ...children: unknown[]) => ({ tag, id: props?.id, children });
export const View = ({ title }: { title: string }) => <section id="a"><h1>{title}</h1>{data.items.map((i) => <li key={i}>{i}</li>)}</section>;
`,
  'test/setup.ts': "(globalThis as Record<string, unknown>).setUp = 'yes' as string;\n",
  'test/basics.test.ts': `import { describe, expect, it } from 'vitest';
import twice, { Level, Mode, Square, bump, count } from '@/math';
import * as all from '../src/index';
import * as math from '../src/math';
import { even } from '../src/even';
import { Router, log, view } from '../src/bare';
import { text } from '../src/changed';
import { View } from '../src/view';
import names from '../src/names.module.css';
import legacy from '../src/legacy.cjs';
import { answer } from 'virtual:answer';
declare const __BUILD__: string;
describe('modules', () => {
  it('runs TypeScript', () => { expect(all.add(1, 2)).toBe(3); expect(twice(4)).toBe(8); expect(Mode[1]).toBe('Fast'); expect(Level.Low).toBe(3); });
  it('has classes', () => { const s = new Square(3); expect(s.area()).toBe(9); expect(s.label()).toBe('square'); expect(Square.made).toBe(1); });
  it('keeps bindings live', () => { expect(count).toBe(0); bump(); expect(count).toBe(1); expect(math.count).toBe(1); });
  it('has one instance of a module', () => { expect(all.Square).toBe(Square); expect(all.math.Square).toBe(Square); });
  it('passes names on', () => expect(Object.keys(all).sort()).toEqual(['Square', 'add', 'math']));
  it('has modules that import each other', () => expect([even(4), even(5)]).toEqual([true, false]));
  it('reads code without semicolons', () => { expect(Object.keys(new Router())).toEqual(['get', 'post', 'routes']); expect(view.id).toBe('x'); expect(log).toEqual([5]); });
  it('leaves modules to the plugins that change them', () => expect(text).toBe('as changed'));
  it('has JSX, JSON and CSS', () => { expect(View({ title: 'hi' }).children).toHaveLength(2); expect(names.button).toMatch(/button/); });
  it('loads CommonJS and virtual modules', () => { expect(legacy.sum(1, 1)).toBe(2); expect(answer).toBe(42); });
  it('has import.meta and define', () => { expect(import.meta.env.MODE).toBe('test'); expect(import.meta.url).toMatch(/basics\\.test\\.ts$/); expect(__BUILD__).toBe('sample'); });
  it('runs the setup file', () => expect((globalThis as Record<string, unknown>).setUp).toBe('yes'));
  it('has inline snapshots', () => expect({ a: 1 }).toMatchInlineSnapshot(\`
    {
      "a": 1,
    }
  \`));
});
`,
  // (Vite's: it knows the files.)
  'test/globs.test.ts': `import { expect, it } from 'vitest';
it('has globs', () => expect(Object.keys(import.meta.glob('../src/*.json'))).toEqual(['../src/data.json']));
`,
  'test/mocks.test.ts': `import { expect, it, vi } from 'vitest';
import { lazy, load } from '../src/api';
import { add } from '../src/math';
const { value } = vi.hoisted(() => ({ value: 100 }));
vi.mock('../src/math', async (original) => ({ ...(await original<typeof import('../src/math')>()), add: vi.fn(() => value), default: (n: number) => n * 10 }));
it('mocks a module for what imports it', async () => { expect(await load(1)).toEqual({ id: 1, sum: 100 }); expect(add).toHaveBeenCalledWith(1, 1); });
it('mocks a dynamic import', async () => expect(await lazy()).toBe(40));
it('gives the real module back', async () => { const real = await vi.importActual<typeof import('../src/math')>('../src/math'); expect(real.add(1, 2)).toBe(3); });
it('loads a module again', async () => { vi.resetModules(); vi.doUnmock('../src/math'); expect(await (await import('../src/api')).lazy()).toBe(8); });
`,
  'test/automock.test.ts': `import { expect, it, vi } from 'vitest';
import * as api from '../src/api';
vi.mock('../src/api');
it('makes mocks of its own', async () => { expect(vi.isMockFunction(api.load)).toBe(true); expect(await api.load(1)).toBeUndefined(); });
`,
  // These fail, and both runs must say so at the same places.
  'test/errors.test.ts': `import { expect, it } from 'vitest';
import { fail, load } from '../src/api';
interface Result { id: number }
it('throws in a module', () => fail());
it('fails in the test', async () => {
  const result: Result = await load(1);
  expect(result.id).toBe(2);
});
`,
  'test/dom.test.tsx': `// @vitest-environment happy-dom
import { expect, it } from 'vitest';
import { View } from '../src/view';
import { load } from '../src/api';
import names from '../src/names.module.css';
it('runs with a document', async () => {
  document.body.innerHTML = '<p>text</p>';
  expect(document.querySelector('p')?.textContent).toBe('text');
  expect(View({ title: 'hi' }).id).toBe('a');
  expect(await load(1)).toEqual({ id: 1, sum: 2 });
  expect(names.button).toMatch(/button/);
  expect(import.meta.env.SSR).toBeFalsy();
});
`,
};

/** The project in a folder of its own (Vitest keeps modules in `node_modules`), and the results of a run in it: by test, how it ended and where it failed. */
const project = (name) => {
  const dir = join(top, name);
  for (const [file, text] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, file)), { recursive: true });
    writeFileSync(join(dir, file), text);
  }
  mkdirSync(join(dir, 'node_modules'));
  for (const dep of ['vitest', 'vite', 'happy-dom']) symlinkSync(realpathSync(join(modules, dep)), join(dir, 'node_modules', dep), 'junction');
  return dir;
};
const vitest = join('node_modules', 'vitest', 'vitest.mjs');
const results = (dir, command, args) => {
  const out = join(dir, 'results.json');
  rmSync(out, { force: true });
  const run = spawnSync(command, [...args, vitest, 'run', '--reporter=json', `--outputFile=${out}`], { cwd: dir, encoding: 'utf8', timeout: 120000, env: { ...process.env, CI: '1', NO_COLOR: '1', RATHKIT_PLUGIN_DEBUG: '1' } });
  const tests = new Map();
  if (existsSync(out)) {
    for (const file of JSON.parse(readFileSync(out, 'utf8')).testResults) {
      const short = file.name.replaceAll('\\', '/').split('/').pop();
      if (!file.assertionResults.length) tests.set(short, `no tests: ${file.message}`);
      for (const test of file.assertionResults) {
        const places = test.failureMessages.flatMap((m) => [...m.matchAll(/((?:src|test)[\\/][\w.]+:\d+:\d+)/g)].map((p) => p[1].replaceAll('\\', '/')));
        tests.set(`${short} > ${test.fullName}`, [test.status, test.failureMessages.map((m) => m.split('\n')[0]).join(), ...places].join(' | '));
      }
    }
  }
  return { ...run, tests };
};
const same = (name, got, want) => {
  check(`${name}: runs the same tests`, got.tests.size === want.tests.size && got.status === want.status, `${got.tests.size} of ${want.tests.size}, status ${got.status} and ${want.status}\n${got.stderr.slice(0, 3000)}`);
  for (const [test, how] of want.tests) check(`${name}: ${test}`, got.tests.get(test) === how, `\n  without Pack: ${how}\n  with Pack:    ${got.tests.get(test)}`);
};

const plain = results(project('plain'), process.execPath, []);
const failures = [...plain.tests].filter(([, how]) => !how.startsWith('passed'));
check('without Pack, all tests pass but the two that should not', plain.tests.size === 22 && failures.length === 2 && failures.every(([test]) => test.startsWith('errors.test.ts')), `${plain.tests.size} tests\n${failures.map((f) => f.join(' ')).join('\n')}\n${plain.stderr.slice(0, 3000)}`);
check('an error in a module is shown where it was written', failures.some(([, how]) => how.includes('src/api.ts:6:9')), failures.join('\n'));

const dir = project('pack');
const pack = results(dir, bin, ['exec']);
same('first run', pack, plain);
// Which modules are Pack's: all scripts but those a plugin changes and the tests that mock or have a glob. Counted, so that a change that turns Pack off is seen.
const said = Object.fromEntries([...pack.stderr.matchAll(/^runner (\w+): (\d+) modules by Pack, (\d+) by Vite: (.*)$/gm)].map(([, name, ours, , vite]) => [name, { ours: Number(ours), vite: vite.trim().split(' ') }]));
const scripts = (said.ssr?.vite ?? ['nothing was said']).filter((file) => /\.tsx?$/.test(file)).sort().join(' ');
check('the server modules are made by Pack', said.ssr?.ours >= 10 && scripts === '/src/changed.ts /test/automock.test.ts /test/globs.test.ts /test/mocks.test.ts', JSON.stringify(said));
check('modules for a document are made by Pack', said.client?.ours >= 4, JSON.stringify(said));
same('second run', results(dir, bin, ['exec']), plain);

rmSync(top, { recursive: true, force: true });
console.log(failed ? `${failed} of ${checks} checks failed` : `${checks} checks passed`);
process.exit(failed ? 1 : 0);
