// The functions of tools that take a text and give one back, answered by Pack: `rkp.minify('terser', code, options)`, `rkp.transform('swc', code, options)`.
// Each text is a program of its own: the program reads it from standard input, as `rkp bundle --stdin FILE --no-bundle` does, and writes to a folder
// that lives as long as that takes. An option that says how the work is done changes nothing here; one that says what may change is kept to.
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

// ---- the program --------------------------------------------------------------------------------

/** A folder for the answer to one text, and the command that writes it there. `name` says what kind of text it is. */
function job(text, { name = 'input.js', args = [], map = false }) {
  const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'rathkit-text-')));
  const command = ['bundle', '--stdin', `out=${path.join(dir, name)}`, '--no-bundle', '--no-config', '--no-env-files', '--outdir', path.join(dir, 'out'), ...(map ? ['--sourcemap=external'] : []), ...args];
  const settings = { cwd: dir, env: { ...process.env, RATHKIT_APP: '', RATHKIT_MAP_BASE: dir, NODE_ENV: process.env.NODE_ENV ?? 'production' } };
  const end = (status, said) => {
    try {
      const messages = [...said.matchAll(/^(?:(.+?):(\d+):(\d+): )?(error|warning): (.*)$/gm)].map(([, file, line, column, kind, message]) => ({ kind, message, line: file && Number(line), column: file && Number(column) - 1 }));
      const errors = messages.filter(({ kind }) => kind === 'error');
      if (status !== 0) return { errors: errors.length ? errors : [{ message: said.trim() || 'rkp ended without a word' }], warnings: [] };
      const read = (ending) => { const file = path.join(dir, 'out', ending); return fs.existsSync(file) ? fs.readFileSync(file, 'utf8') : undefined; };
      const own = fs.existsSync(path.join(dir, 'out', 'out.js')) || !/css$/.test(name) ? 'out.js' : 'out.css';
      const found = read(own) ?? '';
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

/** Which comments the option `comments` keeps, or null for none. */
function keeping(comments, tool) {
  if (!comments) return null;
  if (typeof comments === 'string' && /^\/.*\/[a-zA-Z]*$/.test(comments)) comments = new RegExp(comments.slice(1, comments.lastIndexOf('/')), comments.slice(comments.lastIndexOf('/') + 1));
  const parts = (comment) => ({ type: comment.startsWith('//') ? 'comment1' : 'comment2', value: comment.startsWith('//') ? comment.slice(2) : comment.slice(2, -2), pos: 0, line: 1, col: 0 });
  if (comments instanceof RegExp) return (comment) => comments.test(parts(comment).value);
  if (typeof comments === 'function') return (comment) => comments({}, parts(comment));
  if (comments === 'some') return (comment) => (tool === 'terser' ? /@preserve|@copyright|@lic|@cc_on|^\**!/i : /@preserve|@license|@cc_on/i).test(comment.slice(2)) && (tool === 'terser' || comment.startsWith('/*'));
  return () => true;
}

/** A call of `minify` of either: the text to read, how, and what to make of the answer. */
function squeezed(tool, files, options = {}) {
  const KNOWN = tool === 'terser' ? TERSER : UGLIFY;
  const unknown = (part, value) => { for (const key of Object.keys(value && typeof value === 'object' ? value : {})) if (!KNOWN[part].has(key)) throw new DefaultsError(`\`${key}\` is not a supported option`); };
  options = { ...options };
  unknown('', options);
  if (options.format && options.output) throw new Error('Please only specify either output or format option, preferrably format.');
  const part = (value) => (value && typeof value === 'object' ? value : {});
  const [compress, mangle, format, parse, map] = [part(options.compress), part(options.mangle), part(options.format ?? options.output), part(options.parse), part(options.sourceMap)];
  for (const [name, value] of Object.entries({ compress, mangle, format, parse, sourceMap: map })) unknown(name, value);
  const rewriting = options.compress !== false;
  const naming = options.mangle !== false;
  const module = options.module === true || (tool === 'terser' && (compress.module || parse.module || mangle.module));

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
  if (format.ascii_only) args.push('--charset=ascii');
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
