// Programs that use the functions of tools that take a text and give one back (Terser's `minify` and its like), for tools/run-in-code.mjs: each is run with
// the tool itself and with `rkp.NAME(tool, …)`, and has to say the same: what the code does, which names and comments are left, where a map leads to.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

/** What Node prints when it runs a text. */
const run = (text, more = []) => {
  const { stdout, stderr } = spawnSync(process.execPath, [...more, '-'], { input: text, encoding: 'utf8' });
  return stdout.trim().split('\n').join(' | ') + stderr.split('\n').filter((line) => /Error/.test(line)).join();
};
const names = (code, words) => words.filter((word) => new RegExp(`(?<![\\w$])${word.replace(/[\\^$.*+?()[\]{}|]/g, '\\$&')}(?![\\w$])`).test(code));
const comments = (code) => code.match(/\/\*[^]*?\*\/|\/\/ @.*/g) ?? [];
const caught = (call) => Promise.resolve().then(call).then((value) => value?.error ?? 'went well', (error) => error).then((error) => [error.name, error.filename, error.line, error.col, error.pos, /supported option/.test(error.message) && error.message]);
/** Where the map of `code` says that `word` comes from. */
function origin(code, map, word) {
  const { sources, mappings } = typeof map === 'string' ? JSON.parse(map) : map;
  const before = code.slice(0, code.indexOf(word)).split('\n');
  const all = [0, 0, 0, 0];
  let best;
  mappings.split(';').forEach((line, row) => {
    all[0] = 0;
    for (const text of line.split(',').filter(Boolean)) {
      const numbers = [];
      for (let value = 0, shift = 0, i = 0; i < text.length; i++) {
        const digit = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/'.indexOf(text[i]);
        value += (digit & 31) << shift;
        if (digit & 32) shift += 5;
        else { numbers.push(value & 1 ? -(value >> 1) : value >> 1); value = shift = 0; }
      }
      numbers.slice(0, 4).forEach((n, at) => (all[at] += n));
      if (row === before.length - 1 && all[0] <= before.at(-1).length) best = [sources[all[1]], all[2] + 1, all[3]];
    }
  });
  return best;
}

const script = `var api = function (firstName, secondName) { return [firstName, secondName, "</script>", "é"].join(); };
function helper(argument) { debugger; return argument && argument.deep; }
function unusedFunction() {}
console.log(api(helper({ deep: 1 }), 2), typeof unusedFunction);
`;
const module = `import fs from "fs"; const inner = typeof fs.readFileSync; function helper(argument) { return argument + inner; } export default helper; export const named = helper("x"); console.log(named);`;
const all = ['api', 'helper', 'unusedFunction', 'firstName', 'secondName', 'argument', 'debugger'];
const marked = '/*! first */\n/* plain */\nconsole.log(1);\n/** @license MIT */\nconsole.log(/* in */ 2);\n// @preserve line\nconsole.log(3); /* keep-me */\n';

