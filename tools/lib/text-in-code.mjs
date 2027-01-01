// Programs that use the functions of tools that take a text and give one back (Terser's `minify` and its like), for tools/run-in-code.mjs: each is run with
// the tool itself and with `rkp.NAME(tool, …)`, and has to say the same: what the code does, which names and comments are left, where a map leads to.
import { spawnSync } from 'node:child_process';

/** What Node prints when it runs a text. */
const run = (text, more = []) => {
  const { stdout, stderr } = spawnSync(process.execPath, [...more, '-'], { input: text, encoding: 'utf8' });
  return stdout.trim().split('\n').join(' | ') + stderr.split('\n').filter((line) => /Error/.test(line)).join();
};
const names = (code, words) => words.filter((word) => new RegExp(`(?<![\\w$])${word.replace('$', '\\$')}(?![\\w$])`).test(code));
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

/** The programs of a tool, by their names. */
export const textCases = (tool) => Object.fromEntries(Object.entries(programs[tool]).map(([title, program]) => [title, { files: {}, use: async ({ own }, dir) => (await program(own, dir)).map((one) => JSON.stringify(one)).join('\n') }]));
export const textTools = Object.keys(programs);
