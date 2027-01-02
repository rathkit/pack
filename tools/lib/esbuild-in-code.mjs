// Programs that use esbuild's functions, for tools/run-in-code.mjs: each is run with `esbuild` itself and with one whose functions are `rkp(…)`, and has to
// say the same. What they say is what the files do and what the result has in it: the text of the files is each tool's own.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';

const files = {
  'src/a.js': "import { s } from './s.js';\nimport './a.css';\nconsole.log(s, process.env.NODE_ENV);\nimport('./lazy.js').then((m) => console.log(m.default));\n",
  'src/s.js': "/*! a license */\nexport const s = 'é' + 1;\nexport const unused = 2;\n",
  'src/lazy.js': "import { s } from './s.js';\nexport default 'lazy ' + s;\n",
  'src/a.css': 'a { color: red }\n',
  'src/types.ts': 'enum E { A = 3 }\nexport const t: number = E.A;\nconsole.log(t);\n',
  'src/pages/home.jsx': "const h = (...all) => all.join();\nconsole.log(<b id=\"x\">text</b>);\n",
  'src/two.js': "import fs from 'fs';\nimport { s } from './s.js';\nexport const own = [typeof fs.readFileSync, s].join();\n",
  'src/bad.js': 'let x = ;\n',
  'src/missing.js': "import './nothing.js';\nimport 'no-package';\n",
};
/** What Node prints when it runs a text, or a file of the folder. */
const run = (text, more = []) => {
  const { stdout, stderr } = spawnSync(process.execPath, [...more, '-'], { input: text, encoding: 'utf8' });
  return stdout.trim().split('\n').join(' | ') + stderr.split('\n').filter((line) => /Error/.test(line)).join();
};
const start = (dir, file) => spawnSync(process.execPath, [file], { cwd: dir, encoding: 'utf8' }).stdout.trim().split('\n').join(' | ');
const quiet = { logLevel: 'silent' };
const short = (message) => [message.text, message.pluginName, message.location && [message.location.file, message.location.line, message.location.column, message.location.length, message.location.lineText], message.notes.length];
const caught = (call) => Promise.resolve().then(call).then(() => 'went well', (error) => [error.message, error.errors?.map(short), error.warnings?.map(short)]);
const until = async (true_) => { for (const end = Date.now() + 8000; Date.now() < end; await new Promise((done) => setTimeout(done, 15))) if (true_()) return true; return false; };

