// Programs that put a program for Node in one file with ncc, for tools/run-in-code.mjs: each is run with ncc itself and with `rkp('ncc', …)`. What is built is
// put in another place, and there it has to say the same, with the same files beside it.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const files = {
  'package.json': '{ "name": "own", "version": "1.0.0", "license": "MIT" }\n', LICENSE: 'MIT\n',
  'a.txt': 'text a', 'data/b.txt': 'text b', 'data/more/c.txt': 'text c', 'other/a.txt': 'another a',
  'place.js': "const fs = require('fs');\nconst path = require('path');\nconsole.log(fs.readFileSync(path.join(__dirname, 'a.txt'), 'utf8'));\nconst d = path.join(__dirname, 'data');\nconsole.log(fs.readdirSync(d).join());\nconsole.log(require('reads').own, require('reads/two').own);\n",
  'later.js': "const fs = require('fs'), path = require('path');\nconst name = process.env.WHICH || 'b';\nconsole.log(fs.readFileSync(path.join(__dirname, 'data', name + '.txt'), 'utf8'));\n",
  'address.mjs': "import fs from 'node:fs';\nimport { help } from 'reads/help.mjs';\nconsole.log(fs.readFileSync(new URL('./a.txt', import.meta.url), 'utf8'), help());\nexport const own = 1;\n",
  'main.js': "if (require.main === module) console.log('started', process.argv.length);\nexports.a = 1;\n",
  'absent.js': "let other; try { other = require('not-there') } catch (error) { console.log(error.code) }\ntry { require('./neither') } catch (error) { console.log(error.code) }\nimport('./lazy.js').then((all) => console.log(all.default.five));\n",
  'lazy.js': 'exports.five = 5;\n',
  'bang.js': '#!/usr/bin/env node\nconsole.log(require("./package.json").name);\n',
  'typed.ts': "import { Kind, type Words } from './kinds';\nconst words: Words = { text: 'typed' };\nconsole.log(words.text, Kind.B);\nexport default words;\n", 'kinds.ts': 'export enum Kind { A, B }\nexport interface Words { text: string }\n',
  'tsconfig.json': '{ "compilerOptions": { "strict": true, "target": "es2022", "module": "commonjs", "esModuleInterop": true, "types": [] } }\n',
  'fails.js': "function inner() {\n  throw new Error('on purpose');\n}\ntry { inner(); } catch (error) { console.log(error.stack.split('\\n').slice(0, 2).join().replace(/\\(.*[\\\\/]/, '(').replace(/:\\d+\\)$/, ')')); }\n",
  'uses.js': "console.log(require('reads/plain'), require('outside'));\n",
  'module/package.json': '{ "type": "module" }\n', 'module/index.js': "import { five } from '../lazy.js';\nimport { platform } from 'node:os';\nconsole.log(five, typeof platform, typeof import.meta.url);\nexport const own = five;\n",
  'node_modules/reads/package.json': '{ "name": "reads", "version": "2.0.0", "license": "ISC", "main": "index.js" }\n', 'node_modules/reads/LICENSE': 'ISC text of reads\n',
  'node_modules/reads/index.js': "exports.own = require('fs').readFileSync(__dirname + '/a.txt', 'utf8');\n", 'node_modules/reads/a.txt': 'a of reads',
  'node_modules/reads/two.js': "const { join } = require('path');\nconst { readFileSync } = require('fs');\nexports.own = readFileSync(join(__dirname, 'deep', 'a.txt'), 'utf8');\n", 'node_modules/reads/deep/a.txt': 'deep a of reads',
  'node_modules/reads/plain.js': "module.exports = 'plain';\n",
  'node_modules/reads/help.mjs': "import { readFileSync } from 'fs';\nexport const help = () => readFileSync(new URL('help.txt', import.meta.url), 'utf8');\n", 'node_modules/reads/help.txt': 'help text',
  'node_modules/outside/package.json': '{ "name": "outside", "version": "1.0.0" }\n', 'node_modules/outside/index.js': "module.exports = 'outside';\n",
};
const inside = (dir) => fs.readdirSync(dir, { recursive: true, withFileTypes: true }).filter((one) => one.isFile()).map((one) => path.relative(dir, path.join(one.parentPath, one.name)).replaceAll('\\', '/')).sort();

/** Writes what came back to a folder that has nothing else, and starts it there. */
function started({ code, map, assets }, dir, { name = 'index.js', packages = [], args = [] } = {}) {
  const out = fs.mkdtempSync(path.join(path.dirname(dir), 'built-'));
  for (const one of packages) fs.cpSync(path.join(dir, 'node_modules', one), path.join(out, 'node_modules', one), { recursive: true });
  for (const [file, { source, permissions }] of Object.entries(assets)) {
    fs.mkdirSync(path.dirname(path.join(out, file)), { recursive: true });
    fs.writeFileSync(path.join(out, file), source, { mode: permissions });
  }
  fs.writeFileSync(path.join(out, name), code);
  const { stdout, stderr } = spawnSync(process.execPath, [path.join(out, name), ...args], { cwd: path.dirname(dir), encoding: 'utf8' });
  return [stdout, stderr.split('\n').filter((line) => /^\w*Error/.test(line)), typeof map];
}
const named = ({ assets }) => Object.keys(assets).filter((name) => !/^\d+\.index\.m?js$/.test(name)).sort();
const quiet = { cache: false, quiet: true };

