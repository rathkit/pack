// `rkp exec ng build`: Angular's builder makes its bundles with `context(options)` and `build(options)` of esbuild, from one file. Here they are
// answered by Pack: each build is a program that talks to a copy of the plugin host in this process (as those of an app are, see app.mjs), so the
// plugins stay the objects they are. The files come back in memory, in the shape of esbuild's result.
import { spawn, spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';

const HOSTED = Symbol.for('rathkit.hosted-builds');
const BUILDS = Symbol.for('rathkit.builds');
const host = new URL('./host.mjs', import.meta.url).href;

/** What esbuild throws when a build fails. */
class BuildFailure extends Error {
  constructor(errors, warnings) {
    super(`Build failed with ${errors.length} error${errors.length === 1 ? '' : 's'}:\n${errors.map((e) => `${e.location ? `${e.location.file}:${e.location.line}:${e.location.column}: ` : ''}ERROR: ${e.text}`).join('\n')}`);
    Object.assign(this, { errors, warnings });
  }
}

const messageOf = (given, plugin = '') => ({ id: given.id ?? '', pluginName: given.pluginName ?? plugin, text: given.text ?? '', location: given.location ? { file: '', namespace: 'file', line: 1, column: 0, length: 0, lineText: '', suggestion: '', ...given.location } : null, notes: (given.notes ?? []).map((n) => ({ text: n.text ?? '', location: n.location ?? null })), detail: given.detail });

/** The messages of one kind in what the program printed. */
const printed = (text, kind) => text.split(/\r?\n/).flatMap((line) => {
  const found = /^(?:(.*?):(\d+):(\d+): )?(error|warning): (.*)$/.exec(line);
  return found && found[4] === kind ? [messageOf({ text: found[5], location: found[1] ? { file: found[1], line: Number(found[2]), column: Number(found[3]) - 1 } : null })] : [];
});

const isStyles = (options) => !!options.conditions?.includes('style');

/** The command line for esbuild's options. */
function commandOf(options, outdir, metafile) {
  const args = ['bundle'];
  const list = Array.isArray(options.entryPoints) ? options.entryPoints : Object.entries(options.entryPoints ?? {}).map(([out, file]) => ({ in: file, out }));
  for (const entry of list) args.push(typeof entry === 'string' ? entry : `${entry.out}=${entry.in}`);
  args.push('--outdir', outdir, `--metafile=${metafile}`, '--no-env-files');
  const add = (flag, value) => value !== undefined && value !== null && args.push(flag, String(value));
  const each = (flag, values) => (values ?? []).forEach((value) => args.push(flag, String(value)));
  add('--format', options.format ?? (options.platform === 'node' ? 'cjs' : 'esm'));
  if (options.platform !== 'node') args.push('--platform-browser');
  if (options.splitting) args.push('--splitting');
  if (options.minify || options.minifyWhitespace) args.push('--minify-whitespace');
  if (options.minify || options.minifyIdentifiers) args.push('--minify-identifiers');
  if (options.minify || options.minifySyntax) args.push('--minify-syntax');
  // (Without `keepNames` the names are shortened, also in a project with decorators.)
  args.push(options.keepNames ? '--keep-names' : '--no-keep-names');
  if (options.treeShaking === false) args.push('--no-treeshake');
  if (options.sourcemap) args.push(options.sourcemap === true ? '--sourcemap' : `--sourcemap=${options.sourcemap}`);
  if (options.sourcesContent === false) args.push('--no-sources-content');
  if (options.target) args.push(`--target=${[].concat(options.target).join(',')}`);
  // (Angular has `await` rewritten in an application with zone.js, which does not see it otherwise.)
  for (const [name, value] of Object.entries(options.supported ?? {})) args.push(`--supported:${name}=${value}`);
  each('--external', options.external);
  each('--condition', options.conditions);
  each('--main-field', options.mainFields);
  each('--inject', options.inject);
  each('--drop', options.drop);
  (options.pure ?? []).forEach((name) => args.push(`--pure:${name}`));
  for (const [key, value] of Object.entries(options.define ?? {})) args.push('--define', `${key}=${value}`);
  for (const [key, value] of Object.entries(options.loader ?? {})) args.push('--loader', `${key}=${value}`);
  for (const [key, value] of Object.entries(options.alias ?? {})) args.push('--alias', `${key}=${value}`);
  for (const [name, texts] of [['banner', options.banner], ['footer', options.footer]]) for (const [kind, text] of Object.entries(texts ?? {})) args.push(`--${name}:${kind}=${text}`);
  add('--entry-names', options.entryNames);
  add('--chunk-names', options.chunkNames);
  add('--asset-names', options.assetNames?.includes('[ext]') ? options.assetNames : options.assetNames && `${options.assetNames}.[ext]`);
  add('--public-path', options.publicPath);
  add('--packages', options.packages);
  // (Comments that stay where they are: at the end of the file is as near as Pack has.)
  add('--legal-comments', options.legalComments === 'inline' ? 'eof' : options.legalComments);
  if (options.resolveExtensions?.length) args.push('--resolve-extensions', options.resolveExtensions.join(','));
  if (options.preserveSymlinks) args.push('--preserve-symlinks');
  if (options.tsconfigRaw !== undefined) args.push('--tsconfig-raw', typeof options.tsconfigRaw === 'string' ? options.tsconfigRaw : JSON.stringify(options.tsconfigRaw));
  add('--tsconfig', options.tsconfig);
  add('--jsx', options.jsx === 'transform' ? 'classic' : options.jsx);
  add('--jsx-import-source', options.jsxImportSource);
  return args;
}

const allFiles = (dir) => fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => (entry.isDirectory() ? allFiles(path.join(dir, entry.name)) : [path.join(dir, entry.name)]));