const programs = {
  'files in memory': async (e, dir) => {
    const { outputFiles, metafile, errors, warnings } = await e.build({ entryPoints: ['src/a.js'], bundle: true, outdir: 'out', write: false, sourcemap: true, metafile: true, absWorkingDir: dir, ...quiet });
    const js = outputFiles.find((file) => file.path.endsWith('.js'));
    return [outputFiles.map((file) => [path.relative(dir, file.path), typeof file.hash, file.contents instanceof Uint8Array]), run(js.text), /\/\/# sourceMappingURL=a\.js\.map\n$/.test(js.text), Object.keys(metafile.inputs).sort(), Object.keys(metafile.outputs).sort(), metafile.outputs['out/a.js'].entryPoint, metafile.outputs['out/a.js'].cssBundle, errors, warnings, fs.existsSync(path.join(dir, 'out'))];
  },
  'files on the disk': async (e, dir) => {
    const result = await e.build({ entryPoints: ['src/types.ts', 'src/pages/home.jsx'], jsxFactory: 'h', bundle: true, outdir: 'out', platform: 'node', absWorkingDir: dir, ...quiet });
    return [Object.keys(result).sort(), result.outputFiles, fs.readdirSync(path.join(dir, 'out'), { recursive: true }).map((file) => file.replaceAll('\\', '/')).sort(), start(dir, 'out/types.js'), start(dir, 'out/pages/home.js')];
  },
  'parts that are shared': async (e, dir) => {
    fs.writeFileSync(path.join(dir, 'src/b.js'), "import { s } from './s.js';\nconsole.log('b', s);\nimport('./lazy.js').then((m) => console.log(m.default));\n");
    const { outputs } = (await e.build({ entryPoints: { first: 'src/two.js', 'deep/second': 'src/b.js' }, bundle: true, splitting: true, format: 'esm', platform: 'node', outdir: 'out', outExtension: { '.js': '.mjs' }, chunkNames: 'parts/[name]-[hash]', metafile: true, minify: true, absWorkingDir: dir, ...quiet })).metafile;
    return [Object.keys(outputs).map((name) => name.replace(/-[0-9A-Z]{8}\./, '-HASH.')).filter((name) => !name.includes('chunk')).sort(), start(dir, 'out/deep/second.mjs'), (await import(path.join(dir, 'out/first.mjs'))).own];
  },
  'without bundling': async (e, dir) => {
    const { outputFiles } = await e.build({ entryPoints: ['src/a.js', 'src/types.ts'], outdir: 'out', write: false, absWorkingDir: dir, ...quiet });
    return [outputFiles.map((file) => path.basename(file.path)), outputFiles.map((file) => [.../(?:from |import\(|import )["'](.*?)["']/g[Symbol.matchAll](file.text)].map(([, name]) => name)), run(outputFiles[1].text, ['--input-type=module'])];
  },
  'a text in place of a file': async (e, dir) => {
    const one = (stdin, more) => e.build({ bundle: true, write: false, absWorkingDir: dir, ...quiet, ...more, stdin });
    const named = await one({ contents: "import { s } from './s'; let n: number = 1; console.log(s, n)", resolveDir: path.join(dir, 'src'), sourcefile: 'mine.ts', loader: 'ts' }, { sourcemap: 'external', outfile: 'o.js' });
    const data = await one({ contents: '{ "a": [1] }', loader: 'json' }, { format: 'cjs' });
    return [named.outputFiles.map((file) => [path.relative(dir, file.path), file.path.endsWith('.map') && JSON.parse(file.text).sources.sort()]), run(named.outputFiles.at(-1).text), data.outputFiles[0].path, run(`${data.outputFiles[0].text}\nconsole.log(JSON.stringify(module.exports))`)];
  },
  'errors': async (e, dir) => {
    const build = (options) => caught(() => e.build({ absWorkingDir: dir, bundle: true, write: false, ...quiet, ...options }));
    return [await build({ entryPoints: ['src/bad.js'] }), await build({ entryPoints: ['src/missing.js'] }), await build({ entryPoints: ['src/none.js'] }), await build({ entryPoints: ['src/a.js', 'src/s.js'] }), await build({ entryPoints: ['src/a.js'], splitting: true, outdir: 'o' }), (await build({ entryPoint: ['src/a.js'] }))[1][0][0], await build({ entryPoints: ['src/a.js'] }).then(([said]) => said.split(': ').at(-1))];
  },
  'two at once, one of them wrong': async (e, dir) => {
    const [good, bad] = await Promise.allSettled(['src/types.ts', 'src/bad.js'].map((file) => e.build({ entryPoints: [file], bundle: true, write: false, absWorkingDir: dir, ...quiet })));
    return [good.status, run(good.value.outputFiles[0].text), good.value.errors, bad.status, bad.reason.errors.length];
  },
  'names and values': async (e, dir) => {
    const one = async (contents, options) => { const { outputFiles } = await e.build({ stdin: { contents, resolveDir: path.join(dir, 'src') }, bundle: true, write: false, absWorkingDir: dir, ...quiet, ...options }); return run(outputFiles[0].text); };
    const env = 'console.log(process.env.NODE_ENV)';
    return [await one(env), await one(env, { minify: true }), await one(env, { define: { 'process.env.NODE_ENV': '"mine"' } }), await one('console.log(typeof A, B.c)', { define: { A: '1', 'B.c': '"d"' } }), await one('export const a = 1', { globalName: 'G.H', footer: { js: 'console.log(Object.keys(G.H), G.H.a)' } }), await one('import t from "./a.css"; console.log(t)', { loader: { '.css': 'text' } }), await one('import x from "dep"; console.log(x)', { alias: { dep: './src/lazy.js' } }), await one('console.log("gone"); process.stdout.write("left")', { drop: ['console'] })];
  },
  'plugins': async (e, dir) => {
    const said = [];
    const plugin = {
      name: 'own',
      setup(build) {
        said.push(build.initialOptions.entryPoints, typeof build.esbuild.transform);
        build.onStart(() => void said.push('start'));
        build.onResolve({ filter: /^own:/ }, (args) => ({ path: args.path, namespace: 'own', pluginData: 7 }));
        build.onLoad({ filter: /.*/, namespace: 'own' }, (args) => (args.path === 'own:wrong' ? { errors: [{ text: 'no such thing', location: { file: 'x.own', line: 3, column: 2 } }] } : { contents: `export default ${JSON.stringify([args.path, args.pluginData])}`, loader: 'js', warnings: [{ text: 'careful' }] }));
        build.onEnd((result) => void said.push('end', result.errors.length, result.warnings.map(({ text, pluginName }) => [text, pluginName]), Object.keys(result.metafile?.outputs ?? {})));
      },
    };
    fs.writeFileSync(path.join(dir, 'src/p.js'), "import x from 'own:thing';\nconsole.log(x.join());\n");
    fs.writeFileSync(path.join(dir, 'src/w.js'), "import 'own:wrong';\n");
    const options = { bundle: true, outfile: 'out/p.js', metafile: true, plugins: [plugin], absWorkingDir: dir, ...quiet };
    await e.build({ ...options, entryPoints: ['src/p.js'] });
    return [said.splice(0), start(dir, 'out/p.js'), (await caught(() => e.build({ ...options, entryPoints: ['src/w.js'] })))[1].map((one) => one.slice(0, 3)), said];
  },
  'a context': async (e, dir) => {
    const said = [];
    const source = path.join(dir, 'src/v.js');
    const out = path.join(dir, 'out/v.js');
    const has = (word) => fs.existsSync(out) && fs.readFileSync(out, 'utf8').includes(word);
    fs.writeFileSync(source, 'console.log("one")');
    const context = await e.context({ entryPoints: ['src/v.js'], bundle: true, outfile: 'out/v.js', absWorkingDir: dir, ...quiet, plugins: [{ name: 'own', setup: (build) => build.onDispose(() => void said.push('disposed')) }] });
    await context.rebuild();
    said.push(has('one'));
    fs.writeFileSync(source, 'console.log("two")');
    await Promise.all([context.rebuild(), context.rebuild()]);
    said.push(has('two'));
    fs.writeFileSync(source, 'let ;;; =');
    said.push(...(await caught(() => context.rebuild()))[1].map(([, , place]) => place[1]));
    fs.writeFileSync(source, 'console.log("three")');
    await context.watch();
    said.push(await until(() => has('three')));
    fs.writeFileSync(source, 'console.log("and four")');
    said.push(await until(() => has('and four')));
    await context.dispose();
    await new Promise((done) => setTimeout(done, 10));
    return said;
  },
  'a server': async (e, dir) => {
    fs.writeFileSync(path.join(dir, 'www.html'), '');
    fs.mkdirSync(path.join(dir, 'www/sub'), { recursive: true });
    fs.writeFileSync(path.join(dir, 'www/index.html'), '<p>a page');
    const asked = [];
    const context = await e.context({ entryPoints: ['src/types.ts'], bundle: true, outdir: 'www/js', absWorkingDir: dir, ...quiet });
    const { port, hosts } = await context.serve({ servedir: path.join(dir, 'www'), host: '127.0.0.1', onRequest: ({ method, path: name, status }) => void asked.push([method, name, status]) });
    // (Each request has a connection of its own. `fetch` keeps them for the next request to the same port, and esbuild's server had it just before.)
    const get = (name) => new Promise((done, failed) => http.get({ host: '127.0.0.1', port, path: name, agent: false }, async (response) => {
      let text = '';
      for await (const part of response.setEncoding('utf8')) text += part;
      done([name, response.statusCode, response.headers['content-type'], name.endsWith('.js') ? run(text) : text.slice(0, 9)]);
    }).on('error', (error) => failed(new Error(`${name} on port ${port}: ${error.message}`, { cause: error }))));
    const said = [hosts, await get('/'), await get('/js/types.js'), await get('/none')];
    fs.writeFileSync(path.join(dir, 'src/types.ts'), 'console.log("changed" as string)');
    // (A build that is not a quarter of a second old is served again.)
    await new Promise((done) => setTimeout(done, 400));
    said.push(await get('/js/types.js'), asked, fs.existsSync(path.join(dir, 'www/js')));
    await context.dispose();
    return said;
  },
  'a text compiled by itself': async (e) => {
    const code = async (text, options) => (await e.transform(text, options)).code;
    const mapped = await e.transform('let a: number = 1', { loader: 'ts', sourcemap: true, sourcefile: 'a.ts' });
    return [
      run(await code('enum E { A = 2 }; let x: number = E.A; console.log(x)', { loader: 'ts' })), run(await code('let React = { createElement: (...a) => a.join() }; console.log(<b>{1}</b>)', { loader: 'jsx' })), (await code('import { a } from "./a"; export { a }')).match(/"\.\/a"/g).length,
      run(`${await code('export const a = 1', { format: 'cjs' })}\nconsole.log(module.exports.a, module.exports.__esModule)`), run(`${await code('export default 5', { format: 'iife', globalName: 'G' })}\nconsole.log(G.default)`),
      /^globalName=function\((\w)\)\{return \1\+1\}/.test(await code('globalName = function longName(argument) { return argument + 1 }', { minify: true })), /longName/.test(await code('function longName(argument) { return argument }', { minify: true })), run(`${await code('{ "a": 1 }', { loader: 'json' })}\nconsole.log(module.exports.a)`),
      Object.keys(mapped).sort(), JSON.parse(mapped.map).sources, /sourceMappingURL/.test(mapped.code), (await e.transform('x', { sourcemap: 'inline' })).map, await caught(() => e.transform('let x = ;', { sourcefile: 'f.js' })), (await code('x(process.env.NODE_ENV)')).trim(), (await code('a { b: c }', { loader: 'css', minify: true })).trim(), run(await code('console.log(globalThis.x ?? 3)', { target: 'es2019' })), /\?\?/.test(await code('x = a ?? 3', { target: 'es2019' })),
    ];
  },
  'text that is safe in any file': async (e) => {
    const text = 'let é = "ü😀</script>"; console.log(é, `ö${é}</script>`, String.raw`é`.length, /[ß]/.test("ß"))';
    const of = async (options) => { const { code } = await e.transform(text, options); return [run(code), /^[\x00-\x7f]*$/.test(code.replace('String.raw`é`', '').replace('/[ß]/', '')), code.includes('</script')]; };
    return [await of({}), await of({ minify: true }), await of({ charset: 'utf8' }), await of({ platform: 'node' }), await of({ supported: { 'inline-script': false } })];
  },
  'messages and the table of a build': async (e, dir) => {
    const list = [{ text: 'with a place', location: { file: 'a.js', line: 12, column: 4, length: 3, lineText: 'let xyz = 1', suggestion: 'foo' }, notes: [{ text: 'a note' }, { text: 'another', location: { file: 'b.js', line: 1, column: 0, length: 1, lineText: 'b' } }] }, { text: 'without', pluginName: 'own' }];
    const metafile = { inputs: { 'src/a.js': { bytes: 10, imports: [{ path: 'src/long-name.js', kind: 'import-statement' }] }, 'src/long-name.js': { bytes: 2000, imports: [] } }, outputs: { 'out/a.js': { bytes: 1500, entryPoint: 'src/a.js', imports: [], exports: [], inputs: { 'src/a.js': { bytesInOutput: 9 }, 'src/long-name.js': { bytesInOutput: 1400 } } } } };
    return [await e.formatMessages(list, { kind: 'error' }), await e.formatMessages(list, { kind: 'warning', color: true }), e.formatMessagesSync(list, { kind: 'warning' }), await e.analyzeMetafile(metafile), await e.analyzeMetafile(JSON.stringify(metafile), { verbose: true }), e.analyzeMetafileSync(metafile, { color: true })];
  },
  'without waiting': async (e, dir) => {
    const { outputFiles } = e.buildSync({ entryPoints: ['src/types.ts'], bundle: true, write: false, absWorkingDir: dir, ...quiet });
    return [run(outputFiles[0].text), run(e.transformSync('let x: 1 = 1; console.log(x)', { loader: 'ts' }).code), await caught(() => e.transformSync('let x = ;')), await caught(() => e.buildSync({ entryPoints: ['src/bad.js'], absWorkingDir: dir, ...quiet }))];
  },
};

export const esbuildCases = Object.fromEntries(Object.entries(programs).map(([title, program]) => [title, { files, use: async ({ own }, dir) => (await program(own, fs.realpathSync(dir))).map((one) => JSON.stringify(one)).join('\n').replaceAll(fs.realpathSync(dir), 'DIR') }]));