const programs = {
  'files that are read by their place': async (ncc, dir) => {
    const made = await ncc(path.join(dir, 'place.js'), quiet);
    return [started(made, dir), Object.keys(made.assets).length, Object.values(made.assets).every(({ source, permissions }) => source.length > 0 && typeof permissions === 'number')];
  },
  'a name that is only known later': async (ncc, dir) => {
    const made = await ncc(path.join(dir, 'later.js'), quiet);
    return [started(made, dir), named(made)];
  },
  'ES modules': async (ncc, dir) => {
    const [one, two] = [await ncc(path.join(dir, 'address.mjs'), quiet), await ncc(path.join(dir, 'module/index.js'), quiet)];
    return [started(one, dir, { name: 'index.mjs' }), named(one), /\bexport\b/.test(one.code), started(two, dir), named(two)];
  },
  'the program itself, and what is not there': async (ncc, dir) => {
    const say = async (file) => { const made = await ncc(path.join(dir, file), quiet); return [started(made, dir, { args: ['x'] }), made.code.startsWith('#!')]; };
    return [await say('main.js'), await say('absent.js'), await say('bang.js')];
  },
  'TypeScript': async (ncc, dir) => [started(await ncc(path.join(dir, 'typed.ts'), { ...quiet, transpileOnly: true }), dir)],
  'maps': async (ncc, dir) => {
    const [one, two] = [await ncc(path.join(dir, 'fails.js'), { ...quiet, sourceMap: true }), await ncc(path.join(dir, 'fails.js'), { ...quiet, sourceMap: true, minify: true, sourceMapRegister: false })];
    return [started(one, dir), named(one), named(two), JSON.parse(one.map).sources.some((name) => path.posix.normalize(name) === '../fails.js'), two.code.includes('\n    throw'), started(two, dir)[2]];
  },
  'what stays outside, and licenses': async (ncc, dir) => {
    const one = await ncc(path.join(dir, 'uses.js'), { ...quiet, externals: ['outside'], license: 'licenses.txt' });
    const two = await ncc(path.join(dir, 'uses.js'), { ...quiet, externals: { '/^out(.*)$/': 'reads/plain' } });
    return [started(one, dir, { packages: ['outside'] }), String(one.assets['licenses.txt'].source).trim(), started(two, dir, { packages: ['reads'] })];
  },
  'kept code of V8': async (ncc, dir) => {
    const made = await ncc(path.join(dir, 'main.js'), { ...quiet, v8cache: true });
    return [named(made), started({ ...made, code: made.code }, dir)[1]];
  },
  'errors': async (ncc, dir) => {
    fs.writeFileSync(path.join(dir, 'wrong.js'), 'let a = ;\n');
    const say = (file) => (async () => ncc(path.join(dir, file), quiet))().then(() => 'went well', (error) => (/Unexpected|Cannot find module/.exec(error.message) ?? [error.message])[0]);
    return [await say('wrong.js'), await say('no-file.js')];
  },
  'watching': async (ncc, dir) => {
    const said = [];
    const watcher = ncc(path.join(dir, 'bang.js'), { ...quiet, watch: true });
    const made = [];
    let tell;
    watcher.handler((answer) => { made.push(answer); tell?.(); });
    const next = async () => { while (made.length === 0) await new Promise((resolve) => { tell = resolve; }); return made.shift(); };
    watcher.rebuild(() => said.push('again'));
    said.push(started(await next(), dir)[0]);
    await new Promise((resolve) => { setTimeout(resolve, 300); });
    fs.writeFileSync(path.join(dir, 'bang.js'), 'console.log("changed");\n');
    // (ncc may build once more before it sees the change.)
    let now;
    do now = started(await next(), dir)[0]; while (now !== 'changed\n');
    said.push(now);
    watcher.close();
    return [said.filter((one) => one !== 'again'), said.includes('again')];
  },
};
const ofCommand = async ([program, ...rest], dir) => {
  const run = (...args) => {
    const { status, stdout, stderr } = spawnSync(program, [...rest, ...args], { cwd: dir, encoding: 'utf8' });
    if (status !== 0) throw new Error(`${status}: ${stdout}${stderr}`);
    return stdout;
  };
  run('build', 'place.js', '-o', 'out', '-m', '-q', '--no-cache', '--license', 'licenses.txt');
  const { stdout } = spawnSync(process.execPath, [path.join(dir, 'out/index.js')], { cwd: path.dirname(dir), encoding: 'utf8' });
  return [inside(path.join(dir, 'out')).length, stdout, run('run', 'bang.js', '-q').split('\n').includes('own')];
};

export const nccCases = Object.fromEntries(Object.entries({ ...programs, 'the command': null }).map(([title, program]) => [title, {
  files, node: true,
  use: async ({ own, command }, dir) => {
    const place = fs.realpathSync.native(dir);
    // (ncc takes files along that are below the folder it is called in.)
    const before = process.cwd();
    process.chdir(place);
    try { return (await (program ? program((...args) => own.ncc(...args), place) : ofCommand(command, place))).map((one) => JSON.stringify(one)).join('\n'); } finally { process.chdir(before); }
  },
}]));