/** What Terser and UglifyJS do alike. `give` makes one answer of either. */
const squeezing = (give, terser) => ({
  'the names that change': async (t) => {
    const of = async (options, text = script) => { const { code } = await give(t, text, options); return [run(code), names(code, all)]; };
    return [
      await of(), await of({ toplevel: true }), await of({ mangle: false }), await of({ compress: false }), await of({ mangle: { reserved: ['firstName'] } }), await of({ mangle: { toplevel: true, reserved: ['api'] }, compress: { unused: false } }).then(([ran, left]) => [ran, left.includes('api')]),
      await of({ nameCache: {} }), await of({}, 'function f(longName) { return eval("longName") } console.log(f(1))'), await of({}, 'class LongName {} console.log(function () { class Inner {} return [LongName.name, new Inner() instanceof Inner] }())'),
      await of({ keep_fnames: true }, 'console.log(function () { function inner() {} return inner.name }())'),
    ];
  },
  'a module': async (t) => {
    const { code } = await give(t, module, { module: true });
    return [run(code, ['--input-type=module']), names(code, ['inner', 'helper', 'argument', 'named'])];
  },
  'what is taken out': async (t) => {
    const of = async (text, options) => run((await give(t, text, options)).code);
    return [
      await of('console.log(1); console.error(2); process.stdout.write("x")', { compress: { drop_console: true } }),
      await of('var n = 0; function pure() { n++; } pure(); console.log(n)', { compress: { pure_funcs: ['pure'] } }),
      await of('if (DEBUG) console.log("debug"); console.log(DEFS.a, VALUE)', { compress: { global_defs: { DEBUG: false, DEFS: { a: [1] }, '@VALUE': '1 + 2' } } }),
      names((await give(t, script, { compress: { drop_debugger: false } })).code, ['debugger']), names((await give(t, script, { compress: false })).code, ['debugger']),
    ];
  },
  'comments': async (t) => {
    const of = async (comments_) => comments((await give(t, marked, { [terser ? 'format' : 'output']: { comments: comments_ } })).code).sort();
    return [await of(undefined), await of('some'), await of(false), await of(/keep/), await of((node, comment) => comment.value.includes('plain') || comment.type === 'comment2' && comment.value.startsWith('!')), (await give(t, marked, { output: { comments: 'some' } })).code.startsWith('/*! first */')];
  },
  'the text around and inside': async (t) => {
    const code = async (text, options) => (await give(t, text, options)).code;
    const ascii = await code('console.log("é😀", `ü`, /ß/.test("ß"))', { output: { ascii_only: true } });
    return [
      (await code(script, { output: { preamble: '/* mine */' } })).startsWith('/* mine */\n'), run(ascii), /^[\x00-\x7f]*$/.test(ascii), /<\/script/.test(await code(script)), /<\/script/.test(await code(script, { output: { inline_script: false } })),
      /é/.test(await code(script)), run(await code('console.log(typeof inside, $); var inside = 1;', { enclose: '$:"given"' })), run(`${await code('exports.a = 1', { wrap: 'Lib' })};console.log(Lib.a)`),
      run(`console.log(${await code('{ a: [1, 2].map(function (n) { return n + 1 }) }', { compress: false, mangle: false, parse: { expression: true } })})`), (await code('#!/usr/bin/env node\nconsole.log(1)')).startsWith('#!/usr/bin/env node\n'), (await code(script, { output: { beautify: true } })).split('\n').length > 3,
      await code(''), run(await code('with ({ a: 1 }) console.log(a)', terser ? {} : { module: false })),
    ];
  },
  'no syntax that is newer': async (t) => {
    const { code } = await give(t, 'function f(a) { return a == null ? undefined : a.b } function g(a, b) { a.x = a.x || b; return function (c) { return "a\\nb" + c } } console.log(f(null), f({ b: 1 }), g({}, 2)(3))', {});
    return [run(code), /=>|\?\.|\?\?|\|\|=|`/.test(code)];
  },
  'several files': async (t) => {
    const files = { 'a.js': 'var fromA = function (longName) { return longName + 1 };\n', 'sub/b.js': '\nconsole.log(fromA(1));\nthrown();\nfunction thrown() {}' };
    const { code, map } = await give(t, files, { sourceMap: { includeSources: true, filename: 'out.js', root: 'src/' } });
    const { file, sourceRoot, sources, sourcesContent, version } = JSON.parse(map);
    return [run(code), version, file, sourceRoot, sources, sourcesContent, origin(code, map, 'console'), origin(code, map, 'return'), await caught(() => give(t, { ...files, 'c.js': 'let x;\nlet y = ;' }, {}))];
  },
  'maps': async (t) => {
    const first = await give(t, '\n\nvar before = function (x) {\n  return x.property;\n};', { sourceMap: true });
    const second = await give(t, first.code, { sourceMap: { content: first.map, url: 'x.js.map' }, output: { preamble: '/* a\nb */' } });
    const inline = await give(t, '/*! note */\nlet value = 1;\nconsole.log(value);', { sourceMap: { url: 'inline' }, output: { comments: 'some' } });
    const again = await give(t, inline.code, { sourceMap: { content: 'inline' } });
    return [
      JSON.parse(first.map).sources, 'sourcesContent' in JSON.parse(first.map), origin(first.code, first.map, 'property'), origin(second.code, second.map, 'property'), second.code.endsWith('\n//# sourceMappingURL=x.js.map'), origin(inline.code, inline.map, 'console'),
      /\n\/\/# sourceMappingURL=data:application\/json;charset=utf-8;base64,[\w+/=]+$/.test(inline.code), origin(again.code, again.map, 'console'), (await give(t, 'a()', {})).map, ...(terser ? [typeof (await give(t, 'a()', { sourceMap: { asObject: true } })).map, Array.isArray(first.decoded_map.mappings[0][0])] : []),
    ];
  },
  'errors': async (t) => [await caught(() => give(t, 'var a = 1;\nvar b = ;', {})), await caught(() => give(t, 'a()', { nothing: 1 })), await caught(() => give(t, 'a()', { compress: { nothing: 1 } })), await caught(() => give(t, 'a()', { mangle: { nothing: 1 } }))],
});

const programs = {
  terser: {
    ...squeezing((t, text, options) => t.minify(text, options), true),
    'without waiting': async (t) => [run(t.minify_sync(script, {}).code), names(t.minify_sync(script).code, all), await caught(() => t.minify_sync('var ;'))],
  },
  'uglify-js': squeezing((t, text, options) => t.minify(text, options), false),
};

programs.swc = {
  'minify: the names that change': async (t) => {
    const of = async (options, text = script) => { const { code, diagnostics } = await t.minify(text, options); return [run(code), names(code, ['api', 'firstName', 'secondName', 'argument', 'debugger']), diagnostics]; };
    return [await of(), await of({ toplevel: true }), await of({ mangle: false }), await of({ compress: false }), await of({ mangle: { reserved: ['firstName'] } }), await of({ compress: { drop_console: true } }), run((await t.minify(module, { module: true })).code, ['--input-type=module']), run(t.minifySync(script).code)];
  },
  'minify: comments, text and maps': async (t) => {
    const code = async (options, text = marked) => (await t.minify(text, options)).code;
    const mapped = await t.minify({ 'a.js': '\n\nvar before = function (x) {\n  return x.property;\n};' }, { sourceMap: true });
    const { version, sources, sourcesContent } = JSON.parse(mapped.map);
    return [
      comments(await code()), comments(await code({ format: { comments: 'some' } })).sort(), comments(await code({ format: { comments: 'all' } })).length, /<\/script|é/.test(await code({}, script)), /é/.test(await code({ ecma: 2020 }, script)), (await code({ format: { preamble: '/* mine */' } })).startsWith('/* mine */'),
      Object.keys(mapped).sort(), version, sources, sourcesContent, origin(mapped.code, mapped.map, 'property'),
    ];
  },
  'minify: errors': async (t) => [await t.minify('let a = 1;\nlet b = ;').then(() => 0, (error) => [error.name, error.code, / 2 \| let b = ;\n {3}: {9}\^/.test(error.message)])],
};
/** What CommonJS code gives to others, run with these modules to require. */
const given = (code, modules = {}) => run(`const given = ${JSON.stringify(modules)}; const module = { exports: {} }; (function (module, exports, require) { ${code}\n})(module, module.exports, (name) => given[name] ?? require(name)); Promise.resolve(module.exports.default).then(() => { const { ...all } = module.exports; console.log(module.exports.__esModule, Object.keys(all).sort().map((key) => [key, typeof all[key] === 'function' ? all[key].name : all[key]])); });`);
const typed = `import a, { b, type T } from 'x';\nimport unused from 'unused';\nexport enum E { A = 2, B }\nexport const sum: number = a + b + E.B;\nexport class K { static p: number = 1; #q = 3; get q() { return this.#q; } }\nconst fallback = (o?: { v?: T }) => o?.v ?? 'none';\nexport const list = [fallback(), fallback({ v: 1 } as any), new K().q, K.p, 2 ** 3, { ...{ z: 1 } }].map((v) => JSON.stringify(v)).join();\nexport default async function named() {}\n`;
const React = 'const React = { createElement: (...all) => JSON.stringify(all), Fragment: "F" };';
Object.assign(programs.swc, {
  'transform: TypeScript to each module kind': async (t) => {
    const of = async (type, target) => (await t.transform(typed, { filename: 'my-file.ts', jsc: { parser: { syntax: 'typescript' }, target }, module: { type } })).code;
    const x = { x: { __esModule: true, default: 1, b: 2 } };
    const umd = await of('umd', 'es2022');
    return [
      given(await of('commonjs'), x), given(await of('commonjs', 'es2022'), x), given(umd, x), run(`globalThis.x = { __esModule: true, default: 1, b: 2 };\n(function (module, exports, require) { ${umd}\n}).call(globalThis); console.log(myFile.sum, myFile.list)`),
      run(`${await of('amd', 'es2022')}\nfunction define(names, make) { const all = { exports: {}, x: { __esModule: true, default: 1, b: 2 } }; make(...names.map((name) => all[name])); console.log(all.exports.sum) }`),
      /=>|\bconst\b|\?\./.test((await of('es6')).replace(/"[^"\n]*"/g, '')), /class K/.test(await of('es6', 'es2022')), /unused/.test(await of('es6', 'es2022')), /from ["']x["']/.test(await of('es6', 'es2022')),
    ];
  },
  'transform: JSX, decorators and values': async (t) => {
    const code = async (text, options) => (await t.transform(text, options)).code;
    const jsx = { parser: { syntax: 'ecmascript', jsx: true }, target: 'es2022' };
    const decorated = '(globalThis.Reflect ??= {}).metadata = (key, value) => () => key === "design:type" && value === Function || console.log(key, [].concat(value).map((one) => one?.name));\nconst d = (t, k) => console.log(typeof t, k); class B {} @d class A { @d x: string = "1"; constructor(b: B) {} @d m(n: number): void {} } console.log(new A().x)';
    return [
      run(React + await code('console.log(<b x="1">{2}<i/></b>, <>a</>)', { jsc: jsx })), run(`const h = (...all) => all.join(), F = 'f';${await code('console.log(<b>{2}</b>, <>a</>)', { jsc: { ...jsx, transform: { react: { pragma: 'h', pragmaFrag: 'F' } } } })}`),
      /from ["']preact\/jsx-runtime["']/.test(await code('a = <b/>', { jsc: { ...jsx, transform: { react: { runtime: 'automatic', importSource: 'preact' } } } })), /<b/.test(await code('a = <b/>', { jsc: { ...jsx, transform: { react: { runtime: 'preserve' } } } })),
      run(await code(decorated, { jsc: { parser: { syntax: 'typescript', decorators: true }, target: 'es2022', transform: { legacyDecorator: true, decoratorMetadata: true } } })),
      run(await code('console.log(FOO, process.env.MODE)', { jsc: { target: 'es2022', transform: { optimizer: { globals: { vars: { FOO: '1 + 1' }, envs: { MODE: '"test"' } } } } } })),
      /\?\./.test(await code('a?.b', { env: { targets: 'chrome 60' } })), /\?\./.test(await code('a?.b', { env: { targets: { chrome: '100' } } })),
    ];
  },
  'transform: shorter, with maps and a file': async (t, dir) => {
    fs.writeFileSync(path.join(dir, '.swcrc'), '{ // a comment\n "jsc": { "parser": { "syntax": "typescript" }, "target": "es2022", }, "module": { "type": "commonjs" } }');
    fs.writeFileSync(path.join(dir, 'a.ts'), 'export const a: number = 1;\nexport const b = a?.toFixed();\n');
    const file = path.join(dir, 'a.ts');
    const short = await t.transform('/* gone */ function f(longName) { return longName + 1 } console.log(f(1)) // gone', { minify: true, jsc: { target: 'es2022', minify: { mangle: true } } });
    const mapped = await t.transform('let first = 1;\nlet second: number = first;', { filename: 'dir/a.ts', jsc: { parser: { syntax: 'typescript' }, target: 'es2022' }, sourceMaps: true });
    const inline = (await t.transform('a', { jsc: { target: 'es2022' }, sourceMaps: 'inline' })).code;
    return [
      run(short.code), names(short.code, ['longName']), comments(short.code), short.code.split('\n').length, Object.keys(mapped).sort(), JSON.parse(mapped.map).sources, JSON.parse(mapped.map).sourcesContent, origin(mapped.code, mapped.map, 'second'), /\n\/\/# sourceMappingURL=data:application\/json;base64,\S+$/.test(inline),
      given((await t.transformFile(file, { cwd: dir, root: dir })).code), given(t.transformFileSync(file, { cwd: dir, root: dir, jsc: { target: 'es5' } }).code), /require|exports/.test(t.transformSync('export let a = 1', { jsc: { target: 'es2022' } }).code), await t.transform('let a = ;', {}).then(() => 0, (error) => [error.name, error.code]),
    ];
  },
});
programs.swc.bundle = async (t, dir) => {
  const at = (name) => path.join(dir, name);
  fs.writeFileSync(at('a.js'), 'import { b } from "./b.js"; import out from "./c.js"; console.log(b?.x, typeof out); export const c = 1;');
  fs.writeFileSync(at('b.js'), 'export const b = { x: 1 }, unread = "nobody";');
  fs.writeFileSync(at('c.js'), 'export default () => {};');
  const common = { output: { path: at('out'), name: 'x.js' }, module: {} };
  const one = await t.bundle({ ...common, entry: at('a.js') });
  const two = await t.bundle({ ...common, entry: { first: at('a.js'), second: at('b.js') }, options: { jsc: { target: 'es2022' }, sourceMaps: true } });
  const ran = (code) => run(`import(${JSON.stringify(`data:text/javascript,${encodeURIComponent(code)}`)}).then((all) => console.log(Object.keys(all)))`);
  return [
    Object.keys(one), ran(one['a.js'].code), /\?\./.test(one['a.js'].code), one['a.js'].code.includes('nobody'), Object.keys(two).sort(), ran(two.first.code), /\?\./.test(two.first.code), ran(two.second.code),
    JSON.parse(two.first.map).sources.map((file) => path.relative(fs.realpathSync.native(dir), fs.realpathSync.native(file))).sort(), one['a.js'].diagnostics,
  ];
};
programs.typescript = {
  'each module kind and target': async (t) => {
    const of = (module, target, more) => t.transpileModule(typed, { fileName: 'dir/a.ts', compilerOptions: { module, target, ...more } }).outputText;
    const x = { x: { __esModule: true, default: 1, b: 2 } };
    return [
      given(t.transpileModule(typed, {}).outputText, x), given(of(1, 9), x), given(of('commonjs', 'es2017'), x), given(of(3, 9), x), /\bexport\b/.test(of(99, 99)), /\bconst\b/.test(of(99, 1)), /unused/.test(of(99, 99)),
      /\bexport\b/.test(t.transpileModule('export const a = 1', { fileName: 'a.ts', compilerOptions: { module: 199, target: 9 } }).outputText), /\bexport\b/.test(t.transpileModule('export const a = 1', { fileName: 'a.mts', compilerOptions: { module: 199, target: 9 } }).outputText),
      given(t.transpileModule('import fs = require("x"); export = fs.b', { compilerOptions: { target: 9, module: 1 } }).outputText, { x: { b: { v: 5 } } }),
    ];
  },
  'JSX and decorators': async (t) => {
    const code = (text, compilerOptions, fileName = 'a.tsx') => t.transpileModule(text, { fileName, compilerOptions: { target: 9, module: 99, ...compilerOptions } }).outputText;
    return [
      run(React + code('console.log(<b x="1">{2}</b>, <>a</>)', { jsx: 2 })), /<b/.test(code('a = <b />', {})), /<b/.test(code('a = <b />', { jsx: 1 })), /from "react\/jsx-runtime"/.test(code('a = <b />', { jsx: 4 })), /from "preact\/jsx-dev-runtime"/.test(code('a = <b />', { jsx: 5, jsxImportSource: 'preact' })), /"a\.tsx"/.test(code('a = <b />', { jsx: 5 })),
      run(code('const d = (t, k) => console.log(typeof t, k); @d class A { @d x = "1" } console.log(new A().x)', { experimentalDecorators: true }, 'a.ts')), run(code('class A { x?: number } console.log("x" in new A())', { useDefineForClassFields: false }, 'a.ts')), run(code('class A { x?: number } console.log("x" in new A())', {}, 'a.ts')),
    ];
  },
  'maps and messages': async (t) => {
    const text = 'let first = 1;\nlet second: number = first;';
    const mapped = t.transpileModule(text, { fileName: 'dir/a.ts', compilerOptions: { target: 99, module: 99, sourceMap: true } });
    const inline = t.transpileModule(text, { compilerOptions: { target: 99, module: 99, inlineSourceMap: true, inlineSources: true } });
    const { version, file, sources, sourcesContent } = JSON.parse(mapped.sourceMapText);
    const wrong = t.transpileModule('let a = ;', { reportDiagnostics: true });
    return [
      version, file, sources, sourcesContent, origin(mapped.outputText, mapped.sourceMapText, 'second'), mapped.outputText.endsWith('\n//# sourceMappingURL=a.js.map'), /\n\/\/# sourceMappingURL=data:application\/json;base64,\S+$/.test(inline.outputText), inline.sourceMapText, mapped.diagnostics,
      wrong.diagnostics.map((one) => [one.category, one.start, one.length, one.file.fileName]),
    ];
  },
};
programs['oxc-minify'] = {
  'the names that change': async (t) => {
    const of = async (file, options, text = script) => { const { code, errors, legalComments } = await t.minify(file, text, options); return [run(code, text === module ? ['--input-type=module'] : []), names(code, ['api', 'helper', 'firstName', 'secondName', 'argument', 'debugger']), errors, legalComments]; };
    return [
      await of('a.js'), await of('a.js', { mangle: { toplevel: true } }), await of('a.js', { mangle: false }), await of('a.js', { compress: false }), await of('a.js', { mangle: { reserved: ['firstName'] } }), await of('a.js', { compress: { dropConsole: true } }), await of('a.mjs', {}, module).then(([ran]) => ran), await of('a.js', { module: true }, module).then(([ran]) => ran),
      run(t.minifySync('a.js', script).code), run((await t.minify('a.js', 'console.log(function () { class Inner {} return Inner.name }())', { mangle: { keepNames: true }, compress: { keepNames: { function: true, class: true } } })).code),
    ];
  },
  'comments, text and maps': async (t) => {
    const of = async (codegen, text = marked) => (await t.minify('a.js', text, { codegen })).code;
    const mapped = await t.minify('dir/a.js', '\n\nvar before = function (x) {\n  return x.property;\n};', { sourcemap: true });
    return [
      comments(await of({})), comments(await of({ legalComments: 'eof' })).sort(), (await t.minify('a.js', marked, { codegen: { legalComments: 'external' } })).legalComments.sort(), /^[\x00-\x7f]*$/.test(await of({ asciiOnly: true }, script)), /<\/script/.test(await of({}, script)),
      mapped.map.version, mapped.map.sources, mapped.map.sourcesContent, origin(mapped.code, mapped.map, 'property'),
    ];
  },
  'errors': async (t) => { const { code, errors } = await t.minify('a.js', 'let a = 1;\nlet b = ;'); return [code, errors.map((error) => [error.severity, error.labels])]; },
};
programs.csso = {
  'style sheets': async (t) => {
    const text = '/*! first */\n.a { color: #ff0000; margin: 0px 0px 0px 0px }\n/* plain */ .b::before { content: "/*! no */" }\n@media (min-width: 10px) { .c { color: red } }\n/*! last */';
    const { css, map } = t.minify(text, { sourceMap: true, filename: 'dir/a.css' });
    const { version, sources, sourcesContent, file } = JSON.parse(map.toString());
    return [
      t.minify('.a { color: #ff0000; }\n\n.b { margin: 0 0 0 0 }'), comments(t.minify(text).css.replace('"/*! no */"', '')), comments(t.minify(text, { comments: false }).css.replace('"/*! no */"', '')), comments(t.minify(text, { comments: 'first-exclamation' }).css.replace('"/*! no */"', '')),
      css.startsWith('/*! first */'), css.includes('"/*! no */"'), version, sources, file, sourcesContent[0] === text, origin(css, map.toJSON(), '.b'),
    ];
  },
};

/** The rules of a sheet without what two writers may do differently: white space, the order of declarations, the last semicolon, quotes of an address. */
const rules = (css) => String(css).replace(/\/\*[^]*?\*\//g, '').replace(/\s+/g, ' ').replace(/url\("([^"() ]*)"\)/g, 'url($1)').replace(/ ?([{};:,>]) ?/g, '$1').replace(/\{([^{}]*)\}/g, (_, list) => `{${list.split(';').filter(Boolean).sort().join(';')}}`).trim();
/** What a call gives, or what its error says of itself. */
const said = async (call) => { try { await call(); return 'went well'; } catch (error) { return [error.name, error.fileName, error.loc?.line, typeof error.data === 'string' ? error.data : typeof error.data?.type]; } };
/** The exports of a CSS module, with `#` for what stands in a name beside the local one; and whether the sheet has every name. */
const exported = ({ code, exports }) => Object.entries(exports).sort(([a], [b]) => (a < b ? -1 : 1)).map(([local, { name, composes, isReferenced }]) => [
  local, name.endsWith(`_${local}`), String(code).includes(name), isReferenced, composes.map((one) => (one.type === 'local' ? ['local', Object.entries(exports).find(([, other]) => other.name === one.name)?.[0] ?? String(code).includes(one.name)] : one)),
]);
/** The dependencies, with the placeholder replaced by how often the sheet has it. */
const needed = ({ code, dependencies }) => dependencies.map(({ placeholder, ...rest }) => ({ ...rest, times: String(code).split(placeholder).length - 1 }));
programs.lightningcss = {
  'one sheet': async (t) => {
    const of = (code, options) => t.transform({ filename: 'src/a.css', code: Buffer.from(code), ...options });
    const sheet = '.a { color: red; margin: 0px }\n\n.b { top: 0 }\n';
    const mapped = of(sheet, { minify: true, sourceMap: true });
    const { version, sources, sourcesContent } = JSON.parse(mapped.map);
    const plain = of(sheet);
    return [
      Object.keys(plain).sort(), Buffer.isBuffer(plain.code), plain.map, plain.exports, plain.references, plain.dependencies, plain.warnings, String(plain.code).endsWith('}\n'), String(mapped.code),
      version, sources, sourcesContent[0] === sheet, origin(String(mapped.code), String(mapped.map), '.b'),
      rules(of('.a { inset: 0; & .b { color: #ff000080 } }', { targets: { chrome: 80 << 16 }, minify: true }).code),
      rules(of('.a { user-select: none }', { targets: { safari: 14 << 16 }, minify: true }).code), rules(of('@media (width >= 600px) { .a { top: 0 } }', { targets: { firefox: 60 << 16 } }).code),
      rules(of('.a:hover { top: 1px } .a:focus-visible { top: 2px }', { pseudoClasses: { hover: 'is-hovered', focusVisible: 'focus-ring' } }).code),
    ];
  },
  'a CSS module': async (t) => {
    const sheet = '.a { composes: b; composes: g from global; composes: d from "./o.css"; color: red } .b { top: 0 } .b:hover { left: 0 } #i { top: 0 } @keyframes k { to { top: 0 } } .c { animation: k 1s } :global(.z) .c { top: 1px } .q { composes: a }';
    const of = (options, filename = 'src/a.module.css') => t.transform({ filename, code: Buffer.from(sheet), ...options });
    const made = of({ cssModules: true });
    const named = of({ cssModules: { pattern: 'x-[name]-[local]' }, minify: true });
    return [exported(made), made.references, String(made.code).includes('composes'), String(made.code).includes('.z '), made.exports.a.name === of({ cssModules: true }).exports.a.name, made.exports.a.name === of({ cssModules: true }, 'src/b.module.css').exports.a.name, named.exports.a, named.exports.k.name, String(named.code).includes('.x-a-module-b:hover')];
  },
  'what a sheet needs': async (t) => {
    const of = (code, analyzeDependencies = true) => t.transform({ filename: 'a.css', code: Buffer.from(code), analyzeDependencies });
    const made = of('.a { background: url(a.png) }\n.b { background: url("b c.png#x") }\n/* url(no.png) */ .c::before { content: "url(no.png)" }');
    const imports = '@import "x.css" screen;\n@import url(y.css);\n@import "z.css" supports(display: grid) print;\n.a { top: 0 }';
    return [needed(made), needed(of(imports)), rules(of(imports).code), needed(of(imports, { preserveImports: true })), of('.a { top: 0 }').dependencies];
  },
  'a style attribute': async (t) => {
    const of = (code, options) => t.transformStyleAttribute({ code: Buffer.from(code), ...options });
    const made = of('color: yellow; background: url(a.png)', { analyzeDependencies: true });
    return [Object.keys(made).sort(), String(of('color: #ff0000; margin: 0px', { minify: true }).code), String(of('color: red; top: 1px').code), rules(`a{${of('color: #ff000080; user-select: none', { minify: true, targets: { chrome: 50 << 16 } }).code}}`), made.dependencies.map(({ type, url, loc }) => [type, url, loc]), String(made.code).includes(made.dependencies[0].placeholder)];
  },
  'sheets that import others': async (t, dir) => {
    fs.mkdirSync(path.join(dir, 'sub'), { recursive: true });
    const at = (name) => path.join(dir, name);
    fs.writeFileSync(at('m.css'), '@import "./sub/o.css" screen;\n.a { top: 0; background: url(i.png) }\n');
    fs.writeFileSync(at('sub/o.css'), '.o { left: 0 }\n');
    fs.writeFileSync(at('c.css'), '.a { composes: o from "./sub/o.css"; top: 0 }\n');
    fs.writeFileSync(at('n.css'), '@import "./nope.css";\n.a { top: 0 }\n');
    const made = t.bundle({ filename: at('m.css'), minify: true, sourceMap: true, projectRoot: dir });
    const map = JSON.parse(made.map);
    const files = { '/v/main.css': '@import "x:y"; .v { top: 0 }', '/v/y.css': '.y { top: 0 }' };
    const asked = [];
    const own = await t.bundleAsync({ filename: '/v/main.css', minify: true, sourceMap: true, resolver: { read: (file) => { asked.push(['read', file]); return files[file]; }, resolve: async (specifier, from) => { asked.push([specifier, from]); return '/v/y.css'; } } });
    return [
      rules(made.code), map.sources.sort(), origin(String(made.code), String(made.map), '.o'), exported(t.bundle({ filename: at('c.css'), cssModules: true })), rules((await t.bundleAsync({ filename: at('m.css') })).code),
      asked, String(own.code), JSON.parse(own.map).sources.sort(), await said(() => t.bundle({ filename: at('none.css') })), (await said(() => t.bundle({ filename: at('n.css') })))[0],
      await said(() => t.bundleAsync({ filename: 'a.css', resolver: { read() { throw new Error('mine'); } } })),
    ];
  },
  'browsers and errors': async (t) => [
    t.browserslistToTargets(['chrome 80', 'chrome 90', 'safari 13.1', 'ios_saf 14.5-14.8', 'and_chr 100', 'op_mini all', 'ie 11', 'samsung 20', 'android 4.4', 'and_ff 99']),
    await Promise.all(['.a { top: 0 }\n.b { c }', '.a { top: 0', '}', '.a { color: red;; top 0 }', '.a { top: 0 ) }', '.a, { top: 0 }', '{ top: 0 }', '. { top: 0 }', '.a { top: 0 } .b', '.a { --x: { b } ; top: 0 }', '@media print { .a { top: 0 } }', '.a { &:hover { top: 0 } .b { left: 0 } }', '@font-face { font-family: x; src: url(a;b.woff) }', '@keyframes k { 0.5% { top: 0 } }', '.a[href=".x, "] { top: 0 } /* } */']
      .map((code) => said(() => t.transform({ filename: 'e.css', code: Buffer.from(code) })))),
    (({ code, warnings }) => [rules(code).endsWith('.c{top:0}'), /top 0/.test(code), warnings.length, warnings[0].loc.filename, warnings[0].loc.line])(t.transform({ filename: 'e.css', code: Buffer.from('.a { color: red;\n top 0; left: 0 }\n.c { top: 0 }'), errorRecovery: true })),
  ],
};

/** The programs of a tool, by their names. */
export const textCases = (tool) => Object.fromEntries(Object.entries(programs[tool]).map(([title, program]) => [title, { files: {}, use: async ({ own }, dir) => (await program(own, dir)).map((one) => JSON.stringify(one)).join('\n') }]));
export const textTools = Object.keys(programs);
