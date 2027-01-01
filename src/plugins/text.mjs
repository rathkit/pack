// The functions of tools that take a text and give one back, answered by Pack: `rkp.minify('terser', code, options)`, `rkp.transform('swc', code, options)`.
// Each text is a program of its own: the program reads it from standard input, as `rkp bundle --stdin FILE --no-bundle` does, and writes to a folder
// that lives as long as that takes. An option that says how the work is done changes nothing here; one that says what may change is kept to.
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

// ---- the program --------------------------------------------------------------------------------

/** A folder for the answer to one text, and the command that writes it there. `name` says what kind of text it is. */
function job(text, { name = 'input.js', args = [], map = false, shown, entry, cwd }) {
  const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'rathkit-text-')));
  // (`entry`: a file that is built with all it imports, in place of a text.)
  const command = ['bundle', ...(entry ? [`out=${path.resolve(cwd, entry)}`] : ['--stdin', `out=${path.join(dir, name)}`, '--no-bundle']), '--no-config', '--no-env-files', '--outdir', path.join(dir, 'out'), ...(map ? ['--sourcemap=external'] : []), ...args];
  const settings = { cwd: cwd ?? dir, env: { ...process.env, RATHKIT_APP: '', RATHKIT_MAP_BASE: cwd ?? dir, NODE_ENV: process.env.NODE_ENV ?? 'production' } };
  const end = (status, said) => {
    try {
      const messages = [...said.matchAll(/^(?:(.+?):(\d+):(\d+): )?(error|warning): (.*)$/gm)].map(([, file, line, column, kind, message]) => ({ kind, message, line: file && Number(line), column: file && Number(column) - 1 }));
      const errors = messages.filter(({ kind }) => kind === 'error');
      if (status !== 0) return { errors: errors.length ? errors : [{ message: said.trim() || 'rkp ended without a word' }], warnings: [] };
      const read = (ending) => { const file = path.join(dir, 'out', ending); return fs.existsSync(file) ? fs.readFileSync(file, 'utf8') : undefined; };
      const own = name.endsWith('.css') ? 'out.css' : 'out.js';
      let found = read(own) ?? '';
      // (JSX for development says which file it is in.)
      if (shown && found.includes('jsxDEV')) found = found.replaceAll(JSON.stringify(path.join(dir, name)), JSON.stringify(shown));
      const made = read(`${own}.map`);
      return { code: found.replace(/\n$/, ''), map: made && JSON.parse(made), comments: commentsOf(read(`${own}.LEGAL.txt`) ?? ''), errors: [], warnings: messages };
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  };
  return { command, settings, end };
}

/** Runs a text through the program while the caller waits. */
function now(text, how) {
  const { command, settings, end } = job(text, how);
  const { status, stderr, error } = spawnSync(process.env.RATHKIT_EXE, command, { ...settings, input: text, encoding: 'utf8', maxBuffer: 1 << 28 });
  return end(error ? 1 : status, error ? `error: ${error.message}` : stderr);
}

function later(text, how) {
  const { command, settings, end } = job(text, how);
  return new Promise((done, fail) => {
    const child = spawn(process.env.RATHKIT_EXE, command, { ...settings, stdio: ['pipe', 'ignore', 'pipe'] });
    let said = '';
    const ended = (status) => { try { done(end(status, said)); } catch (error) { fail(error); } };
    child.stderr.setEncoding('utf8').on('data', (more) => (said += more));
    child.on('error', (error) => { said = `error: ${error.message}`; ended(1); });
    child.on('close', ended);
    child.stdin.on('error', () => {});
    child.stdin.end(text);
  });
}

// ---- comments and maps --------------------------------------------------------------------------

