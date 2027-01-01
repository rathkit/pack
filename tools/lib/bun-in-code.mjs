// The programs of run-bun.mjs. Each builds with `build` (`Bun.build`, or `rkp('bun', …)` in its place) and says what came of it, as JSON, on a line of its own.
// Run by Bun, and by Node for what does not need Bun itself.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';

const [, , who, wanted = ''] = process.argv;
const inBun = !!process.versions.bun;
const { rkp } = createRequire(import.meta.url)('../../npm/pack/index.js');
const build = who === 'bun' ? globalThis.Bun.build : (options) => rkp('bun', options);

const FILES = {
  'src/index.ts': "import { help } from './help';\nimport pic from './pic.png';\nimport './a.css';\nexport const own: string = help('x') + process.env.NODE_ENV;\nexport const lazy = () => import('./lazy');\nconsole.log(own, /^\\.\\/pic-\\w+\\.png$/.test(pic));\n",
  'src/help.ts': 'export const help = (text: string) => `helped ${text} `;\nexport const unused = "UNUSED";\n',
  'src/lazy.ts': "import { help } from './help';\nexport const later = help('later');\n",
  'src/pic.png': 'PNG',
  'src/a.css': '.a { color: #ff0000 }\n',
  'src/deep/two.ts': "import { help } from '../help';\nconsole.log(help('two'));\n",
  'src/env.js': 'console.log(JSON.stringify([process.env.NODE_ENV, process.env.PUBLIC_A, process.env.OTHER]));\n',
  'src/outside.js': "import { help } from './extern.js';\nconsole.log(help);\n",
  'src/extern.js': "export const help = 'INSIDE';\n",
  'src/jsx.tsx': 'export const a = <div id="x">hi<></></div>;\n',
  'src/plain.js': 'export const a = <p/>;\n',
  'src/data.js': "import text from './t.txt';\nimport json from './j.json';\nimport { q } from './c.toml';\nimport yaml from './y.yaml';\nconsole.log(JSON.stringify([text, json, q, yaml]));\n",
  'src/t.txt': 'text', 'src/j.json': '{ "a": 1 }', 'src/c.toml': 'q = "toml"\n', 'src/y.yaml': 'a: [1, 2]\n',
  'src/drop.js': "import { big } from './big.js';\nconsole.log('GONE', big);\ndebugger;\nDEV: { globalThis.dev = 1 }\nassertThat('NEVER');\nconst kept = assertThat.it;\nexport const keep = typeof kept;\n",
  'src/big.js': "export const big = 'BIG';\n",
  'src/feature.ts': "import { feature } from 'bun:bundle';\nconsole.log(feature('A') ? 'with a' : 'without a', feature('B') ? 'with b' : 'without b');\n",
  'src/license.js': '/*! a license */\nexport const x = 1;\n',
  'src/virtual.js': "import value from 'virtual:x';\nimport { n } from './made.js';\nconsole.log(value, n);\n",
  'src/browser.js': "import { join } from 'node:path';\nimport * as fs from 'node:fs';\nimport { EventEmitter } from 'events';\nconsole.log(join('a', '../b'), typeof fs.readFileSync, typeof EventEmitter);\n",
  'src/server.js': "import { join } from 'node:path';\nimport fs from 'fs';\nconsole.log(join('a', '../b'), typeof fs.readFileSync, import.meta.url.slice(0, 5));\n",
  'src/wrong.js': "import './nothing';\nimport 'no-package';\n",
  'src/syntax.js': 'let a = ;\n',
  'src/page.html': '<!doctype html>\n<html><head><title>T</title><link rel="stylesheet" href="./p.css"></head><body><img src="./i.svg"><script type="module" src="./page.ts"></script></body></html>\n',
  'src/page.ts': "import './a.css';\nconsole.log('ran' as string);\n", 'src/p.css': '.p { top: 0 }\n', 'src/i.svg': '<svg/>',
};

