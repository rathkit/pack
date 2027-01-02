// esbuild's functions, answered by Pack: for `rkp('esbuild', options)` of the npm package, and for Angular's builder under `rkp exec` (see angular.mjs).
// A build is a program that writes to a folder of its own. With plugins it talks to a copy of the plugin host in this process (as those of an app do,
// see app.mjs), so the plugins stay the objects they are. The files come back in memory, in the shape of esbuild's result, and are written from here.
import { spawn, spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';

const HOSTED = Symbol.for('rathkit.hosted-builds');
const BUILDS = Symbol.for('rathkit.builds');
const host = new URL('./host.mjs', import.meta.url).href;
const posix = (file) => file.split(path.sep).join('/');
/** A path by the real names of its folders, which are those the program uses: a link, and a short name of Windows (`RUNNER~1`), is another name for one. */
function realOf(file) {
  try { return fs.realpathSync.native(file); } catch { /* (It is not there yet: its folder may be.) */ }
  const above = path.dirname(file);
  return above === file ? file : path.join(realOf(above), path.basename(file));
}
const plural = (n, word) => `${n} ${word}${n === 1 ? '' : 's'}`;

// ---- messages ---------------------------------------------------------------------------------

/** What esbuild throws when a build or a transform fails. */
function failure(what, errors, warnings) {
  const lines = errors.map((e) => `${e.location ? `${e.location.file}:${e.location.line}:${e.location.column}: ERROR` : 'error'}: ${e.pluginName ? `[plugin: ${e.pluginName}] ` : ''}${e.text}`);
  return Object.assign(new Error(`${what} failed with ${plural(errors.length, 'error')}:\n${lines.join('\n')}`), { errors, warnings });
}
const placeOf = (given) => (given ? { file: '', namespace: 'file', line: 1, column: 0, length: 0, lineText: '', suggestion: '', ...given } : null);
export const messageOf = (given, plugin = '') => ({ id: given.id ?? '', pluginName: given.pluginName || plugin, text: given.text ?? '', location: placeOf(given.location), notes: (given.notes ?? []).map((note) => ({ text: note.text ?? '', location: placeOf(note.location) })), detail: given.detail });

/** The messages of one kind in what the program printed. `textOf(file)` is the text of a source, for the line a message is about. */
function printed(text, kind, textOf) {
  return text.split(/\r?\n/).flatMap((line) => {
    const found = /^(?:(.*?):(\d+):(\d+): |(.*?): )?(error|warning): (.*)$/.exec(line);
    if (!found || found[5] !== kind) return [];
    const [, where, row, column, only, , said] = found;
    const file = where && posix(where);
    if (!file) return [messageOf({ text: only ? `${said} (${only})` : said })];
    const lineText = textOf?.(file)?.split(/\r?\n/)[row - 1] ?? '';
    const location = { file, namespace: '', line: Number(row), column: Number(column) - 1, lineText };
    // The words of esbuild, for what programs look for in them.
    const missing = /^Cannot find '(.*?)' from /.exec(said);
    if (missing) {
      const [, name] = missing;
      const quoted = [`"${name}"`, `'${name}'`].find((one) => lineText.includes(one, location.column));
      if (quoted) Object.assign(location, { column: lineText.indexOf(quoted, location.column), length: quoted.length });
      const notes = /^[./]/.test(name) ? [] : [{ text: `You can mark the path "${name}" as external to exclude it from the bundle, which will remove this error and leave the unresolved path in the bundle.` }];
      return [messageOf({ text: `Could not resolve "${name}"`, location, notes })];
    }
    const token = /^Unexpected token `(.*)`$/.exec(said);
    if (token) return [messageOf({ text: `Unexpected ${JSON.stringify(token[1])}`, location: { ...location, length: lineText.startsWith(token[1], location.column) ? token[1].length : 0 } })];
    return [messageOf({ text: said, location })];
  });
}

/** `formatMessages` of esbuild: a text for each message. */
function textsOf(messages, { kind = 'error', color = false } = {}) {
  const c = (code) => (color ? `\x1b[${code}m` : '');
  const [icon, label, tone] = kind === 'warning' ? ['▲', 'WARNING', 33] : [process.platform === 'win32' ? 'X' : '✘', 'ERROR', 31];
  const inside = kind === 'warning' ? '43;30' : '41;97';
  const around = kind === 'warning' ? '43;33' : '41;31';
  const place = (at) => {
    if (!at) return '';
    const { file, line, column, length, lineText, suggestion } = placeOf(at);
    const row = lineText.split(/\r?\n/)[0];
    // (Columns are bytes; what is before the place is put back as it is, tabs as two spaces.)
    const bytes = Buffer.from(row);
    const wide = (part) => part.toString('utf8').replace(/\t/g, '  ');
    const [before, marked, after] = [wide(bytes.subarray(0, column)), wide(bytes.subarray(column, column + length)), wide(bytes.subarray(column + length))];
    const number = `      ${line}`;
    const empty = ' '.repeat(number.length);
    const mark = marked.length > 1 ? '~'.repeat(marked.length) : '^';
    const pad = ' '.repeat(before.length);
    const lines = [`${c(37)}${number} │ ${before}${c(32)}${marked}${c(37)}${after}`];
    if (suggestion) lines.push(`${empty} │ ${pad}${c(32)}${mark}${c(37)}`, `${empty} ╵ ${pad}${c(32)}${suggestion}${c(0)}`);
    else lines.push(`${empty} ╵ ${pad}${c(32)}${mark}${c(0)}`);
    return `\n    ${file}:${line}:${column}:\n${lines.join('\n')}\n`;
  };
  return messages.map((given) => {
    const message = messageOf(given);
    const plugin = message.pluginName ? ` ${c(1)}${c(35)}[plugin ${message.pluginName}]${c(0)}` : '';
    // (A note stands apart from a place before it.)
    const notes = message.notes.map((note, i, all) => `${i === 0 || all[i - 1].location || all[i - 1].text.includes('\n') ? '\n' : ''}  ${note.text}\n${place(note.location)}`).join('');
    return `${c(tone)}${icon} ${c(around)}[${c(inside)}${label}${c(around)}]${c(0)} ${c(1)}${message.text}${c(0)}${plugin}\n${place(message.location)}${notes}\n`;
  });
}

const sizeOf = (bytes) => (bytes < 1024 ? `${bytes}b ` : bytes < 1024 * 1024 ? `${(bytes / 1024).toFixed(1)}kb` : `${(bytes / 1024 / 1024).toFixed(1)}mb`);

/** `analyzeMetafile` of esbuild: which inputs make up each output. */
function analysis(given, { color = false, verbose = false } = {}) {
  const meta = typeof given === 'string' ? JSON.parse(given) : given;
  const c = (code) => (color ? `\x1b[${code}m` : '');
  const byName = ([a], [b]) => (a < b ? -1 : a > b ? 1 : 0);
  const outputs = Object.entries(meta.outputs).filter(([name]) => !name.endsWith('.map')).sort((a, b) => b[1].bytes - a[1].bytes || byName(a, b));
  const rows = [];
  for (const [name, output] of outputs) {
    rows.push({ top: true, name, size: sizeOf(output.bytes), share: '100.0%' });
    const inputs = Object.entries(output.inputs).filter(([, { bytesInOutput }]) => bytesInOutput > 0).sort((a, b) => b[1].bytesInOutput - a[1].bytesInOutput || byName(a, b));
    // How an entry of the output leads to an input, for `verbose`.
    const from = new Map();
    for (const list = output.entryPoint ? [output.entryPoint] : []; list.length; ) {
      const file = list.shift();
      for (const { path: to, external } of meta.inputs[file]?.imports ?? []) if (!external && !from.has(to) && to !== output.entryPoint) from.set(to, file), list.push(to);
    }
    inputs.forEach(([file, { bytesInOutput }], at) => {
      const last = at === inputs.length - 1;
      const way = [];
      if (verbose) for (let up = from.get(file); up !== undefined; up = from.get(up)) way.push(up);
      rows.push({ name: file, last, size: sizeOf(bytesInOutput), share: `${((bytesInOutput / output.bytes) * 100).toFixed(1)}%`, way });
    });
  }
  const long = Math.max(0, ...rows.map((row) => row.name.length + (row.top ? 0 : 3)));
  const sizes = Math.max(0, ...rows.map((row) => row.size.length));
  const shares = Math.max(0, ...rows.map((row) => row.share.length));
  const fill = (n) => ` ${c(37)}${verbose ? '─'.repeat(n) : ' '.repeat(n - 1)}${c(0)} `;
  let text = '';
  for (const row of rows) {
    const size = row.size.trimEnd();
    const gap1 = long - row.name.length - (row.top ? 0 : 3) + sizes - row.size.length + 1;
    const gap2 = shares - row.share.length + (row.size.length - size.length) + 1;
    const bold = row.top ? c(1) : '';
    text += `${row.top ? '\n  ' : `   ${row.last ? '└' : '├'} `}${bold}${row.name}${c(0)}${fill(gap1)}${bold}${size}${c(0)}${fill(gap2)}${bold}${row.share}${c(0)}\n`;
    (row.way ?? []).forEach((file, at) => { text += `   ${row.last ? ' ' : '│'}  ${' '.repeat(at * 3)}└ ${file}\n`; });
  }
  return text;
}

// ---- options ----------------------------------------------------------------------------------

const BOTH = ['sourcemap', 'legalComments', 'sourceRoot', 'sourcesContent', 'format', 'globalName', 'target', 'supported', 'platform', 'mangleProps', 'reserveProps', 'mangleQuoted', 'mangleCache', 'drop', 'dropLabels', 'minify', 'minifyWhitespace', 'minifyIdentifiers', 'minifySyntax', 'lineLimit', 'charset', 'treeShaking', 'ignoreAnnotations', 'jsx', 'jsxFactory', 'jsxFragment', 'jsxImportSource', 'jsxDev', 'jsxSideEffects', 'define', 'pure', 'keepNames', 'absPaths', 'color', 'logLevel', 'logLimit', 'logOverride', 'logStyle', 'tsconfigRaw', 'loader', 'banner', 'footer'];
const KNOWN = {
  build: new Set([...BOTH, 'bundle', 'splitting', 'preserveSymlinks', 'outfile', 'metafile', 'outdir', 'outbase', 'external', 'packages', 'alias', 'resolveExtensions', 'mainFields', 'conditions', 'write', 'allowOverwrite', 'tsconfig', 'outExtension', 'publicPath', 'entryNames', 'chunkNames', 'assetNames', 'inject', 'entryPoints', 'stdin', 'plugins', 'absWorkingDir', 'nodePaths']),
  transform: new Set([...BOTH, 'sourcefile']),
};
/** Options that would change the output, and that Pack does not carry out. */
const WITHOUT = ['mangleProps', 'mangleCache', 'ignoreAnnotations', 'jsxSideEffects', 'nodePaths', 'absPaths'];

function checkNames(options, call, known) {
  for (const key of Object.keys(options)) if (options[key] !== undefined && !known.has(key)) throw new Error(`Invalid option in ${call}() call: "${key}"`);
}
const unknownToPack = (options) => WITHOUT.filter((key) => options[key] !== undefined && options[key] !== false && !(Array.isArray(options[key]) && !options[key].length)).map((key) => messageOf({ id: 'option-of-esbuild', text: `The option "${key}" has no effect with Pack` }));

const SHEETS = new Set(['.css', '.scss', '.sass', '.less', '.styl', '.stylus', '.pcss']);
const STDIN = '.rkstdin';

/** The entries, where their files go, and which are built together. */
function planOf(options, sheets = false) {
  // (`given` is the folder as the caller names it, for what the caller gets.)
  const given = path.resolve(options.absWorkingDir ?? '.');
  const root = realOf(given);
  const { stdin } = options;
  const points = Array.isArray(options.entryPoints) ? options.entryPoints : Object.entries(options.entryPoints ?? {}).map(([out, file]) => ({ in: file, out }));
  const list = points.flatMap((entry) => (typeof entry !== 'string' ? [{ ...entry }] : /\*/.test(entry) && !fs.existsSync(path.resolve(root, entry)) ? fs.globSync(entry, { cwd: root }).sort().map((file) => ({ in: posix(file) })) : [{ in: entry }]));
  const entries = list.map((entry) => {
    const file = path.resolve(root, entry.in);
    return { ...entry, file: path.join(realOf(path.dirname(file)), path.basename(file)) };
  });
  if (stdin) {
    // The text has a name of its own on the way, with an ending that no option for other files is about. In what comes back it has the name that was given.
    const loader = !stdin.loader || stdin.loader === 'default' ? 'js' : stdin.loader;
    const file = path.join(realOf(path.resolve(root, stdin.resolveDir ?? '.')), `__stdin__${STDIN}`);
    entries.push({ in: file, file, out: 'stdin', text: typeof stdin.contents === 'string' ? stdin.contents : Buffer.from(stdin.contents ?? '').toString('utf8'), named: !stdin.sourcefile ? '<stdin>' : stdin.resolveDir ? posix(path.relative(root, path.resolve(realOf(path.resolve(root, stdin.resolveDir)), stdin.sourcefile))) : stdin.sourcefile, loader });
  }
  const wrong = (text) => { throw failure('Build', [messageOf({ text, location: null })], []); };
  if (!options.outdir && !options.outfile && entries.length > 1) wrong('Must use "outdir" when there are multiple input files');
  if (options.outdir && options.outfile) wrong('Cannot use both "outfile" and "outdir"');
  if (options.outfile && entries.length > 1) wrong('Must use "outdir" when there are multiple input files');
  const bundle = options.bundle === true;
  const format = options.format ?? (bundle ? { node: 'cjs', neutral: 'esm' }[options.platform] ?? 'iife' : undefined);
  if (options.splitting && format !== 'esm' && !options[MORE]?.scripts) wrong('Splitting currently only works with the "esm" format');
  const outdir = path.resolve(given, options.outfile ? path.dirname(options.outfile) : options.outdir ?? '.');
  // The folder that the names of the files start from.
  const own = entries.filter((entry) => entry.out === undefined);
  const base = options.outbase !== undefined ? realOf(path.resolve(root, options.outbase)) : own.map((entry) => path.dirname(entry.file)).reduce((a, b) => {
    if (a === undefined) return b;
    const [one, two] = [a.split(path.sep), b.split(path.sep)];
    const at = one.findIndex((part, i) => part !== two[i]);
    return (at < 0 ? one : one.slice(0, at)).join(path.sep) || path.sep;
  }, undefined);
  for (const entry of entries) {
    const ending = path.extname(entry.in).toLowerCase();
    // (`sheets`: a plugin makes them of names that do not say so.)
    entry.sheet = sheets || (entry.loader ?? options.loader?.[ending] ?? (SHEETS.has(ending) ? 'css' : 'js')).endsWith('css');
    if (options.outfile) entry.out = path.basename(options.outfile).replace(/\.[^.]+$/, '');
    else entry.out ??= posix(path.relative(base, entry.file)).replace(/\.[^./]+$/, '').split('/').map((part) => (part === '..' ? '_.._' : part)).join('/');
  }
  const split = options.splitting || (!bundle && format !== 'iife');
  const typed = entries.filter((entry) => entry.text !== undefined);
  const files = entries.filter((entry) => entry.text === undefined);
  const programs = split && options.splitting ? [entries] : split ? [files, typed].filter((some) => some.length) : entries.map((entry) => [entry]);
  return { options, given, root, entries, outdir, bundle, format, split, programs, toOutput: !options.outdir && !options.outfile };
}

/** The command line of one program of a plan. */
function commandOf(plan, entries, dir, metafile) {
  const { options, bundle, format } = plan;
  const args = ['bundle'];
  const flag = (name, value) => value !== undefined && value !== null && args.push(name, String(value));
  const each = (name, values) => (values ?? []).forEach((value) => args.push(name, String(value)));
  // `[dir]` is a part of the entry's name here.
  let names = options.outfile ? '[name]' : options.entryNames ?? '[dir]/[name]';
  const alone = entries.length === 1;
  for (const entry of entries) {
    const [folder, name] = [path.posix.dirname(entry.out), path.posix.basename(entry.out)];
    let out = entry.out;
    if (!names.includes('[dir]/[name]')) {
      out = name;
      if (alone) names = names.replace('[dir]', folder === '.' ? '' : folder).replace(/^\/|\/(?=\/)/g, '');
    }
    args.push(...(entry.text === undefined ? [`${out}=${entry.in}`] : ['--stdin', `${out}=${entry.in}`]));
  }
  names = names.replace('[dir]/[name]', '[name]').replace('[dir]', '');
  args.push('--outdir', path.join(dir, 'out'), `--metafile=${metafile}`, '--no-env-files', '--entry-names', names.replace(/^\.?\//, ''));
  if (!bundle) args.push('--no-bundle');
  if (plan.split && !(alone && !options.splitting)) args.push('--splitting');
  flag('--format', format ?? 'esm');
  if (options.platform !== 'node' && bundle) args.push('--platform-browser');
  if (options.minify || options.minifyWhitespace) args.push('--minify-whitespace');
  if (options.minify || options.minifyIdentifiers) args.push('--minify-identifiers');
  if (options.minify || options.minifySyntax) args.push('--minify-syntax');
  args.push(options.keepNames ? '--keep-names' : '--no-keep-names');
  // (What esbuild does unless it is told not to: a file that is read right with any encoding, and in a page.)
  if (options.charset !== 'utf8') args.push('--charset=ascii');
  if ((options.platform ?? 'browser') === 'browser' && options.supported?.['inline-script'] !== false) args.push('--inline-script');
  if (options.treeShaking === false) args.push('--no-treeshake');
  // (The comment that names a map, and a map in the file, are written here: see `filesOf`.)
  if (options.sourcemap) args.push('--sourcemap=external');
  if (options.sourcesContent === false) args.push('--no-sources-content');
  if (options[MORE]?.args.length) args.push(...options[MORE].args);
  else args.push(`--target=${[].concat(options.target ?? 'esnext').join(',') || 'esnext'}`);
  for (const [name, value] of Object.entries(options.supported ?? {})) if (name !== 'inline-script') args.push(`--supported:${name}=${value}`);
  if (bundle) {
    each('--external', options.external);
    each('--condition', options.conditions);
    each('--main-field', options.mainFields);
    flag('--packages', options.packages);
    for (const [key, value] of Object.entries(options.alias ?? {})) args.push('--alias', `${key}=${value}`);
  }
  each('--inject', options.inject);
  each('--drop', options.drop);
  if (options.dropLabels?.length) args.push(`--drop-labels=${options.dropLabels.join()}`);
  (options.pure ?? []).forEach((name) => args.push(`--pure:${name}`));
  const define = { ...options.define };
  if ((options.platform ?? 'browser') === 'browser' && !('process.env.NODE_ENV' in define) && !('process.env' in define) && !('process' in define) && !plan.transform) {
    const whole = options.minify || (options.minifyWhitespace && options.minifyIdentifiers && options.minifySyntax);
    define['process.env.NODE_ENV'] = whole ? '"production"' : '"development"';
  }
  for (const [key, value] of Object.entries(define)) args.push('--define', `${key}=${value}`);
  const loaders = typeof options.loader === 'object' ? { ...options.loader } : {};
  for (const entry of entries) if (entry.loader) loaders[STDIN] = entry.loader;
  for (const [key, value] of Object.entries(loaders)) args.push('--loader', `${key}=${value}`);
  for (const [name, texts] of [['banner', options.banner], ['footer', options.footer]]) {
    for (const [kind, text] of Object.entries(typeof texts === 'string' ? { [entries[0].sheet ? 'css' : 'js']: texts } : texts ?? {})) args.push(`--${name}:${kind}=${text}`);
  }
  flag('--chunk-names', options.chunkNames);
  flag('--asset-names', options.assetNames && (options.assetNames.includes('[ext]') ? options.assetNames : `${options.assetNames}.[ext]`));
  flag('--public-path', options.publicPath);
  flag('--global-name', options.globalName);
  // (Comments that stay where they are: at the end of the file is as near as Pack has.)
  flag('--legal-comments', options.legalComments === 'inline' ? 'eof' : options.legalComments ?? 'eof');
  const ending = options.outfile && path.extname(options.outfile);
  const extensions = { ...options.outExtension, ...(ending && !/^\.(?:js|css)$/.test(ending) && { [entries[0].sheet ? '.css' : '.js']: ending }) };
  for (const [from, to] of Object.entries(extensions)) args.push(`--out-extension:${from}=${to}`);
  if (options.resolveExtensions?.length) args.push('--resolve-extensions', options.resolveExtensions.join(','));
  if (options.preserveSymlinks) args.push('--preserve-symlinks');
  if (options.tsconfigRaw !== undefined) args.push('--tsconfig-raw', typeof options.tsconfigRaw === 'string' ? options.tsconfigRaw : JSON.stringify(options.tsconfigRaw));
  else if (plan.transform) args.push('--no-tsconfig');
  flag('--tsconfig', options.tsconfig);
  flag('--jsx', options.jsx === 'transform' ? 'classic' : options.jsx);
  if (options.jsxDev) args.push('--jsx-dev');
  flag('--jsx-import-source', options.jsxImportSource);
  flag('--jsx-factory', options.jsxFactory);
  flag('--jsx-fragment', options.jsxFragment);
  return args;
}

/** What else is said to Pack for another tool whose options came as those of esbuild (see bun.mjs). */
export const PLACE = Symbol('the place of');
/** `args`: more of the command line; `config`: what the plugin host gets beside plugins; `scripts`: files that are split are plain scripts too. */
export const MORE = Symbol('more');
const environmentOf = (plan, more) => ({ ...process.env, RATHKIT_APP: '', RATHKIT_HASHES: 'capitals', RATHKIT_PLACE_OF: 'esbuild', ...plan.options[PLACE], RATHKIT_MAP_BASE: realOf(plan.outdir), ...more });

// ---- results ----------------------------------------------------------------------------------

const allFiles = (dir) => (fs.existsSync(dir) ? fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => (entry.isDirectory() ? allFiles(path.join(dir, entry.name)) : [path.join(dir, entry.name)])) : []);

function outputFile(name, contents) {
  let hash;
  return { path: name, contents, get hash() { return (hash ??= crypto.createHash('sha256').update(contents).digest('base64url').slice(0, 11)); }, get text() { return Buffer.from(contents.buffer, contents.byteOffset, contents.byteLength).toString('utf8'); } };
}

/** The names a text from standard input has on the way, each with the one it was given. */
const renamed = (plan) => plan.entries.filter((entry) => entry.named !== undefined).flatMap((entry) => [[posix(entry.file), entry.named], [posix(path.relative(plan.root, entry.file)), entry.named]]);

/** What a program wrote to `dir`, as the files and the metafile of a build into `plan.outdir`. */
function filesOf(plan, entries, dir, metafile) {
  const { options, given, root, outdir } = plan;
  const meta = JSON.parse(fs.readFileSync(metafile, 'utf8'));
  const from = path.join(dir, 'out');
  // (A build before this one may have left files.)
  const made = new Set(Object.keys(meta.outputs).map((name) => path.resolve(root, name)));
  // Pack writes a module beside a style sheet that is an entry. esbuild does not.
  const sheets = entries.every((entry) => entry.sheet);
  const beside = (name) => /\.js(?:\.map)?$/.test(name) && (sheets || entries.some((entry) => entry.sheet && posix(path.relative(from, name)).replace(/\.js(?:\.map)?$/, '') === entry.out));
  // In the order of the entries, with what they share after them and the style sheets last.
  const entryOf = new Map(Object.entries(meta.outputs).filter(([, output]) => output.entryPoint).map(([name, output]) => [path.resolve(root, name), path.resolve(root, output.entryPoint)]));
  const turn = (file) => {
    const name = file.replace(/\.map$/, '');
    const at = entries.findIndex((entry) => entry.file === entryOf.get(name));
    return (name.endsWith('.css') ? 2e6 : 0) + (at < 0 ? 1e6 : at);
  };
  const kept = allFiles(from).filter((file) => made.has(file) && !beside(file)).sort((a, b) => turn(a) - turn(b));
  const names = renamed(plan);
  const realOutdir = realOf(outdir);
  const sizes = new Map();
  const files = [];
  if (plan.toOutput && !entries[0].sheet && kept.some((file) => file.endsWith('.css'))) plan.sheets = Object.keys(meta.inputs).find((name) => /\.(?:css|scss|sass|less|styl|stylus|pcss)$/.test(name)) ?? 'a style sheet';
  const mode = options.sourcemap === true ? 'linked' : options.sourcemap;
  const maps = new Set(kept.filter((file) => file.endsWith('.map') && kept.includes(file.slice(0, -4))));
  for (const file of kept) {
    if (maps.has(file)) continue;
    const place = plan.toOutput && !/\.LEGAL\.txt$/.test(file) ? '<stdout>' : path.join(outdir, path.relative(from, file));
    let contents = fs.readFileSync(file);
    if (/\.(?:[cm]?js|css)$/.test(file) && contents.length && contents.at(-1) !== 10) contents = Buffer.concat([contents, Buffer.from('\n')]);
    if (maps.has(`${file}.map`)) {
      let map = fs.readFileSync(`${file}.map`);
      if (names.length || options.sourceRoot !== undefined) {
        const read = JSON.parse(map);
        read.sources = read.sources.map((source) => names.find(([name]) => posix(path.resolve(realOutdir, path.dirname(path.relative(from, file)), source)) === name)?.[1] ?? source);
        map = Buffer.from(JSON.stringify(options.sourceRoot === undefined ? read : { version: 3, sourceRoot: options.sourceRoot, ...read }));
      }
      const address = mode === 'linked' ? `${path.basename(place)}.map` : mode === 'inline' || mode === 'both' ? `data:application/json;base64,${map.toString('base64')}` : null;
      if (address) contents = Buffer.concat([contents, Buffer.from(`${file.endsWith('.css') ? `/*# sourceMappingURL=${address} */` : `//# sourceMappingURL=${address}`}\n`)]);
      if (mode !== 'inline') {
        files.push(outputFile(`${place}.map`, new Uint8Array(map)));
        sizes.set(`${file}.map`, map.length);
      }
    }
    sizes.set(file, contents.length);
    files.push(outputFile(place, new Uint8Array(contents)));
  }
  // (The metafile names the files from the working folder: those of the folder this build wrote to become those of the folder that was asked for.)
  const here = `${posix(path.relative(root, from))}/`;
  const place = (name) => (name.startsWith(here) ? (plan.toOutput ? '<stdout>' : posix(path.relative(given, path.join(outdir, name.slice(here.length))))) : name);
  const source = (name) => names.find(([one]) => one === name)?.[1] ?? name;
  const entry = sheets ? Object.values(meta.outputs).find((output) => output.entryPoint)?.entryPoint : undefined;
  meta.inputs = Object.fromEntries(Object.entries(meta.inputs).map(([name, input]) => [source(name), input]));
  meta.outputs = Object.fromEntries(Object.entries(meta.outputs).filter(([name]) => sizes.has(path.resolve(root, name))).map(([name, output]) => [place(name), {
    ...output,
    imports: output.imports.map((one) => (one.external ? one : { ...one, path: place(one.path) })),
    ...(output.cssBundle && { cssBundle: place(output.cssBundle) }),
    ...((output.entryPoint ?? (name.endsWith('.css') ? entry : undefined)) !== undefined && { entryPoint: source(output.entryPoint ?? entry) }),
    inputs: Object.fromEntries(Object.entries(output.inputs).map(([file, part]) => [source(file), part])),
    bytes: sizes.get(path.resolve(root, name)),
  }]));
  // The style sheet that belongs to a script.
  const sheet = (name) => name.replace(/\.[^./]+$/, '.css');
  for (const [name, output] of Object.entries(meta.outputs)) if (output.entryPoint && !name.endsWith('.css') && meta.outputs[sheet(name)]) output.cssBundle ??= sheet(name);
  return { files, meta };
}

/** A build without a place for its output is one file. */
function onlyOne(plan, files) {
  const sheet = plan.toOutput && !plan.entries[0]?.sheet && !plan.transform && files.some((file) => file.text.length && file.path === '<stdout>') && plan.sheets;
  return sheet ? [messageOf({ text: `Cannot import "${sheet}" into a JavaScript file without an output path configured` })] : [];
}

/** The answer of a build: its files, in memory or written. */
function resultOf(plan, parts) {
  const { options, root } = plan;
  const named = new Map();
  const lost = new Set();
  for (const file of parts.flatMap((part) => part.files)) {
    if (named.has(file.path) && !Buffer.from(named.get(file.path).contents).equals(Buffer.from(file.contents))) lost.add(file.path);
    named.set(file.path, file);
  }
  const files = [...named.values()];
  const clashes = [...lost].map((file) => messageOf({ text: `Two output files share the same path but have different contents: ${posix(path.relative(plan.given, file))}` }));
  const metafile = { inputs: Object.assign({}, ...parts.map((part) => part.meta.inputs)), outputs: Object.assign({}, ...parts.map((part) => part.meta.outputs)) };
  return { files, clashes, metafile, inputs: Object.keys(metafile.inputs).map((name) => path.resolve(root, name)) };
}

function writeFiles(plan, { files, inputs }) {
  const { options, given, toOutput } = plan;
  if (toOutput) return void files.filter((file) => file.path === '<stdout>').forEach((file) => process.stdout.write(file.contents));
  const read = new Set(inputs);
  const over = options.allowOverwrite ? [] : files.filter((file) => read.has(file.path));
  if (over.length) return over.map((file) => messageOf({ text: `Refusing to overwrite input file "${posix(path.relative(given, file.path))}" (use "allowOverwrite: true" to allow this)` }));
  for (const file of files) {
    fs.mkdirSync(path.dirname(file.path), { recursive: true });
    fs.writeFileSync(file.path, file.contents);
  }
}

/** The messages of a program, with the names and lines of the sources as the caller knows them. */
function saidBy(plan, text) {
  const names = renamed(plan);
  for (const [from, to] of names) text = text.replaceAll(from.split('/').join(path.sep), to).replaceAll(from, to);
  text = text.replace(/^(?:error: )?Entry point: Cannot find '(.*?)' from .*$/gm, (_, name) => `error: Could not resolve "${plan.entries.find((entry) => path.resolve(plan.root, name) === entry.file)?.in ?? name}"`);
  const typed = plan.entries.find((entry) => entry.text !== undefined);
  const textOf = (file) => {
    if (typed && file === typed.named) return typed.text;
    try { return fs.readFileSync(path.resolve(plan.root, file), 'utf8'); } catch { return undefined; }
  };
  // (What a file that was not found should have exported is no error of its own.)
  const errors = printed(text, 'error', textOf);
  const missing = errors.map((e) => /^Could not resolve "(.*)"$/.exec(e.text)?.[1]).filter(Boolean);
  return { errors: errors.filter((e) => !missing.some((name) => e.text.startsWith(`No matching export in '${name}'`))), warnings: printed(text, 'warning', textOf), text };
}

const LEVELS = ['verbose', 'debug', 'info', 'warning', 'error', 'silent'];
/** Prints what `logLevel` asks for, as esbuild does. */
function tell(options, usual, errors, warnings) {
  const level = LEVELS.indexOf(options.logLevel ?? usual);
  const color = options.color ?? (process.stderr.isTTY && !process.env.NO_COLOR);
  const most = options.logLimit === undefined ? 6 : options.logLimit || Infinity;
  const show = (list, kind) => list.length && process.stderr.write(`${textsOf(list.slice(0, most), { kind, color }).join('')}`);
  if (level <= 3) show(warnings, 'warning');
  if (level <= 4) show(errors, 'error');
}

// ---- programs ---------------------------------------------------------------------------------

/** Starts the program with `plugins` served to it from this process. `build()` is one build of it: what it said, and whether it went well. With `again` it stays for more. */
async function start(plan, args, plugins, again, typed) {
  const builds = (globalThis[HOSTED] ??= new Map());
  const key = String((globalThis[BUILDS] = (globalThis[BUILDS] ?? 0) + 1));
  const sockets = new Set();
  let server = null;
  let place = '';
  if (plugins.length) {
    const token = crypto.randomBytes(24).toString('hex');
    server = net.createServer({ noDelay: true }, (socket) => {
      sockets.add(socket);
      socket.on('error', () => {});
      socket.pause();
      const copy = `${key}-${sockets.size}`;
      builds.set(copy, { key, socket, token, object: { ...plan.options[MORE]?.config, plugins } });
      import(`${host}?build=${copy}`).catch((error) => { console.error(error); socket.destroy(); });
    });
    await new Promise((resolve, reject) => server.once('error', reject).listen(0, '127.0.0.1', resolve));
    place = `${server.address().port}:${token}`;
  }
  const child = spawn(process.env.RATHKIT_EXE, [...args, ...(again ? ['--watch'] : []), ...(plugins.length ? ['--config', 'rathkit:plugins'] : ['--no-config'])], {
    cwd: plan.root, stdio: [again || typed !== undefined ? 'pipe' : 'ignore', 'ignore', 'pipe'], env: environmentOf(plan, { RATHKIT_BUILD_HOST: place, RATHKIT_BUILD_WHEN_ASKED: again ? '1' : '' }),
  });
  let said = '';
  let over = null;
  let answer = null;
  const settle = (ok) => {
    if (!answer) return;
    const [now, text] = [answer, said];
    [answer, said] = [null, ''];
    now({ ok, said: text });
  };
  child.stderr.setEncoding('utf8').on('data', (text) => {
    said += text;
    const end = again && /^rkp:built (well|with errors)\r?\n/m.exec(said);
    if (!end) return;
    said = said.slice(0, end.index);
    settle(end[1] === 'well');
  });
  child.stdin?.on('error', () => {});
  if (typed !== undefined) child.stdin.end(typed);
  child.once('error', (error) => { said += `error: ${error.message}\n`; over = 1; settle(false); });
  child.once('close', (code) => {
    over = code ?? 1;
    server?.close();
    for (const socket of sockets) socket.destroy();
    for (const copy of builds.keys()) if (copy.startsWith(`${key}-`)) builds.delete(copy);
    settle(over === 0);
  });
  let first = true;
  return {
    build: () => new Promise((resolve) => {
      answer = resolve;
      if (over !== null) return settle(over === 0);
      if (!first) child.stdin.write('\n');
      first = false;
    }),
    alive: () => over === null,
    end: () => child.stdin?.end(),
    stop: () => child.kill(),
  };
}

/** Runs `task` for each of `list`, as many at a time as there are processors. */
async function each(list, task) {
  const results = [];
  let at = 0;
  await Promise.all(Array.from({ length: Math.min(list.length, os.availableParallelism()) }, async () => { while (at < list.length) { const i = at++; results[i] = await task(list[i], i); } }));
  return results;
}

/** esbuild's `context`: the plugins are set up once, and each `rebuild` is a build of the same programs. `self`: what plugins see as `build.esbuild`. */
export async function contextOf(given, { again = true, self, call = 'context', sheets = false } = {}) {
  const options = { ...given };
  const usual = 'warning';
  const fail = (errors, warnings = []) => {
    tell(options, usual, errors, warnings);
    return failure('Build', errors, warnings);
  };
  let errors = [];
  let warnings = [];
  const take = (own, result) => {
    errors.push(...(result?.errors ?? []).map((e) => messageOf(e, own.name)));
    warnings.push(...(result?.warnings ?? []).map((w) => messageOf(w, own.name)));
  };
  // What a hook reports is kept as it is: the program prints only its text.
  const heard = (own, cb) => async (args) => {
    const answer = await Promise.resolve().then(() => cb(args)).catch((error) => ({ errors: [{ text: String(error?.message ?? error), detail: error }] }));
    take(own, answer);
    return answer?.errors?.length ? { errors: [{ text: 'reported' }] } : answer && { ...answer, warnings: [] };
  };
  const hooks = [];
  try {
    checkNames(options, call, KNOWN.build);
    for (const plugin of options.plugins ?? []) {
      if (typeof plugin?.name !== 'string' || !plugin.name) throw new Error('Plugin at index 0 is missing a name');
      if (typeof plugin.setup !== 'function') throw new Error('Plugin is missing a setup function');
      const own = { name: plugin.name, start: [], end: [], dispose: [], resolve: [], load: [], build: null };
      hooks.push(own);
      await plugin.setup({
        initialOptions: options,
        esbuild: self,
        onStart: (cb) => void own.start.push(cb),
        onEnd: (cb) => void own.end.push(cb),
        onDispose: (cb) => void own.dispose.push(cb),
        onResolve: (filter, cb) => void own.resolve.push([filter, cb]),
        onLoad: (filter, cb) => void own.load.push([filter, cb]),
        resolve: (...args) => own.build.resolve(...args),
      });
    }
  } catch (error) {
    throw fail([messageOf({ text: error.message, detail: error }, hooks.at(-1)?.name)]);
  }
  const plugins = hooks.filter((own) => own.resolve.length || own.load.length || own.start.length || own.end.length).map((own) => ({
    name: own.name,
    setup(build) {
      own.build = build;
      for (const [filter, cb] of own.resolve) build.onResolve(filter, heard(own, cb));
      for (const [filter, cb] of own.load) build.onLoad(filter, heard(own, cb));
    },
  }));
  const unknown = unknownToPack(options);
  let plan;
  try { plan = planOf(options, sheets); } catch (error) { if (error.errors) tell(options, usual, error.errors, []); throw error; }
  const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'rathkit-build-')));
  const clean = () => fs.rmSync(dir, { recursive: true, force: true });
  process.once('exit', clean);
  const running = [];
  let inputs = [];
  let latest = [];
  let stopped = false;
  const buildAll = async () => {
    [errors, warnings] = [[], [...unknown]];
    stopped = false;
    const result = { errors, warnings, outputFiles: undefined, metafile: undefined, mangleCache: undefined };
    await Promise.all(hooks.flatMap((own) => own.start.map(async (cb) => {
      try { take(own, await cb()); } catch (error) { take(own, { errors: [{ text: String(error?.message ?? error), detail: error }] }); }
    })));
    if (!errors.length) {
      const parts = await each(plan.programs, async (entries, i) => {
        const place = path.join(dir, String(i));
        const metafile = path.join(place, 'meta.json');
        fs.mkdirSync(place, { recursive: true });
        const typed = entries.find((entry) => entry.text !== undefined);
        // (A program that is given its text, or compiles files one by one, does its work once.)
        if (!running[i]?.alive()) running[i] = await start(plan, commandOf(plan, entries, place, metafile), plugins, again && plan.bundle && !typed, typed?.text);
        const { ok, said } = await running[i].build();
        if (process.env.RATHKIT_PLUGIN_DEBUG) console.error(commandOf(plan, entries, place, metafile).join(' '), said);
        const heardNow = saidBy(plan, said);
        warnings.push(...heardNow.warnings);
        if (ok) return filesOf(plan, entries, place, metafile);
        errors.push(...heardNow.errors.filter((e) => !/\breported(?: \(|$)/.test(e.text) || !errors.length));
        if (!errors.length) errors.push(messageOf({ text: said.trim() || 'rkp ended without a word' }));
        return null;
      });
      if (stopped) errors.splice(0, errors.length, messageOf({ text: 'The build was canceled' }));
      if (!errors.length) {
        const all = resultOf(plan, parts);
        inputs = all.inputs;
        latest = all.files;
        errors.push(...all.clashes, ...onlyOne(plan, all.files));
        if (options.metafile) result.metafile = all.metafile;
        if (options.write === false) result.outputFiles = all.files;
        else if (!errors.length) errors.push(...(writeFiles(plan, all) ?? []));
      }
    }
    for (const own of hooks) for (const cb of own.end) {
      try { take(own, await cb(result)); } catch (error) { take(own, { errors: [{ text: String(error?.message ?? error), detail: error }] }); }
    }
    if (errors.length) throw fail(errors, warnings);
    tell(options, usual, [], warnings);
    return result;
  };
  // (Asked for twice at once, it is built once.)
  let current = null;
  const rebuild = () => (current ??= buildAll().finally(() => { current = null; }));
  const watching = watcher(() => [...inputs, ...plan.entries.filter((entry) => entry.text === undefined).map((entry) => entry.file)], rebuild);
  const serving = serverOf(plan, rebuild, () => latest, watching);
  return {
    rebuild,
    watch: async () => watching.start(),
    serve: (asked) => serving.start(asked ?? {}),
    async cancel() {
      if (!current) return;
      stopped = true;
      const end = current.catch(() => {});
      for (const program of running) program?.stop();
      await end;
    },
    async dispose() {
      watching.stop();
      await serving.stop();
      await current?.catch(() => {});
      for (const program of running) program?.end();
      process.off('exit', clean);
      clean();
      for (const own of hooks) for (const cb of own.dispose) cb();
    },
  };
}

export async function buildOf(options, self) {
  const one = await contextOf(options, { again: false, self, call: 'build' });
  try {
    return await one.rebuild();
  } finally {
    await one.dispose();
  }
}

/** Looks at the files of a build again and again, and builds when one has changed. */
function watcher(files, rebuild) {
  let timer = null;
  let stamps = new Map();
  const heard = new Set();
  const stamp = (file) => { try { const { mtimeMs, size } = fs.statSync(file); return `${mtimeMs} ${size}`; } catch { return 'gone'; } };
  const look = () => { stamps = new Map(files().map((file) => [file, stamp(file)])); };
  const build = async () => {
    look();
    await rebuild().then(() => {}, () => {});
    for (const file of files()) if (!stamps.has(file)) stamps.set(file, stamp(file));
    for (const tell of heard) tell();
  };
  const next = () => {
    timer = setTimeout(async () => {
      if ([...stamps].some(([file, was]) => stamp(file) !== was)) await build();
      if (timer) next();
    }, 50);
  };
  return {
    start() { if (!timer) { timer = setTimeout(() => {}, 0); build().then(() => timer && next()); } },
    stop() { clearTimeout(timer); timer = null; },
    get on() { return timer !== null; },
    hear: (tell) => { heard.add(tell); return () => heard.delete(tell); },
  };
}

const TYPES = { html: 'text/html; charset=utf-8', css: 'text/css; charset=utf-8', js: 'text/javascript; charset=utf-8', mjs: 'text/javascript; charset=utf-8', json: 'application/json; charset=utf-8', map: 'application/json; charset=utf-8', svg: 'image/svg+xml', png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif', webp: 'image/webp', avif: 'image/avif', ico: 'image/x-icon', txt: 'text/plain; charset=utf-8', wasm: 'application/wasm', woff: 'font/woff', woff2: 'font/woff2', ttf: 'font/ttf' };

/** esbuild's `serve`: the files of the build from memory, built again for each request, and those of `servedir`. */
function serverOf(plan, rebuild, latest, watching) {
  let server = null;
  const streams = new Set();
  return {
    async start(asked) {
      if (server) throw new Error('Serve mode has already been enabled');
      const folder = asked.servedir === undefined ? null : path.resolve(plan.given, asked.servedir);
      const from = folder ?? plan.outdir;
      if (folder && path.relative(folder, plan.outdir).startsWith('..')) throw new Error(`Output directory "${plan.options.outdir ?? path.dirname(plan.options.outfile ?? '.')}" must be contained in serve directory "${asked.servedir}"`);
      const origins = [].concat(asked.cors?.origin ?? []);
      let before = new Map();
      watching.hear(() => {
        const now = new Map(latest().map((file) => [`/${posix(path.relative(from, file.path))}`, file.hash]));
        const change = { added: [...now.keys()].filter((name) => !before.has(name)), removed: [...before.keys()].filter((name) => !now.has(name)), updated: [...now].filter(([name, hash]) => before.has(name) && before.get(name) !== hash).map(([name]) => name) };
        before = now;
        if (change.added.length || change.removed.length || change.updated.length) for (const stream of streams) stream.write(`event: change\ndata: ${JSON.stringify(change)}\n\n`);
      });
      const answer = async (request, response) => {
        const began = performance.now();
        const name = decodeURIComponent(new URL(request.url, 'http://localhost').pathname);
        const send = (status, type, body, more = {}) => {
          const origin = request.headers.origin;
          const allowed = origin && origins.some((one) => one === '*' || one === origin || (one.includes('*') && origin.startsWith(one.split('*')[0]) && origin.endsWith(one.split('*')[1])));
          response.writeHead(status, { ...(type && { 'content-type': type }), 'content-length': body.length, 'cache-control': 'no-cache', ...(allowed && { 'access-control-allow-origin': origins.includes('*') ? '*' : origin }), ...more });
          response.end(request.method === 'HEAD' ? undefined : body);
          asked.onRequest?.({ remoteAddress: `${request.socket.remoteAddress}:${request.socket.remotePort}`, method: request.method, path: name, status, timeInMS: Math.round(performance.now() - began) });
        };
        if (name === '/esbuild') {
          response.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache', connection: 'keep-alive' });
          response.write('retry: 500\n\n');
          streams.add(response);
          return void response.on('close', () => streams.delete(response));
        }
        if (request.method !== 'GET' && request.method !== 'HEAD') return send(405, TYPES.txt, Buffer.from('405 - Method Not Allowed'));
        try {
          if (!watching.on) await rebuild();
        } catch (error) {
          return send(503, TYPES.txt, Buffer.from(textsOf(error.errors ?? [{ text: error.message }]).join('')));
        }
        const file = path.join(from, name);
        const typeOf = (one) => TYPES[path.extname(one).slice(1).toLowerCase()] ?? 'application/octet-stream';
        const made = latest().find((one) => one.path === file);
        if (made) return send(200, typeOf(file), Buffer.from(made.contents));
        const read = (one) => { try { return fs.readFileSync(one); } catch { return null; } };
        if (folder && !path.relative(folder, file).startsWith('..')) {
          if (!name.endsWith('/') && fs.existsSync(file) && fs.statSync(file).isDirectory()) return send(302, null, Buffer.from(''), { location: `${name.replace(/^\/+/, '/')}/` });
          const bytes = read(name.endsWith('/') ? path.join(file, 'index.html') : file);
          if (bytes) return send(200, name.endsWith('/') ? TYPES.html : typeOf(file), bytes);
        }
        const other = asked.fallback && read(path.resolve(plan.given, asked.fallback));
        if (other) return send(200, TYPES.html, other);
        send(404, TYPES.txt, Buffer.from('404 - Not Found'));
      };
      const secure = asked.keyfile && asked.certfile;
      const heard = (request, response) => void answer(request, response).catch((error) => { console.error(error); response.destroy(); });
      const host = asked.host ?? '0.0.0.0';
      const ports = asked.port ? [asked.port] : [...Array.from({ length: 10 }, (_, i) => 8000 + i), 0];
      for (const port of ports) {
        server = secure ? https.createServer({ key: fs.readFileSync(path.resolve(plan.given, asked.keyfile)), cert: fs.readFileSync(path.resolve(plan.given, asked.certfile)) }, heard) : http.createServer(heard);
        const wrong = await new Promise((done) => server.once('error', done).listen(port, host, () => done(null)));
        if (!wrong) break;
        server = null;
        if (wrong.code !== 'EADDRINUSE' || port === ports.at(-1)) throw wrong;
      }
      const hosts = host === '0.0.0.0' ? ['127.0.0.1', ...Object.values(os.networkInterfaces()).flat().filter((one) => one.family === 'IPv4' && !one.internal).map((one) => one.address)] : [host];
      return { port: server.address().port, hosts };
    },
    stop: () => new Promise((done) => {
      if (!server) return done();
      server.close(done);
      for (const stream of streams) stream.destroy();
      server.closeAllConnections();
    }),
  };
}

// ---- without waiting, and transform -------------------------------------------------------------

/** All programs of a plan, one after the other, while the caller waits. */
function runNow(plan, use) {
  const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'rathkit-build-')));
  try {
    const [errors, warnings, parts] = [[], unknownToPack(plan.options), []];
    plan.programs.forEach((entries, i) => {
      const place = path.join(dir, String(i));
      const metafile = path.join(place, 'meta.json');
      fs.mkdirSync(place);
      const typed = entries.find((entry) => entry.text !== undefined);
      // (A file, and not `input`: on macOS Node now and then stops in the middle of handing a text over, and both programs wait for good.)
      const text = path.join(dir, `${i}.text`);
      if (typed) fs.writeFileSync(text, typed.text);
      const from = typed && fs.openSync(text);
      const { status, stderr, error } = spawnSync(process.env.RATHKIT_EXE, [...commandOf(plan, entries, place, metafile), '--no-config'], { cwd: plan.root, encoding: 'utf8', stdio: [from ?? 'ignore', 'pipe', 'pipe'], maxBuffer: 1 << 28, env: environmentOf(plan, { RATHKIT_BUILD_HOST: '' }) });
      if (typed) fs.closeSync(from);
      const said = saidBy(plan, error ? `error: ${error.message}` : stderr);
      warnings.push(...said.warnings);
      if (status === 0) return void parts.push(filesOf(plan, entries, place, metafile));
      errors.push(...(said.errors.length ? said.errors : [messageOf({ text: said.text.trim() || 'rkp ended without a word' })]));
    });
    return use(errors, warnings, parts);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

export function buildNow(options) {
  const fail = (errors, warnings = []) => {
    tell(options, 'warning', errors, warnings);
    return failure('Build', errors, warnings);
  };
  let plan;
  try {
    checkNames(options, 'buildSync', KNOWN.build);
    if (options.plugins?.length) throw new Error('Cannot use plugins in synchronous API calls');
    plan = planOf(options);
  } catch (error) {
    throw fail(error.errors ?? [messageOf({ text: error.message, detail: error })]);
  }
  return runNow(plan, (errors, warnings, parts) => {
    const result = { errors, warnings, outputFiles: undefined, metafile: undefined, mangleCache: undefined };
    if (!errors.length) {
      const all = resultOf(plan, parts);
      errors.push(...all.clashes, ...onlyOne(plan, all.files));
      if (options.metafile) result.metafile = all.metafile;
      if (options.write === false) result.outputFiles = all.files;
      else if (!errors.length) errors.push(...(writeFiles(plan, all) ?? []));
    }
    if (errors.length) throw fail(errors, warnings);
    tell(options, 'warning', [], warnings);
    return result;
  });
}

/** What a transform is as a build: one text, compiled by itself. */
function transformPlan(input, options, call) {
  if (typeof input !== 'string' && !(input instanceof Uint8Array)) throw new Error(`The input to "${call}" must be a string or a Uint8Array`);
  checkNames(options, call, KNOWN.transform);
  const { loader, sourcefile, ...rest } = options;
  const plan = planOf({ ...rest, write: false, outfile: 'stdin.js', stdin: { contents: input, loader: loader ?? 'js', sourcefile }, sourcemap: rest.sourcemap && (rest.sourcemap === 'inline' ? 'inline' : rest.sourcemap === 'both' ? 'both' : 'external') });
  return Object.assign(plan, { transform: true });
}
const transformFailure = (options, errors, warnings = []) => {
  tell(options, 'silent', errors, warnings);
  return failure('Transform', errors, warnings);
};
function transformed(options, errors, warnings, parts) {
  if (errors.length) throw transformFailure(options, errors, warnings);
  tell(options, 'silent', [], warnings);
  const text = (wanted) => parts[0].files.find((file) => wanted.test(file.path))?.text;
  return { warnings, code: text(/\.(?:js|css)$/) ?? '', map: text(/\.map$/) ?? '', mangleCache: undefined, legalComments: options.legalComments === 'external' ? text(/\.LEGAL\.txt$/) ?? '' : undefined };
}

/** A transform of data: a module that is the value. (As a part of a bundle Pack makes other modules of it.) */
function dataOf(input, options) {
  const text = typeof input === 'string' ? input : input instanceof Uint8Array ? Buffer.from(input).toString('utf8') : null;
  if (text === null || !['json', 'text', 'base64'].includes(options.loader)) return null;
  let value;
  if (options.loader === 'json') {
    try { value = JSON.stringify(JSON.parse(text)); } catch { return null; }
  } else value = JSON.stringify(options.loader === 'text' ? text : Buffer.from(input).toString('base64'));
  return { ...options, loader: 'js', text: options.format === 'esm' ? `export default ${value}` : `module.exports = ${value}` };
}

export function transformNow(input, options = {}) {
  const data = dataOf(input, options);
  if (data) ({ text: input, ...options } = data);
  let plan;
  try { plan = transformPlan(input, options, 'transformSync'); } catch (error) { throw transformFailure(options, error.errors ?? [messageOf({ text: error.message, detail: error })]); }
  return runNow(plan, (errors, warnings, parts) => transformed(options, errors, warnings, parts));
}

export async function transformOf(input, options = {}) {
  const data = dataOf(input, options);
  if (data) ({ text: input, ...options } = data);
  let plan;
  try { plan = transformPlan(input, options, 'transform'); } catch (error) { throw transformFailure(options, error.errors ?? [messageOf({ text: error.message, detail: error })]); }
  const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'rathkit-build-')));
  try {
    const [entries] = plan.programs;
    const metafile = path.join(dir, 'meta.json');
    const program = await start(plan, commandOf(plan, entries, dir, metafile), [], false, entries[0].text);
    const { ok, said } = await program.build();
    const heard = saidBy(plan, said);
    const errors = ok ? [] : heard.errors.length ? heard.errors : [messageOf({ text: heard.text.trim() || 'rkp ended without a word' })];
    return transformed(options, errors, [...unknownToPack(options), ...heard.warnings], ok ? [filesOf(plan, entries, dir, metafile)] : []);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

/** The functions of esbuild by their names, for a program that imports them from here. */
export const esbuild = {
  build: (options = {}) => buildOf(options, esbuild),
  context: (options = {}) => contextOf(options, { self: esbuild }),
  transform: transformOf,
  formatMessages: async (messages, options) => textsOf(messages, options),
  analyzeMetafile: async (metafile, options) => analysis(metafile, options),
  buildSync: (options = {}) => buildNow(options),
  transformSync: transformNow,
  formatMessagesSync: textsOf,
  analyzeMetafileSync: analysis,
  initialize: async () => {},
  stop: async () => {},
  version: '0.28.2',
};