/** The files in `dir` as those of a build into `options.outdir`, which nothing was written to. (The hashes in the names are capitals, `RATHKIT_HASHES`, as those of esbuild: Angular tells the name of an entry by them.) */
function resultOf(options, root, dir, metafile) {
  const outdir = path.resolve(root, options.outdir ?? '.');
  // (Pack writes a module beside a style sheet that is an entry. esbuild does not.)
  const meta = JSON.parse(fs.readFileSync(metafile, 'utf8'));
  // (A build before this one may have left files.)
  const made = new Set(Object.keys(meta.outputs).map((name) => path.resolve(root, name)));
  const outputFiles = allFiles(dir).filter((file) => made.has(file)).filter((file) => !isStyles(options) || !/\.js(?:\.map)?$/.test(file)).map((file) => {
    const contents = new Uint8Array(fs.readFileSync(file));
    let hash;
    return { path: path.join(outdir, path.relative(dir, file)), contents, get hash() { return (hash ??= crypto.createHash('sha256').update(contents).digest('base64url').slice(0, 11)); }, get text() { return Buffer.from(contents).toString('utf8'); } };
  });
  const relative = (name) => path.relative(root, path.join(outdir, name)).split(path.sep).join('/');
  // (The metafile names the files from the working folder: those of the folder this build wrote to become those of the folder that was asked for.)
  const here = `${path.relative(root, dir).split(path.sep).join('/')}/`;
  const place = (name) => (name.startsWith(here) ? relative(name.slice(here.length)) : name);
  meta.outputs = Object.fromEntries(Object.entries(meta.outputs).map(([name, output]) => [place(name), { ...output, imports: output.imports.map((i) => (i.external ? i : { ...i, path: place(i.path) })), ...(output.cssBundle && { cssBundle: place(output.cssBundle) }) }]));
  if (isStyles(options)) {
    const entry = Object.values(meta.outputs).find((output) => output.entryPoint)?.entryPoint;
    meta.outputs = Object.fromEntries(Object.entries(meta.outputs).filter(([name]) => !/\.js(?:\.map)?$/.test(name)).map(([name, output]) => [name, name.endsWith('.css') ? { ...output, entryPoint: entry } : output]));
  }
  return { outputFiles, metafile: meta };
}