const hidden = (text) => text.replace(/([-.])[0-9a-zA-Z]{8}(?=\.\w+(?:\.map)?$)/, '$1HASH').replace(/^(.*\/)?(?:chunk|lazy)-HASH/, '$1part-HASH');
const short = (file) => hidden(path.isAbsolute(file) ? `D/${path.relative(process.cwd(), file)}`.replaceAll('\\', '/') : file);
/** What a file says when it runs. */
const ran = (text, program = process.execPath) => {
  fs.mkdirSync('ran', { recursive: true });
  const file = `ran/${fs.readdirSync('ran').length}.mjs`;
  fs.writeFileSync(file, text);
  const { stdout, stderr } = spawnSync(program, [file], { encoding: 'utf8' });
  return stdout.trim() || stderr.split('\n').find((line) => /Error/.test(line)) || '';
};
const list = ({ outputs }) => outputs.map((one) => [one.kind, short(one.path), one.type, one.hash === null || one.hash === '00000000' || /^\w{8}$/.test(one.hash), one.sourcemap && short(one.sourcemap.path), one.size > 0]).sort((a, b) => (`${a}` < `${b}` ? -1 : 1));
const first = async (options) => (await build(options)).outputs[0].text();
const wrong = async (options) => {
  try { const { success, outputs, logs } = await build(options); return [success, outputs.length, logs.map(({ name, message, level }) => [name, message, level])]; } catch (error) {
    return [error.name, error.message, error.errors?.map(({ name, message, level, position, code, specifier }) => [name, message.replace(/^Unexpected .*/, 'Unexpected'), level, position && [path.basename(position.file), position.lineText, position.line, position.column, position.offset], code ?? null, specifier ?? null])];
  }
};