/** The comments that a text starts with, up to the first thing that is none. */
function commentsOf(text) {
  const found = [];
  for (const [comment] of text.replace(/^#!.*/, '').matchAll(/\s*(?:\/\*[^]*?\*\/|\/\/.*)|[^]/gy)) {
    if (!/^\s*\/[/*]/.test(comment)) break;
    found.push(comment.trim());
  }
  return found;
}

/** `code` with these comments: those that stood before all code go first, and the others to the end. */
function withComments(text, { code, map }, comments) {
  if (!comments.length) return { code, map };
  const leading = new Set(commentsOf(text));
  const first = comments.filter((comment) => leading.has(comment));
  const last = comments.filter((comment) => !leading.has(comment));
  const [, hashbang = '', rest] = /^(#!.*\n)?([^]*)$/.exec(code);
  const before = first.map((comment) => `${comment}\n`).join('');
  return { code: hashbang + before + rest + last.map((comment) => `\n${comment}`).join(''), map: map && { ...map, mappings: ';'.repeat(before.split('\n').length - 1) + map.mappings } };
}

const DIGITS = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
/** The mappings of a map as lists of numbers for each line: column, source, line, column there, name. */
function decoded(mappings) {
  const all = [0, 0, 0, 0, 0];
  return mappings.split(';').map((line) => {
    all[0] = 0;
    return line.split(',').filter(Boolean).map((text) => {
      const segment = [];
      let value = 0, shift = 0;
      for (const c of text) {
        const digit = DIGITS.indexOf(c);
        value += (digit & 31) * 2 ** shift;
        if (digit & 32) { shift += 5; continue; }
        const at = segment.length;
        segment.push((all[at] += value % 2 ? -Math.floor(value / 2) : value / 2));
        value = shift = 0;
      }
      return segment;
    });
  });
}
function encoded(lines) {
  const all = [0, 0, 0, 0, 0];
  const number = (n) => {
    let left = n < 0 ? -n * 2 + 1 : n * 2, text = '';
    do { const digit = left % 32; left = Math.floor(left / 32); text += DIGITS[left ? digit + 32 : digit]; } while (left);
    return text;
  };
  return lines.map((line) => {
    all[0] = 0;
    return line.map((segment) => segment.map((n, at) => { const by = n - all[at]; all[at] = n; return number(by); }).join('')).join(',');
  }).join(';');
}

/** The map of a text that was several files one after another, as one of those files. `files`: the name, the text and the first line of each. */
function ofFiles(map, files) {
  const mappings = decoded(map.mappings).map((line) => line.filter((segment) => segment.length > 1).map(([column, , at, there, ...name]) => {
    const index = files.findLastIndex((file) => file.line <= at);
    return index < 0 ? null : [column, index, at - files[index].line, there, ...name];
  }).filter(Boolean));
  return { ...map, sources: files.map((file) => file.name), sourcesContent: files.map((file) => file.text), mappings: encoded(mappings) };
}

const inline = (map) => `data:application/json;charset=utf-8;base64,${Buffer.from(JSON.stringify(map)).toString('base64')}`;
const MAP_LINE = /(?:^|\n)[ \t]*\/\/[#@] sourceMappingURL=([^\s'"]*)[ \t]*(?=\s*$)/;

// ---- options ------------------------------------------------------------------------------------

const told = new Set();
/** Says once that an option is not carried out. What comes out does the same without it. */
function leftOut(tool, option) {
  if (told.has(`${tool} ${option}`)) return;
  told.add(`${tool} ${option}`);
  process.emitWarning(`rkp: the option "${option}" of ${tool} is not carried out`, { code: 'RATHKIT_OPTION' });
}
const given = (value) => value !== undefined && value !== null && value !== false;
const listed = (words) => new Set(words.split(' '));

/** `define` for values of any kind. A name with `@` before it stands for an expression. */
const defines = (values) => Object.entries(values ?? {}).flatMap(([name, value]) => ['--define', name.startsWith('@') ? `${name.slice(1)}=${value}` : `${name}=${value === undefined ? 'undefined' : typeof value === 'object' && value !== null && !(value instanceof RegExp) ? JSON.stringify(value) : typeof value === 'string' ? JSON.stringify(value) : String(value)}`]);

// ---- Terser and UglifyJS ------------------------------------------------------------------------

/** What each takes, so that a word it does not know is the same error. */
const TERSER = {
  '': listed('compress ecma enclose ie8 keep_classnames keep_fnames mangle module nameCache output format parse rename safari10 sourceMap spidermonkey timings toplevel warnings wrap'),
  compress: listed('arguments arrows booleans booleans_as_integers collapse_vars comparisons computed_props conditionals dead_code defaults directives drop_console drop_debugger ecma builtins_ecma builtins_pure evaluate expression global_defs hoist_funs hoist_props hoist_vars ie8 if_return inline join_vars keep_classnames keep_fargs keep_fnames keep_infinity lhs_constants loops module negate_iife passes properties pure_getters pure_funcs pure_new reduce_funcs reduce_vars sequences side_effects switches top_retain toplevel typeofs unsafe unsafe_arrows unsafe_comps unsafe_Function unsafe_math unsafe_symbols unsafe_methods unsafe_proto unsafe_regexp unsafe_undefined unused warnings'),
  format: listed('ascii_only beautify braces comments ecma ie8 indent_level indent_start inline_script keep_numbers keep_quoted_props max_line_len preamble preserve_annotations quote_keys quote_style safari10 semicolons shebang shorthand source_map webkit width wrap_iife wrap_func_args _destroy_ast'),
  parse: listed('bare_returns ecma expression filename html5_comments module shebang strict toplevel experimental_typescript'),
  mangle: listed('cache eval ie8 keep_classnames keep_fnames module nth_identifier properties reserved safari10 toplevel'),
  sourceMap: listed('asObject content filename includeSources root url'),
};
const UGLIFY = {
  '': listed('annotations compress enclose expression ie ie8 keep_fargs keep_fnames mangle module nameCache output parse rename sourceMap timings toplevel v8 validate warnings webkit wrap'),
  compress: listed('annotations arguments arrows assignments awaits booleans collapse_vars comparisons conditionals dead_code default_values directives drop_console drop_debugger evaluate expression functions global_defs hoist_exports hoist_funs hoist_props hoist_vars ie if_return imports inline join_vars keep_fargs keep_fnames keep_infinity loops merge_vars module negate_iife objects optional_chains passes properties pure_funcs pure_getters reduce_funcs reduce_vars rests sequences side_effects spreads strings switches templates top_retain toplevel typeofs unsafe unsafe_comps unsafe_Function unsafe_math unsafe_proto unsafe_regexp unsafe_undefined unused varify webkit yields'),
  format: listed('annotations ascii_only beautify braces comments extendscript galio ie indent_level indent_start inline_script keep_quoted_props max_line_len module preamble preserve_line quote_keys quote_style semicolons shebang source_map v8 webkit width wrap_iife'),
  parse: listed('bare_returns expression filename html5_comments module shebang strict toplevel'),
  mangle: listed('cache eval ie keep_fargs keep_fnames properties reserved toplevel v8 webkit'),
  sourceMap: listed('content filename includeSources names root url'),
};

class DefaultsError extends Error {
  constructor(message) {
    super(message);
    this.name = 'DefaultsError';
  }
}
function syntaxError(message, filename, line, col, pos) {
  return Object.assign(new SyntaxError(message), { filename, line, col, pos });
}

/** Which comments the option `comments` keeps, or null for none. `tool` has its own idea of some. */
function keeping(comments, tool) {
  if (!comments) return null;
  if (typeof comments === 'string' && /^\/.*\/[a-zA-Z]*$/.test(comments)) comments = new RegExp(comments.slice(1, comments.lastIndexOf('/')), comments.slice(comments.lastIndexOf('/') + 1));
  const parts = (comment) => ({ type: comment.startsWith('//') ? 'comment1' : 'comment2', value: comment.startsWith('//') ? comment.slice(2) : comment.slice(2, -2), pos: 0, line: 1, col: 0 });
  if (comments instanceof RegExp) return (comment) => comments.test(parts(comment).value);
  if (typeof comments === 'function') return (comment) => comments({}, parts(comment));
  if (comments === 'some') return (comment) => (tool === 'uglify-js' ? /@preserve|@license|@cc_on/i : /@preserve|@copyright|@lic|@cc_on|^\**!/i).test(comment.slice(2)) && (tool !== 'uglify-js' || comment.startsWith('/*'));
  return () => true;
}

/** A call of `minify` of either: the text to read, how, and what to make of the answer. */
function squeezed(tool, files, options = {}) {
  const KNOWN = { terser: TERSER, 'uglify-js': UGLIFY }[tool];
  const unknown = (part, value) => { if (KNOWN) for (const key of Object.keys(value && typeof value === 'object' ? value : {})) if (!KNOWN[part].has(key)) throw new DefaultsError(`\`${key}\` is not a supported option`); };
  options = { ...options };
  unknown('', options);
  if (options.format && options.output) throw new Error('Please only specify either output or format option, preferrably format.');
  const part = (value) => (value && typeof value === 'object' ? value : {});
  const [compress, mangle, format, parse, map] = [part(options.compress), part(options.mangle), part(options.format ?? options.output), part(options.parse), part(options.sourceMap)];
  for (const [name, value] of Object.entries({ compress, mangle, format, parse, sourceMap: map })) unknown(name, value);
  const rewriting = options.compress !== false;
  const naming = options.mangle !== false;
  const module = options.module === true || (tool !== 'uglify-js' && (compress.module || parse.module || mangle.module));

  // Several files are one program.
  if (typeof files === 'string') files = { 0: files };
  const list = Object.entries(files).map(([name, text]) => ({ name, text: String(text) }));
  const expression = parse.expression || options.expression;
  let text = '';
  const put = (more) => (text += more);
  const around = typeof options.enclose === 'string' ? options.enclose.split(':') : ['', ''];
  if (options.wrap) put(`(function(exports){\n`);
  if (options.enclose) put(`(function(${around[0]}){\n`);
  if (expression) put('__rathkit__((\n');
  let input = map.content;
  for (const file of list) {
    const line = MAP_LINE.exec(file.text);
    if (input === 'inline' && line) input = line[1].startsWith('data:') ? Buffer.from(line[1].slice(line[1].indexOf(',') + 1), 'base64').toString() : undefined;
    // (A map that the text names is read when the options say so.)
    const own = line ? file.text.slice(0, line.index) + file.text.slice(line.index + line[0].length) : file.text;
    file.line = text.split('\n').length - 1;
    put(own.endsWith('\n') ? own : `${own}\n`);
  }
  if (expression) put('))\n');
  if (options.enclose) put(`})(${around[1] ?? ''})\n`);
  if (options.wrap) put(`})(typeof ${options.wrap}=="undefined"?${options.wrap}={}:${options.wrap})\n`);
  const plain = list.length === 1 && list[0].line === 0;
  const traced = given(options.sourceMap) && given(input) && input !== 'inline' && plain;
  const read = traced ? `${text}//# sourceMappingURL=${inline(typeof input === 'string' ? JSON.parse(input) : input)}` : text;

  const args = ['--no-keep-names', '--no-tsconfig'];
  if (!format.beautify) args.push('--minify-whitespace');
  // (What an expression gives is not to be dropped, and shorter syntax is not easier to read.)
  if (rewriting && !compress.expression && !format.beautify) args.push('--minify-syntax');
  if (naming) args.push('--minify-identifiers');
  const keeps = (name) => [options[name], compress[name], mangle[name]].some(given);
  if (keeps('keep_fnames') || keeps('keep_classnames')) args.push('--keep-names');
  const own = (value) => (value === undefined ? options.toplevel ?? module : value);
  // The top level is for others when a name of it is asked to stay, or has to be the same in another file.
  const shared = options.nameCache || given(compress.top_retain);
  const apart = !shared && (naming ? own(mangle.toplevel) : rewriting && own(compress.toplevel));
  if (apart) args.push('--top-level');
  for (const name of [].concat(mangle.reserved ?? [])) args.push('--keep-name', name);
  const ecma = compress.ecma ?? options.ecma ?? 5;
  args.push('--minify-target', `es${ecma > 5 && ecma < 2015 ? ecma + 2009 : ecma}`);
  if (rewriting) {
    if (compress.drop_debugger !== false) args.push('--drop', 'debugger');
    if (Array.isArray(compress.drop_console)) compress.drop_console.forEach((name) => args.push(`--pure:console.${name}`));
    else if (compress.drop_console) args.push('--drop', 'console');
    [].concat(compress.pure_funcs ?? []).forEach((name) => typeof name === 'string' && args.push(`--pure:${name}`));
    args.push(...defines(compress.global_defs));
  }
  // (swc writes ASCII for engines before es2015, which it takes for the ones that are meant.)
  if (format.ascii_only || format.asciiOnly || (tool === 'swc' && ecma < 2015)) args.push('--charset=ascii');
  if (format.inline_script !== false) args.push('--inline-script');
  if (format.preamble) args.push(`--banner:js=${format.preamble}`);
  const keep = keeping('comments' in format ? format.comments : tool === 'terser' && 'some', tool);
  if (keep && /\/[/*]/.test(text) && !format.beautify) args.push('--legal-comments=external', '--all-comments');
  if (given(mangle.properties)) leftOut(tool, 'mangle.properties');

  const finish = (made) => {
    if (made.errors.length) {
      const [{ message, line, column }] = made.errors;
      if (line === undefined) throw new Error(message);
      const at = Math.max(0, list.findLastIndex((file) => file.line < line));
      const before = list[at].text.split('\n').slice(0, line - 1 - list[at].line).reduce((n, one) => n + one.length + 1, 0);
      throw syntaxError(message, list[at].name, line - list[at].line, column, before + column);
    }
    if (expression) made.code = made.code.replace(/^\s*__rathkit__\(/, '').replace(/\);?\s*$/, '');
    const comments = keep ? made.comments.filter(keep) : [];
    let { code, map: found } = withComments(text, made, comments);
    const result = { code };
    if (!given(options.sourceMap)) return result;
    if (!traced) found = ofFiles(found, list);
    const { sources, sourcesContent, names, mappings } = found;
    if (tool === 'swc') map.includeSources = options.inlineSourcesContent !== false;
    const kept = { version: 3, ...(map.filename && { file: map.filename }), ...(map.root && { sourceRoot: map.root }), names, sources, ...(map.includeSources && { sourcesContent }), mappings };
    result.map = tool === 'terser' && map.asObject ? kept : JSON.stringify(kept);
    if (tool === 'terser') result.decoded_map = { ...kept, mappings: decoded(mappings) };
    if (map.url === 'inline') result.code += `\n//# sourceMappingURL=${inline(kept)}`;
    else if (map.url) result.code += `\n//# sourceMappingURL=${map.url}`;
    return result;
  };
  return { text: read, how: { name: module ? 'input.mjs' : 'input.js', args, map: given(options.sourceMap) }, finish };
}

const waited = ({ text, how, finish }) => finish(now(text, how));
const awaited = async ({ text, how, finish }) => finish(await later(text, how));

export const terser = {
  minify: async (files, options) => awaited(squeezed('terser', files, options)),
  minify_sync: (files, options) => waited(squeezed('terser', files, options)),
};

export const uglify = {
  /** (What went wrong is a part of the answer.) */
  minify(files, options) {
    try { return waited(squeezed('uglify-js', files, options)); } catch (error) { return { error }; }
  },
};

// ---- swc ----------------------------------------------------------------------------------------

/** What went wrong as swc throws it: the text, and the line it is in. */
function swcError(error, text, file) {
  if (error.line === undefined) return error;
  const number = String(error.line);
  const line = text.split('\n')[error.line - 1] ?? '';
  const message = `  x ${error.message}\n   ,-${file ? `[${file}:${error.line}:${error.col + 1}]` : '---'}\n ${number} | ${line}\n   : ${' '.repeat(error.col)}^\n   \`----\n`;
  return Object.assign(new Error(message), { code: 'GenericFailure' });
}
function swcMinify(source, options = {}) {
  const files = typeof source === 'string' ? { '<anon>': source } : source;
  const [name, text] = Object.entries(files)[0];
  if (Object.keys(files).length !== 1) throw new Error('swc.minify does not support concatting multiple files yet');
  const call = squeezed('swc', files, { ...options, module: options.module === true });
  return { ...call, finish: (made) => {
    try {
      return { ...call.finish(made), diagnostics: [] };
    } catch (error) {
      throw swcError(error, text, name === '<anon>' ? '' : name);
    }
  } };
}

/** `.swcrc` of the file's folder or one above it, up to the working folder, with what it says for this file. */
function swcConfig(options, file) {
  let found;
  if (typeof options.configFile === 'string') found = path.resolve(options.cwd ?? '.', options.configFile);
  else if (file && options.swcrc !== false && options.configFile !== false) {
    const top = path.resolve(options.root ?? options.cwd ?? '.');
    for (let dir = path.dirname(path.resolve(options.cwd ?? '.', file)); ; dir = path.dirname(dir)) {
      if (fs.existsSync(path.join(dir, '.swcrc'))) { found = path.join(dir, '.swcrc'); break; }
      if (dir === top || dir === path.dirname(dir)) break;
    }
  }
  if (!found) return {};
  // (Comments and a comma after the last part are allowed in it.)
  const text = fs.readFileSync(found, 'utf8').replace(/("(?:\\[^]|[^"\\])*")|\/\*[^]*?\*\/|\/\/.*/g, (all, kept) => kept ?? '').replace(/("(?:\\[^]|[^"\\])*")|,(?=\s*[}\]])/g, (all, kept) => kept ?? '');
  const read = JSON.parse(text);
  const says = (pattern) => [].concat(pattern ?? []).some((one) => new RegExp(one).test(file ?? ''));
  return [].concat(read).find((one) => (one.test === undefined || says(one.test)) && !says(one.exclude)) ?? {};
}
const merged = (one, two) => {
  if (!two || typeof two !== 'object' || Array.isArray(two) || !one || typeof one !== 'object' || Array.isArray(one)) return two === undefined ? one : two;
  return Object.fromEntries([...new Set([...Object.keys(one), ...Object.keys(two)])].map((key) => [key, merged(one[key], two[key])]));
};
const notHere = (tool, what) => { throw new Error(`rkp: ${what} of ${tool} is not carried out, and the output would do something else without it`); };
/** Engines as `{ chrome: '60' }` says them, for `--target`. */
const engines = (targets) => Object.entries(targets).filter(([name]) => name !== 'browsers' && name !== 'esmodules').map(([name, version]) => `${{ ios_saf: 'ios', samsung: 'chrome', android: 'chrome' }[name] ?? name}${version === true || version === 'current' ? process.versions.node : version}`).join();
const YEARS = { es3: 'es5', es6: 'es2015' };

function swcTransform(text, options = {}) {
  const file = options.filename;
  const { minify, module = {}, env, jsc = {}, sourceMaps, ...own } = merged(swcConfig(options, file), options);
  if (own.plugin || jsc.experimental?.plugins?.length) notHere('swc', 'the option "plugins"');
  if (jsc.paths && Object.keys(jsc.paths).length) notHere('swc', 'the option "jsc.paths"');
  const { parser = {}, transform = {}, minify: squeeze = {} } = jsc;
  const typed = parser.syntax === 'typescript' || (!parser.syntax && /\.[cm]?tsx?$/.test(file ?? ''));
  const jsx = typed ? parser.tsx || /\.tsx$/.test(file ?? '') : parser.jsx;
  const ending = typed ? (jsx ? '.tsx' : '.ts') : jsx ? '.jsx' : '.js';
  const args = [];
  // ---- what it is written for
  if (env) {
    if (typeof env.targets === 'string' || Array.isArray(env.targets)) args.push(`--browserslist=${[].concat(env.targets).join(', ')}`);
    else args.push(`--target=${engines(env.targets ?? {}) || 'es5'}`);
    if (env.mode) leftOut('swc', 'env.mode');
  } else args.push(`--target=${YEARS[(jsc.target ?? 'es5').toLowerCase()] ?? (jsc.target ?? 'es5').toLowerCase()}`);
  const type = module.type ?? 'es6';
  const format = { es6: 'esm', commonjs: 'cjs', umd: 'umd', amd: 'amd', nodenext: /\.cts$|\.cjs$/.test(file ?? '') ? 'cjs' : 'esm' }[type] ?? notHere('swc', `the module type "${type}"`);
  args.push('--format', format);
  if (format === 'umd') args.push('--global-name', path.basename(file ?? 'lib').replace(/\.[^.]+$/, '').replace(/[^\w$]+(.)?/g, (all, next = '') => next.toUpperCase()));
  Object.entries(format === 'umd' ? module.globals ?? {} : {}).forEach(([name, global]) => args.push('--global', `${name}=${global}`));
  // ---- JSX, decorators, values
  const react = transform.react ?? {};
  args.push('--jsx', { automatic: 'automatic', preserve: 'preserve' }[react.runtime] ?? 'classic');
  if (react.development && react.runtime === 'automatic') args.push('--jsx-dev');
  if (react.importSource) args.push('--jsx-import-source', react.importSource);
  if (react.pragma) args.push('--jsx-factory', react.pragma);
  if (react.pragmaFrag) args.push('--jsx-fragment', react.pragmaFrag);
  if (react.refresh) leftOut('swc', 'jsc.transform.react.refresh');
  const config = { target: jsc.target ?? 'es5', experimentalDecorators: !!(transform.legacyDecorator || transform.decoratorMetadata), emitDecoratorMetadata: !!transform.decoratorMetadata };
  if (transform.useDefineForClassFields !== undefined) config.useDefineForClassFields = transform.useDefineForClassFields;
  if (transform.verbatimModuleSyntax !== undefined) config.verbatimModuleSyntax = transform.verbatimModuleSyntax;
  args.push('--tsconfig-raw', JSON.stringify({ compilerOptions: config }));
  const { vars = {}, envs = {}, typeofs = {} } = transform.optimizer?.globals ?? {};
  for (const [name, value] of Object.entries(vars)) args.push('--define', `${name}=${value}`);
  for (const [name, value] of Array.isArray(envs) ? envs.map((name) => [name, JSON.stringify(process.env[name] ?? '')]) : Object.entries(envs)) args.push('--define', `process.env.${name}=${value}`);
  for (const [name, value] of Object.entries(typeofs)) args.push('--define', `typeof ${name}=${JSON.stringify(value)}`);
  args.push(jsc.keepClassNames || squeeze.keep_classnames || squeeze.keep_fnames ? '--keep-names' : '--no-keep-names');
  // ---- how short
  if (minify) args.push('--minify-whitespace', '--inline-script');
  if (squeeze.compress) args.push('--minify-syntax');
  if (squeeze.mangle) args.push('--minify-identifiers');
  if (squeeze.compress && type !== 'commonjs' && squeeze.toplevel !== false) args.push('--top-level');
  if (squeeze.compress?.drop_console) args.push('--drop', 'console');
  if (jsc.output?.charset === 'ascii') args.push('--charset', 'ascii');
  if (minify && (jsc.preserveAllComments || given(squeeze.format?.comments))) args.push('--legal-comments', 'external', '--all-comments');
  const wanted = squeeze.format?.comments ?? false;
  const keep = jsc.preserveAllComments ? () => true : keeping(wanted, 'swc');
  let source = text;
  const line = MAP_LINE.exec(text);
  const before = own.inputSourceMap;
  if (line && (before === false || typeof before === 'string')) source = text.slice(0, line.index) + text.slice(line.index + line[0].length);
  if (typeof before === 'string' && before) source += `\n//# sourceMappingURL=${inline(JSON.parse(before))}`;
  const name = own.sourceFileName ?? file ?? '<anon>';
  return {
    text: source,
    how: { name: `input${ending}`, args, map: given(sourceMaps), shown: file ?? '<anon>' },
    finish(made) {
      if (made.errors.length) throw swcError({ message: made.errors[0].message, line: made.errors[0].line, col: made.errors[0].column }, text, file ?? '');
      const { code, map } = withComments(text, made, minify ? made.comments.filter(keep ?? (() => false)) : []);
      const result = { code: minify ? code : `${code}\n`, diagnostics: [] };
      if (map) {
        const sources = map.sources.map((one) => (one === `input${ending}` ? name : one));
        const all = { version: 3, sources, ...(own.sourceRoot && { sourceRoot: own.sourceRoot }), ...(own.inlineSourcesContent !== false && { sourcesContent: map.sourcesContent ?? [text] }), names: map.names, mappings: map.mappings };
        if (sourceMaps === 'inline') result.code += `\n//# sourceMappingURL=data:application/json;base64,${Buffer.from(JSON.stringify(all)).toString('base64')}`;
        else result.map = JSON.stringify(all);
      }
      return result;
    },
  };
}
const fileOf = (file, options) => swcTransform(fs.readFileSync(path.resolve(options?.cwd ?? '.', file), 'utf8'), { ...options, filename: path.resolve(options?.cwd ?? '.', file) });

/** The configuration of `bundle()`: what it is given, or the file of that name, or `spack.config.js`. */
async function spackConfig(given) {
  if (given && typeof given === 'object') return [given].flat();
  const file = path.resolve(given ?? 'spack.config.js');
  const read = await import(pathToFileURL(file).href);
  return [read.default?.default ?? read.default ?? read].flat();
}
async function swcBundle(config) {
  const made = {};
  for (const { entry, options = {}, externalModules = [], target, workingDir } of await spackConfig(config)) {
    const cwd = path.resolve(workingDir ?? '.');
    const entries = typeof entry === 'string' ? { [path.basename(entry)]: entry } : Array.isArray(entry) ? Object.fromEntries(entry.map((one) => [path.basename(one), one])) : entry;
    await Promise.all(Object.entries(entries).map(async ([name, file]) => {
      const args = swcTransform('', { swcrc: false, ...options, filename: undefined }).how.args;
      args.splice(args.indexOf('--format'), 2, '--format', 'esm');
      const done = await later('', { entry: file, cwd, args: [...args, ...(target === 'browser' ? ['--platform-browser'] : []), ...externalModules.flatMap((one) => ['--external', one])], map: given(options.sourceMaps) });
      if (done.errors.length) throw Object.assign(new Error(done.errors.map((one) => one.message).join('\n')), { code: 'GenericFailure' });
      const map = done.map && JSON.stringify({ ...done.map, sources: done.map.sources.map((one) => path.resolve(cwd, one)) });
      made[name] = { code: `${done.code}\n`, ...(map && { map }), diagnostics: [] };
    }));
  }
  return made;
}

export const swc = {
  bundle: swcBundle,
  transform: async (source, options) => awaited(swcTransform(source, options)),
  transformSync: (source, options) => waited(swcTransform(source, options)),
  transformFile: async (file, options) => awaited(fileOf(file, options)),
  transformFileSync: (file, options) => waited(fileOf(file, options)),
  minify: async (source, options) => awaited(swcMinify(source, options)),
  minifySync: (source, options) => waited(swcMinify(source, options)),
};

// ---- TypeScript ---------------------------------------------------------------------------------

const TARGETS = { 0: 'es5', 1: 'es5', 2: 'es2015', 3: 'es2016', 4: 'es2017', 5: 'es2018', 6: 'es2019', 7: 'es2020', 8: 'es2021', 9: 'es2022', 10: 'es2023', 11: 'es2024', 12: 'es2025', 99: 'esnext' };
const MODULES = { 0: 'commonjs', 1: 'commonjs', 2: 'amd', 3: 'umd', 4: 'system', 5: 'es2015', 6: 'es2020', 7: 'es2022', 99: 'esnext', 100: 'node16', 101: 'node18', 102: 'node20', 199: 'nodenext', 200: 'preserve' };
const JSX = { 1: 'preserve', 2: 'react', 3: 'react-native', 4: 'react-jsx', 5: 'react-jsxdev' };
/** A setting as its word: the numbers are those of TypeScript's enums. */
const word = (value, words) => (typeof value === 'number' ? words[value] : value?.toLowerCase());

function transpiled(text, { compilerOptions = {}, fileName, reportDiagnostics, transformers } = {}) {
  if (Object.values(transformers ?? {}).some((list) => list?.length)) notHere('typescript', 'the option "transformers"');
  const target = word(compilerOptions.target, TARGETS) ?? 'es5';
  const module = word(compilerOptions.module, MODULES) ?? (target === 'es5' || target === 'es3' ? 'commonjs' : 'es2015');
  const jsx = word(compilerOptions.jsx, JSX);
  const file = fileName ?? (jsx ? 'module.tsx' : 'module.ts');
  const ending = /\.[cm]?[jt]sx?$/.exec(file)?.[0] ?? '.ts';
  const format = { commonjs: 'cjs', amd: 'amd', umd: 'umd', system: null }[module] ?? (module === 'system' ? notHere('typescript', 'the module kind "System"') : /^node/.test(module) && !ending.startsWith('.m') ? 'cjs' : 'esm');
  const { experimentalDecorators, emitDecoratorMetadata, useDefineForClassFields, verbatimModuleSyntax, strictNullChecks, strict, preserveValueImports, importsNotUsedAsValues, jsxFactory, jsxFragmentFactory, jsxImportSource } = compilerOptions;
  const raw = { target, experimentalDecorators, emitDecoratorMetadata, useDefineForClassFields, verbatimModuleSyntax, strictNullChecks, strict, preserveValueImports, importsNotUsedAsValues, jsxFactory, jsxFragmentFactory, jsxImportSource, jsx: jsx === 'react-native' ? 'preserve' : jsx ?? 'preserve' };
  const args = ['--format', format, `--target=${YEARS[target] ?? target}`, '--tsconfig-raw', JSON.stringify({ compilerOptions: raw }), '--no-keep-names', ...(raw.jsx === 'preserve' ? ['--jsx', 'preserve'] : [])];
  const inlined = given(compilerOptions.inlineSourceMap);
  const short = path.posix.basename(file.replaceAll('\\', '/'));
  const out = short.replace(/\.([cm]?)[jt]sx?$/, (all, kind) => `.${kind}js${raw.jsx === 'preserve' && /x$/.test(all) ? 'x' : ''}`);
  return {
    text,
    how: { name: `input${ending}`, args, map: inlined || given(compilerOptions.sourceMap), shown: file },
    finish(made) {
      const diagnostics = made.errors.map(({ message, line, column }) => ({ category: 1, code: 0, messageText: message, file: { fileName: file, text }, start: line === undefined ? undefined : text.split('\n').slice(0, line - 1).reduce((n, one) => n + one.length + 1, 0) + column, length: line === undefined ? undefined : 1, source: 'rkp' }));
      if (diagnostics.length) {
        // (TypeScript writes something for a text that is none. Without the messages nobody would hear of it.)
        if (!reportDiagnostics) throw syntaxError(made.errors[0].message, file, made.errors[0].line, made.errors[0].column, diagnostics[0].start);
        return { outputText: '', diagnostics, sourceMapText: undefined };
      }
      const result = { outputText: `${made.code}\n`, diagnostics, sourceMapText: undefined };
      if (made.map) {
        const map = { version: 3, file: out, sourceRoot: compilerOptions.sourceRoot ?? '', sources: [short], names: made.map.names, mappings: made.map.mappings, ...(compilerOptions.inlineSources && { sourcesContent: [text] }) };
        result.outputText += inlined ? `//# sourceMappingURL=data:application/json;base64,${Buffer.from(JSON.stringify(map)).toString('base64')}` : `//# sourceMappingURL=${out}.map`;
        if (!inlined) result.sourceMapText = JSON.stringify(map);
      }
      return result;
    },
  };
}

export const typescript = { transpileModule: (text, options) => waited(transpiled(text, options)) };

// ---- Oxc ----------------------------------------------------------------------------------------

function oxcMinify(file, text, options) {
  const part = (value) => (value && typeof value === 'object' ? value : {});
  options = part(options);
  const [compress, mangle, codegen] = [part(options.compress), part(options.mangle), part(options.codegen)];
  const ending = options.module === true ? '.mjs' : /\.[cm]js$/.exec(file)?.[0] ?? '.js';
  const args = ['--no-tsconfig', '--inline-script'];
  if (options.codegen !== false && codegen.removeWhitespace !== false) args.push('--minify-whitespace');
  if (options.mangle !== false) args.push('--minify-identifiers');
  if (options.compress !== false) {
    args.push('--minify-syntax');
    if (compress.dropDebugger !== false) args.push('--drop', 'debugger');
    if (compress.dropConsole) args.push('--drop', 'console');
    if (compress.target) args.push('--minify-target', [].concat(compress.target).join());
    if (compress.dropLabels?.length) leftOut('oxc-minify', 'compress.dropLabels');
  }
  const named = [mangle.keepNames, compress.keepNames].some((keep) => keep === true || keep?.function || keep?.class);
  args.push(named ? '--keep-names' : '--no-keep-names');
  if (options.mangle !== false && (mangle.toplevel ?? ending === '.mjs')) args.push('--top-level');
  for (const name of mangle.reserved ?? []) args.push('--keep-name', name);
  if (codegen.asciiOnly) args.push('--charset', 'ascii');
  if (options.mangleProps) leftOut('oxc-minify', 'mangleProps');
  const where = codegen.legalComments ?? 'none';
  if (where !== 'none') args.push('--legal-comments', 'external');
  return {
    text,
    how: { name: `input${ending}`, args, map: options.sourcemap === true },
    finish(made) {
      if (made.errors.length) {
        const errors = made.errors.map(({ message, line, column }) => {
          const start = line === undefined ? 0 : text.split('\n').slice(0, line - 1).reduce((n, one) => n + one.length + 1, 0) + column;
          return { severity: 'Error', message, labels: line === undefined ? [] : [{ message: null, start, end: start + 1 }], helpMessage: null, codeframe: line === undefined ? null : `\n${swcError({ message, line, col: column }, text, file).message}` };
        });
        return { code: '', errors, legalComments: [] };
      }
      const apart = where === 'external' || typeof where === 'object';
      const { code, map } = withComments(text, made, apart ? [] : made.comments);
      return {
        code: typeof where === 'object' && made.comments.length ? `${code}\n/*! For license information please see ${where.linked} */` : code,
        errors: [], legalComments: apart ? made.comments : [],
        ...(map && { map: { mappings: map.mappings, names: map.names, sources: [file], version: 3, sourcesContent: [text] } }),
      };
    },
  };
}

export const oxc = {
  minify: async (file, text, options) => awaited(oxcMinify(file, text, options)),
  minifySync: (file, text, options) => waited(oxcMinify(file, text, options)),
};

// ---- Pack's own ---------------------------------------------------------------------------------

/** `rkp.transform({ code, … })`: `args` is the command line that the package made of the options. */
function own({ code, file = 'input.js', sourcemap, sourcesContent }, args) {
  const short = path.basename(file);
  return {
    text: code,
    how: { name: /\.\w+$/.test(short) ? `input${/(\.module)?\.\w+$/.exec(short)[0]}` : 'input.js', args, map: given(sourcemap), shown: file },
    finish(made) {
      const place = ({ message, line, column }) => `${file}${line === undefined ? '' : `:${line}:${column + 1}`}: ${message}`;
      const warnings = made.warnings.map(place);
      if (made.errors.length) return { errors: made.errors.map(place), warnings };
      const result = { code: made.code && `${made.code}\n`, warnings };
      if (made.map) {
        const map = { version: 3, sources: [file], ...(sourcesContent !== false && { sourcesContent: [code] }), names: made.map.names, mappings: made.map.mappings };
        if (sourcemap === 'inline') result.code += short.endsWith('.css') ? `/*# sourceMappingURL=${inline(map)} */\n` : `//# sourceMappingURL=${inline(map)}\n`;
        else result.map = JSON.stringify(map);
      }
      return result;
    },
  };
}
export const pack = { transform: async (options, args) => awaited(own(options, args)), transformSync: (options, args) => waited(own(options, args)) };

// ---- csso ---------------------------------------------------------------------------------------

function cssoMinify(text, options = {}) {
  if (options.usage) leftOut('csso', 'usage');
  const file = options.filename || '<unknown>';
  const { comments = 'exclamation' } = options;
  // A comment that begins with `!`, and not one in a string.
  const found = [...text.matchAll(/"(?:\\[^]|[^"\\])*"|'(?:\\[^]|[^'\\])*'|\/\*[^]*?\*\//g)].map(([one]) => one).filter((one) => one.startsWith('/*!'));
  const kept = !comments || comments === 'none' ? [] : comments === 'first-exclamation' ? found.slice(0, 1) : found;
  return {
    text,
    how: { name: 'input.css', args: ['--minify'], map: given(options.sourceMap) },
    finish(made) {
      if (made.errors.length) throw Object.assign(new SyntaxError(made.errors[0].message), { line: made.errors[0].line, column: made.errors[0].column });
      const { map } = made;
      // (Those stay where they are in what the program writes.)
      const left = [...kept];
      const code = made.code.replace(/("(?:\\[^]|[^"\\])*"|'(?:\\[^]|[^'\\])*')|\/\*[^]*?\*\/\n?/g, (all, string) => string ?? (left[0] === all.trim() ? (left.shift(), all) : ''));
      if (!map) return { css: code, map: null };
      const json = { version: 3, sources: [file], names: map.names, mappings: map.mappings, file, sourcesContent: [text] };
      return { css: code, map: { toJSON: () => json, toString: () => JSON.stringify(json) } };
    },
  };
}

export const csso = { minify: (text, options) => waited(cssoMinify(String(text), options)) };
