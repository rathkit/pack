// The types of `@rathkit/pack` (npm/pack/index.d.ts): tests/types/rkp.ts has right and wrong calls, checked with each TypeScript there is, and the right ones of
// Pack's own options once more in a project without the other tools.
//
//   RATHKIT_TEST_DEPS=DIR RATHKIT_RSBUILD_DEPS=DIR node tools/check-types.mjs
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const root = path.dirname(import.meta.dirname);
const stores = [process.env.RATHKIT_TEST_DEPS ?? path.join(root, 'test-deps'), process.env.RATHKIT_RSBUILD_DEPS ?? path.join(root, 'test-deps-rsbuild'), process.env.RATHKIT_LIBRARY_DEPS ?? path.join(root, 'test-deps-libraries')].map((dir) => path.join(dir, 'node_modules', '.pnpm')).filter((dir) => fs.existsSync(dir));
const versions = (name) => stores.flatMap((store) => fs.readdirSync(store).filter((one) => one.startsWith(`${name.replace('/', '+')}@`)).map((one) => path.join(store, one, 'node_modules', name))).filter((dir) => fs.existsSync(dir));
const work = fs.mkdtempSync(path.join(os.tmpdir(), 'types-'));
const both = ['webpack', '@rspack/core', 'esbuild', 'vite', 'rollup', 'rolldown', '@swc/core', 'terser', 'typescript', 'lightningcss', '@rsbuild/core', '@rslib/core', 'tsdown', 'tsup', 'unbuild', 'bunchee', 'bun-types', '@parcel/core', '@farmfe/core'];
let failed = 0;
const fail = (text) => (failed++, console.log(`FAIL types: ${text}`));
const compilers = new Map(versions('typescript').map((dir) => [JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8')).version, dir]));
if (compilers.size === 0 || both.some((name) => !versions(name)[0])) {
  console.log('types: TypeScript, webpack, Rspack, esbuild, Vite, Rollup, Rolldown, swc, Terser, Lightning CSS, Rsbuild, Rslib, tsdown, tsup, unbuild, bunchee, Parcel, Farm or the types of Bun is not installed (test-deps, test-deps-rsbuild, test-deps-libraries); skipped');
  process.exit(0);
}
/** A project with the package of this repository and those `packages`. */
function project(name, packages, text) {
  const dir = path.join(work, name);
  fs.mkdirSync(path.join(dir, 'node_modules', '@rathkit'), { recursive: true });
  fs.cpSync(path.join(root, 'npm', 'pack'), path.join(dir, 'node_modules', '@rathkit', 'pack'), { recursive: true });
  for (const one of packages) {
    fs.mkdirSync(path.dirname(path.join(dir, 'node_modules', one)), { recursive: true });
    // (`@types/bun` has the name `bun` for the same types.)
    if (one === 'bun-types') fs.writeFileSync(path.join(dir, 'bun.d.ts'), '/// <reference types="bun-types" />\n');
    fs.symlinkSync(fs.realpathSync(versions(one)[0]), path.join(dir, 'node_modules', one), 'dir');
  }
  fs.writeFileSync(path.join(dir, 'use.ts'), text);
  fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { noEmit: true, strict: true, skipLibCheck: packages.length > 0, module: 'esnext', moduleResolution: 'bundler', target: 'es2022', lib: ['es2022', 'dom'], types: [] }, files: packages.includes('bun-types') ? ['use.ts', 'bun.d.ts'] : ['use.ts'] }));
  return dir;
}
const check = (compiler, dir) => {
  const { stdout, stderr } = spawnSync(process.execPath, [path.join(compiler, fs.existsSync(path.join(compiler, 'bin', 'tsc')) ? 'bin/tsc' : 'bin/tsc.js'), '-p', dir, '--pretty', 'false'], { cwd: dir, encoding: 'utf8' });
  return (stdout + stderr).trim();
};
const source = fs.readFileSync(path.join(root, 'tests', 'types', 'rkp.ts'), 'utf8');
const marked = project('marked', both, source);
// Without the marks each wrong line shows its text.
const wanted = [...source.matchAll(/@ts-expect-error (.*)\r?\n(.*)/g)].map(([, text, line]) => ({ text, line: line.trim() }));
const plain = project('plain', both, source.replaceAll('// @ts-expect-error', '//'));
const alone = project('alone', [], "import { build, rkp } from '@rathkit/pack';\nexport const made = [build({ entries: 'a' }), rkp({ entries: 'a' }), rkp('webpack', { anything: 1 }), rkp('esbuild', { anything: 1 }), rkp.transform('esbuild', 'x'), rkp('vite', { anything: 1 }), rkp.createBuilder('vite'), rkp.createServer('vite'), rkp('rollup', { anything: 1 }), rkp.watch('rolldown', { anything: 1 }), rkp('swc', { anything: 1 }), rkp.transform('swc', 'x'), rkp.minify('terser', 'x'), rkp.transpileModule('typescript', 'x', {}), rkp.transform({ code: 'x' }), rkp.minifySync({ code: 'x', file: 'a.ts' })];\n");
for (const [version, dir] of compilers) {
  const clean = check(dir, marked);
  if (clean) fail(`TypeScript ${version}:\n${clean}`);
  const said = check(dir, plain);
  for (const { text, line } of wanted) if (!said.includes(text)) fail(`TypeScript ${version}: \`${line}\` is an error without "${text}":\n${said}`);
  const without = check(dir, alone);
  if (without) fail(`TypeScript ${version}, a project without the tools:\n${without}`);
}
fs.rmSync(work, { recursive: true, force: true });
if (!failed) console.log(`types: ${wanted.length} wrong calls are errors and the right ones are not, with TypeScript ${[...compilers.keys()].join(' and ')}`);
process.exit(failed ? 1 : 0);