const programs = {
  'what comes back': async () => {
    const made = await build({ entrypoints: ['./src/index.ts'] });
    return [Object.keys(made).sort(), made.success, made.logs, list(made), made.outputs[0].path, (await made.outputs[0].arrayBuffer()).byteLength === made.outputs[0].size, made.outputs[0].loader, ran(await made.outputs[0].text()), fs.existsSync('out'), /UNUSED/.test(await made.outputs[0].text())];
  },
  'files of a folder': async () => {
    const made = await build({ entrypoints: ['./src/index.ts', './src/deep/two.ts'], outdir: './out', splitting: true });
    const { stdout } = spawnSync(process.execPath, ['-e', "import('./out/index.js').then(async (m) => console.log((await m.lazy()).later))"], { encoding: 'utf8' });
    return [list(made).filter(([kind]) => kind !== 'chunk'), made.outputs[0].path.endsWith('index.js'), stdout.trim(), fs.existsSync('out/deep/two.js'), fs.existsSync('out/index.css')];
  },
  'shortened': async () => {
    const text = await first({ entrypoints: ['src/deep/two.ts'], minify: true });
    return [ran(text), text.length < 60, /\n./.test(text.trim()), (await first({ entrypoints: ['src/env.js'], minify: { whitespace: true } })).includes('NODE_ENV')];
  },
  'source maps': async () => Promise.all(['linked', 'external', 'inline', 'none', true, false].map(async (sourcemap) => {
    const outdir = `out-${sourcemap}`;
    const made = await build({ entrypoints: ['src/deep/two.ts'], sourcemap, outdir });
    const map = made.outputs.find(({ kind }) => kind === 'sourcemap');
    const code = await made.outputs[0].text();
    return [String(sourcemap), list(made), /sourceMappingURL=(data:|two\.js\.map)?/.exec(code)?.[0] ?? null, map && JSON.parse(await map.text()).sources.map((one) => path.posix.normalize(one)).sort()];
  })),
  'names': async () => [
    list(await build({ entrypoints: ['src/index.ts'], outdir: 'a', naming: { entry: '[dir]/e-[name].[ext]', asset: 'assets/[name].[ext]' } })),
    list(await build({ entrypoints: ['src/deep/two.ts'], outdir: 'b', naming: 'x/[name]-[hash].[ext]', root: '.' })),
    list(await build({ entrypoints: ['src/deep/two.ts'], outdir: 'c', naming: 'program.mjs' })),
    list(await build({ entrypoints: ['src/deep/two.ts', 'src/env.js'], outdir: 'd', root: 'src' })),
  ],
  'addresses': async () => {
    const made = await build({ entrypoints: ['src/index.ts'], publicPath: 'https://cdn/' });
    return [/https:\/\/cdn\/pic-\w{8}\.png/.test(await made.outputs[0].text())];
  },
  'formats and engines': async () => {
    const said = [];
    for (const format of ['esm', 'cjs', 'iife']) said.push(ran((await first({ entrypoints: ['src/deep/two.ts'], format })).replace(/^/, format === 'cjs' ? 'const module = { exports: {} }, exports = module.exports; ' : '')));
    for (const target of ['node', 'bun']) { const text = await first({ entrypoints: ['src/server.js'], target }); said.push(text.startsWith('// @bun'), ran(text)); }
    return said;
  },
  'the environment': async () => {
    const said = [];
    for (const more of [{}, { target: 'node' }, { env: 'inline' }, { env: 'PUBLIC_*' }, { env: 'disable' }, { development: true }, { minify: true, development: true }, { define: { 'process.env.NODE_ENV': '"mine"', 'process.env.OTHER': '"defined"' } }]) {
      const text = await first({ entrypoints: ['src/env.js'], ...more });
      said.push([/stringify\(\[\s*(?:"(\w+)"|'(\w+)'|process)/.exec(text)?.slice(1).find(Boolean) ?? null, text.includes('process.env.PUBLIC_A'), text.includes('process.env.OTHER')]);
    }
    return said;
  },
  'JSX': async () => {
    const said = [];
    for (const more of [{}, { jsx: { runtime: 'classic' } }, { jsx: { importSource: 'preact' } }, { jsx: { runtime: 'classic', factory: 'h', fragment: 'F' } }, { development: true }, { minify: true }]) {
      const text = await first({ entrypoints: ['src/jsx.tsx'], packages: 'external', ...more });
      said.push([/from\s*["']([\w/-]+)["']/.exec(text)?.[1] ?? null, /React\.createElement\(/.test(text), /\bh\(\s*["']div/.test(text), /\bh\(\s*F\b/.test(text)]);
    }
    said.push(/jsx-runtime/.test(await first({ entrypoints: ['src/plain.js'], packages: 'external' })));
    return said;
  },
  'what is left out': async () => {
    const all = { entrypoints: ['src/drop.js'] };
    const text = await first({ ...all, drop: ['console', 'debugger', 'assertThat'], dropLabels: ['DEV'] });
    const whole = await first(all);
    return [['GONE', 'BIG', 'debugger', 'dev', 'NEVER', 'keep'].map((word) => [text.includes(word), whole.includes(word)])];
  },
  'features': async () => [ran(await first({ entrypoints: ['src/feature.ts'], features: ['A'] })), ran(await first({ entrypoints: ['src/feature.ts'] })), /without a|with b/.test(await first({ entrypoints: ['src/feature.ts'], features: ['A'], minify: true }))],
  'banners and licenses': async () => {
    const text = await first({ entrypoints: ['src/license.js'], banner: '// top', footer: '// end' });
    return [text.startsWith('// top\n'), text.trimEnd().endsWith('// end'), text.includes('/*! a license */'), (await first({ entrypoints: ['src/license.js'], minify: true })).includes('/*! a license */')];
  },
  'what stays outside': async () => {
    const said = [];
    for (const external of [['./src/extern.js'], ['*extern.js'], ['./extern.js'], []]) said.push(/from\s*["'](.*?)["']/.exec(await first({ entrypoints: ['src/outside.js'], external }))?.[1] ?? null);
    return said;
  },
  'files from memory': async () => [
    ran(await first({ entrypoints: ['/virtual/main.ts'], files: { '/virtual/main.ts': "import { b } from './b.ts';\nconsole.log(b as string);", '/virtual/b.ts': "export const b: string = 'from memory';" } })),
    ran(await first({ entrypoints: ['/main.js'], files: { '/main.js': new TextEncoder().encode("console.log('bytes')") } })),
    ran(await first({ entrypoints: ['/main.js'], files: { '/main.js': new Blob(["console.log('blob')"]) } })),
  ],
  'plugins': async () => {
    const heard = [];
    const plugin = {
      name: 'own',
      setup(make) {
        heard.push(['setup', make.config.entrypoints, typeof make.onEnd]);
        make.onStart(() => { heard.push('start'); });
        make.onResolve({ filter: /^virtual:/ }, (args) => { heard.push(['resolve', args.path, path.basename(args.importer), args.kind]); return { path: args.path, namespace: 'own' }; });
        make.onResolve({ filter: /made\.js$/ }, () => ({ path: 'made', namespace: 'own' }));
        make.onLoad({ filter: /.*/, namespace: 'own' }, (args) => { heard.push(['load', args.path, args.namespace]); return args.path === 'made' ? { contents: 'export const n: number = 5;', loader: 'ts' } : { exports: { default: { deep: ['value'] } }, loader: 'object' }; });
        make.onEnd((result) => { heard.push(['end', result.success, result.outputs.length]); });
      },
    };
    const text = await first({ entrypoints: ['src/virtual.js'], plugins: [plugin] });
    const fails = [{ name: 'a', setup() { throw new Error('in setup'); } }, { name: 'b', setup(make) { make.onLoad({ filter: /virtual/ }, () => { throw new Error('in load'); }); } }];
    return [ran(text.replace(/console\.log\((\w+),/, 'console.log(JSON.stringify($1),')), heard.filter((one) => one[0] !== 'load').concat(heard.filter((one) => one[0] === 'load').sort()), ...await Promise.all(fails.map(async (one) => { const said = JSON.stringify(await wrong({ entrypoints: ['src/virtual.js'], plugins: [one] })); return [/in setup/.test(said), /in load/.test(said)]; }))];
  },
  'errors': async () => Promise.all([
    { entrypoints: ['src/wrong.js'] }, { entrypoints: ['src/wrong.js'], throw: false }, { entrypoints: ['src/syntax.js'] }, { entrypoints: ['./nothing.ts'] }, { entrypoints: ['src/env.js'], format: 'cjs', splitting: true },
  ].map(wrong)),
  'wrong options': async () => Promise.all([{}, { entrypoints: 'src/env.js' }, { entrypoints: [] }, { entrypoints: ['src/env.js'], format: 'umd' }, { entrypoints: ['src/env.js'], target: 'x' }, { entrypoints: ['src/env.js'], sourcemap: 'hidden' }].map(wrong)),
  'what was read': async () => {
    const { metafile } = await build({ entrypoints: ['src/deep/two.ts'], metafile: true, outdir: 'out' });
    const [[name, output]] = Object.entries(metafile.outputs);
    return [Object.keys(metafile.inputs).sort(), metafile.inputs['src/deep/two.ts'].imports.map((one) => one.path), name, output.entryPoint, Object.keys(output.inputs).sort()];
  },
  'a page': async () => {
    const made = await build({ entrypoints: ['src/page.html'], outdir: 'out' });
    const page = fs.readFileSync('out/page.html', 'utf8');
    const named = [...page.matchAll(/(?:src|href)="(.*?)"/g)].map((match) => match[1]);
    return [made.success, made.outputs.filter((one) => one.kind === 'entry-point').map((one) => path.extname(one.path)).sort(), named.every((one) => fs.existsSync(path.join('out', one))), /\.a\s*\{/.test(named.filter((one) => one.endsWith('.css')).map((one) => fs.readFileSync(path.join('out', one), 'utf8')).join(''))];
  },
  // What only Bun has: these do not run in Node.
  'data files': inBun && (async () => [ran(await first({ entrypoints: ['src/data.js'] }))]),
  "Node's modules in a browser": inBun && (async () => [ran(await first({ entrypoints: ['src/browser.js'] })), (await wrong({ entrypoints: ['/a.js'], files: { '/a.js': "import 'child_process'" }, throw: false })).slice(0, 2)]),
};

const top = process.cwd();
for (const [title, program] of Object.entries(programs)) {
  if (!program || !title.includes(wanted)) continue;
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(top, 'case-')));
  for (const [file, text] of Object.entries(FILES)) {
    fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    fs.writeFileSync(path.join(dir, file), text);
  }
  process.chdir(dir);
  let said;
  try { said = await program(); } catch (error) { said = [`threw ${error.stack}`, error.errors?.map(String)]; }
  process.chdir(top);
  console.log(`CASE ${JSON.stringify([title, said])}`);
}