/** Starts the program with `plugins` served to it from this process. `build()` is one build of it: what it said, and whether it went well. With `again` it stays for more. */
async function start(args, root, plugins, again) {
  const key = String((globalThis[BUILDS] = (globalThis[BUILDS] ?? 0) + 1));
  const token = crypto.randomBytes(24).toString('hex');
  const builds = (globalThis[HOSTED] ??= new Map());
  const sockets = new Set();
  const server = net.createServer({ noDelay: true }, (socket) => {
    sockets.add(socket);
    socket.on('error', () => {});
    socket.pause();
    const copy = `${key}-${sockets.size}`;
    builds.set(copy, { key, socket, token, object: { plugins } });
    import(`${host}?build=${copy}`).catch((error) => { console.error(error); socket.destroy(); });
  });
  await new Promise((resolve, reject) => server.once('error', reject).listen(0, '127.0.0.1', resolve));
  const child = spawn(process.env.RATHKIT_EXE, [...args, ...(again ? ['--watch'] : []), '--config', 'rathkit:plugins'], { cwd: root, stdio: [again ? 'pipe' : 'ignore', 'ignore', 'pipe'], env: { ...process.env, RATHKIT_APP: '', RATHKIT_HASHES: 'capitals', RATHKIT_BUILD_HOST: `${server.address().port}:${token}`, ...(again && { RATHKIT_BUILD_WHEN_ASKED: '1' }) } });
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
  child.once('error', (error) => { said += `${error.message}\n`; over = 1; settle(false); });
  child.once('close', (code) => {
    over = code ?? 1;
    server.close();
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
  };
}

/** esbuild's `context`: the plugins are set up once, and each `rebuild` is a build of the same program. */
export async function context(esbuild, given, again = true) {
  // The sheets of components are a build each, two for every component, and become text in the scripts: they are not worth a program each. The global one is.
  if (isStyles(given) && Array.isArray(given.entryPoints)) return esbuild.context(given);
  const options = { ...given };
  const root = path.resolve(options.absWorkingDir ?? '.');
  let errors = [];
  let warnings = [];
  const take = (own, result) => {
    errors.push(...(result?.errors ?? []).map((e) => messageOf(e, own.name)));
    warnings.push(...(result?.warnings ?? []).map((w) => messageOf(w, own.name)));
  };
  // What a hook reports is kept as it is: the program prints only its text.
  const heard = (own, cb) => async (args) => {
    const answer = await Promise.resolve(cb(args)).catch((error) => ({ errors: [{ text: String(error?.message ?? error), detail: error }] }));
    take(own, answer);
    return answer?.errors?.length ? { errors: [{ text: 'reported' }] } : answer && { ...answer, warnings: [] };
  };
  const hooks = [];
  for (const plugin of options.plugins ?? []) {
    const own = { name: plugin.name, start: [], end: [], dispose: [], resolve: [], load: [], build: null };
    hooks.push(own);
    await plugin.setup({
      initialOptions: options,
      esbuild: { ...esbuild, buildSync },
      onStart: (cb) => void own.start.push(cb),
      onEnd: (cb) => void own.end.push(cb),
      onDispose: (cb) => void own.dispose.push(cb),
      onResolve: (filter, cb) => void own.resolve.push([filter, cb]),
      onLoad: (filter, cb) => void own.load.push([filter, cb]),
      resolve: (...args) => own.build.resolve(...args),
    });
  }
  const plugins = hooks.map((own) => ({
    name: own.name,
    setup(build) {
      own.build = build;
      for (const [filter, cb] of own.resolve) build.onResolve(filter, heard(own, cb));
      for (const [filter, cb] of own.load) build.onLoad(filter, heard(own, cb));
    },
  }));
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'rathkit-build-'));
  const clean = () => fs.rmSync(dir, { recursive: true, force: true });
  process.once('exit', clean);
  const metafile = path.join(dir, 'meta.json');
  let program = null;
  const rebuild = async () => {
    [errors, warnings] = [[], []];
    const result = { errors, warnings, outputFiles: undefined, metafile: undefined, mangleCache: undefined };
    await Promise.all(hooks.flatMap((own) => own.start.map(async (cb) => take(own, await cb()))));
    if (!errors.length) {
      if (!program?.alive()) program = await start(commandOf(options, path.join(dir, 'out'), metafile), root, plugins, again);
      const { ok, said } = await program.build();
      if (process.env.RATHKIT_PLUGIN_DEBUG) console.error(commandOf(options, path.join(dir, 'out'), metafile).join(' '), said);
      warnings.push(...printed(said, 'warning'));
      if (ok) Object.assign(result, resultOf(options, root, path.join(dir, 'out'), metafile));
      else if (!errors.length) errors.push(...printed(said, 'error'));
      if (!ok && !errors.length) errors.push(messageOf({ text: said.trim() || 'rkp ended without a word' }));
    }
    for (const own of hooks) for (const cb of own.end) take(own, await cb(result));
    if (errors.length) throw new BuildFailure(errors, warnings);
    return result;
  };
  const dispose = async () => {
    program?.end();
    process.off('exit', clean);
    clean();
    for (const own of hooks) for (const cb of own.dispose) cb();
  };
  return { rebuild, cancel: async () => {}, dispose };
}

export async function build(esbuild, options) {
  const one = await context(esbuild, options, false);
  try {
    return await one.rebuild();
  } finally {
    await one.dispose();
  }
}

/** A web worker, which Angular builds while the TypeScript that names it is compiled. */
function buildSync(options) {
  const root = path.resolve(options.absWorkingDir ?? '.');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'rathkit-build-'));
  try {
    const metafile = path.join(dir, 'meta.json');
    const { status, stderr } = spawnSync(process.env.RATHKIT_EXE, [...commandOf(options, path.join(dir, 'out'), metafile), '--no-config'], { cwd: root, encoding: 'utf8', env: { ...process.env, RATHKIT_HASHES: 'capitals' } });
    const [errors, warnings] = [printed(stderr, 'error'), printed(stderr, 'warning')];
    if (status !== 0) throw new BuildFailure(errors.length ? errors : [messageOf({ text: stderr.trim() })], warnings);
    return { errors, warnings, ...resultOf(options, root, path.join(dir, 'out'), metafile) };
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}
