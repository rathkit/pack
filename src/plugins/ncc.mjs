// `rkp('ncc', file, options)` in place of `ncc(file, options)`: a program for Node in one file, and beside it the files it reads by their place. Pack puts
// the program together (through esbuild.mjs). Here those files are found: `path.join(__dirname, 'a.txt')`, `new URL('a.txt', import.meta.url)`,
// `require.resolve('./a.txt')`, folders, names with a part that is only known later, and native addons.
import fs from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import vm from 'node:vm';
import { esbuild } from './esbuild.mjs';
import { parseModule } from './host.mjs';

const posix = (name) => name.split(path.sep).join('/');
const warn = (text) => process.emitWarning(`rkp: ${text}`, { code: 'RATHKIT_OPTION' });
const readable = 0o666;
/** A part of a path that is only known when the program runs. */
export const LATER = '\0';
const kindOf = (file) => { try { const stat = fs.statSync(file); return stat.isFile() ? 'file' : stat.isDirectory() ? 'folder' : ''; } catch { return ''; } };

/** The folder of the package a file is in: the nearest one with a package.json that has a name. */
function packageOf(file) {
  for (let dir = path.dirname(file); ; dir = path.dirname(dir)) {
    try {
      const own = JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8'));
      if (own.name) return { dir, own };
    } catch {}
    if (dir === path.dirname(dir)) return undefined;
  }
}
const hasTypeModule = (file) => {
  for (let dir = path.dirname(file); ; dir = path.dirname(dir)) {
    try { return JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8')).type === 'module'; } catch {}
    if (dir === path.dirname(dir)) return false;
  }
};
/** The files below a folder, without packages that are installed in it. */
function filesOf(dir) {
  const all = [];
  const walk = (at) => {
    for (const one of fs.readdirSync(at, { withFileTypes: true })) {
      const file = path.join(at, one.name);
      if (one.name === 'node_modules' || one.name === '.git') continue;
      const kind = one.isSymbolicLink() ? kindOf(file) : one.isDirectory() ? 'folder' : 'file';
      if (kind === 'file') all.push(file);
      else if (kind === 'folder' && !one.isSymbolicLink()) walk(file);
    }
  };
  walk(dir);
  return all.sort();
}

// ---- what an expression is before the program runs --------------------------------------------

const PATHS = new Set(['join', 'resolve', 'dirname', 'basename', 'normalize', 'extname', 'relative']);
const moduleName = (node) => (node?.type === 'CallExpression' && node.callee.type === 'Identifier' && node.callee.name === 'require' && node.arguments[0]?.type === 'Literal' ? String(node.arguments[0].value).replace(/^node:/, '') : undefined);
const nameOf = (node) => (node.computed ? undefined : node.type === 'Identifier' ? node.name : typeof node.value === 'string' ? node.value : undefined);

/**
 * What the names of a file stand for, as far as that is plain: a module, a function of a module, or the value of a `const`. A name that the file declares
 * twice or writes to stands for nothing.
 */
export function namesOf(tree) {
  const names = new Map();
  const counts = new Map();
  const values = new Map();
  const count = (name) => counts.set(name, (counts.get(name) ?? 0) + 1);
  const bound = (node) => {
    if (!node) return;
    if (node.type === 'Identifier') count(node.name);
    else if (node.type === 'ObjectPattern') for (const one of node.properties) bound(one.value ?? one.argument);
    else if (node.type === 'ArrayPattern') node.elements.forEach(bound);
    else if (node.type === 'AssignmentPattern') bound(node.left);
    else if (node.type === 'RestElement') bound(node.argument);
  };
  visit(tree, (node) => {
    if (node.type === 'ImportDeclaration') {
      const from = node.source.value.replace(/^node:/, '');
      for (const one of node.specifiers) {
        count(one.local.name);
        names.set(one.local.name, { from, name: one.type === 'ImportSpecifier' ? nameOf(one.imported) : undefined });
      }
    } else if (node.type === 'VariableDeclarator') {
      bound(node.id);
      const from = moduleName(node.init);
      if (from && node.id.type === 'Identifier') names.set(node.id.name, { from });
      else if (from && node.id.type === 'ObjectPattern') for (const one of node.id.properties) { if (one.value?.type === 'Identifier') names.set(one.value.name, { from, name: nameOf(one.key) }); }
      else if (node.init && node.id.type === 'Identifier') values.set(node.id.name, node.init);
    } else if (/^(?:Function|Class)(?:Declaration|Expression)$/.test(node.type) || node.type === 'ArrowFunctionExpression') {
      if (node.id && /Declaration$/.test(node.type)) count(node.id.name);
      node.params?.forEach(bound);
    } else if (node.type === 'CatchClause') bound(node.param);
    else if (node.type === 'AssignmentExpression') bound(node.left);
    else if (node.type === 'UpdateExpression') bound(node.argument);
    else if (/^For(?:In|Of)Statement$/.test(node.type) && node.left.type !== 'VariableDeclaration') bound(node.left);
  });
  return {
    moduleOf: (name) => (counts.get(name) === 1 ? names.get(name) : undefined),
    valueOf: (name) => (counts.get(name) === 1 ? values.get(name) : undefined),
    isOwn: (name) => counts.has(name),
  };
}

export function visit(node, tell) {
  if (tell(node) === false) return;
  for (const key in node) {
    const one = node[key];
    if (Array.isArray(one)) { for (const part of one) if (part && typeof part.type === 'string') visit(part, tell); } else if (one && typeof one.type === 'string') visit(one, tell);
  }
}

/** Reads the expressions of one file. An answer is `{ text }` or `{ url }`, where `placed` says that the place of the file is in it. */
export function reader(file, names) {
  const require = createRequire(file);
  const open = new Set();
  const known = (node) => {
    if (!node) return undefined;
    switch (node.type) {
      case 'Literal': return typeof node.value === 'string' ? { text: node.value } : undefined;
      case 'TemplateLiteral': return together(node.quasis.flatMap((part, i) => [{ text: part.value.cooked }, ...(node.expressions[i] ? [known(node.expressions[i]) ?? { text: LATER }] : [])]));
      case 'BinaryExpression': return node.operator === '+' ? together([node.left, node.right].map((side) => known(side) ?? { text: LATER })) : undefined;
      case 'ParenthesizedExpression': case 'ChainExpression': return known(node.expression);
      case 'Identifier': {
        if (!names.isOwn(node.name)) return node.name === '__dirname' ? { text: path.dirname(file), placed: true } : node.name === '__filename' ? { text: file, placed: true } : undefined;
        const value = names.valueOf(node.name);
        if (!value || open.has(node.name)) return undefined;
        open.add(node.name);
        const answer = known(value);
        open.delete(node.name);
        return answer;
      }
      case 'MemberExpression': {
        const name = nameOf(node.property);
        if (node.object.type === 'MetaProperty') return name === 'url' ? { url: pathToFileURL(file).href, placed: true } : name === 'dirname' ? { text: path.dirname(file), placed: true } : name === 'filename' ? { text: file, placed: true } : undefined;
        const url = /^(?:href|pathname)$/.test(name) ? known(node.object) : undefined;
        if (url?.url === undefined || url.url.includes(LATER)) return undefined;
        return name === 'href' ? url : { text: new URL(url.url).pathname, placed: url.placed, isPathname: true };
      }
      case 'NewExpression': {
        if (node.callee.type !== 'Identifier' || node.callee.name !== 'URL' || node.arguments.length !== 2) return undefined;
        const [to, from] = node.arguments.map(known);
        if (to?.text === undefined || from?.url === undefined || from.url.includes(LATER) || /^[a-z][\w+.-]*:|^\//i.test(to.text)) return undefined;
        const [base] = from.url.split(/[?#]/);
        return { url: base.slice(0, base.lastIndexOf('/') + 1) + to.text, placed: from.placed };
      }
      case 'CallExpression': return called(node);
      default: return undefined;
    }
  };
  const together = (parts) => {
    if (parts.every((part) => part.text === LATER)) return undefined;
    return { text: parts.map((part) => part.text ?? part.url).join(''), placed: parts[0].placed };
  };
  const called = (node) => {
    const { callee, arguments: given } = node;
    const member = callee.type === 'MemberExpression' ? nameOf(callee.property) : undefined;
    if (member === 'resolve' && callee.object.type === 'Identifier' && callee.object.name === 'require' && !names.isOwn('require')) {
      const to = known(given[0]);
      if (to?.text === undefined || to.text.includes(LATER)) return undefined;
      try { const found = require.resolve(to.text); return path.isAbsolute(found) ? { text: found, placed: true } : undefined; } catch { return undefined; }
    }
    const from = callee.type === 'Identifier' ? names.moduleOf(callee.name) : callee.type === 'MemberExpression' && callee.object.type === 'Identifier' ? names.moduleOf(callee.object.name) : moduleName(callee.object) ? { from: moduleName(callee.object) } : undefined;
    const name = callee.type === 'Identifier' ? from?.name : member;
    if (from?.from === 'url' && name === 'fileURLToPath') {
      const url = known(given[0]);
      if (url?.url === undefined) return undefined;
      try { return { text: url.url.split(LATER).map((part, i) => (i === 0 ? fileURLToPath(part) + (part.endsWith('/') && !fileURLToPath(part).endsWith(path.sep) ? path.sep : '') : decodeURIComponent(part))).join(LATER), placed: url.placed }; } catch { return undefined; }
    }
    if (from?.from === 'url' && name === 'pathToFileURL') {
      const to = known(given[0]);
      return to?.text && !to.text.includes(LATER) && path.isAbsolute(to.text) ? { url: pathToFileURL(to.text).href, placed: to.placed } : undefined;
    }
    if (!/^path(?:\/(?:posix|win32))?$/.test(from?.from) || !PATHS.has(name) || given.some((one) => one.type === 'SpreadElement')) return undefined;
    const parts = given.map((one) => known(one) ?? { text: LATER });
    if (parts.some((part) => part.text === undefined) || (!parts[0]?.placed && parts.some((part) => part.text.includes(LATER)))) return undefined;
    // (A part that comes later may hold anything, and a path that goes up from there leads nowhere known.)
    if (/^(?:dirname|basename|extname|relative)$/.test(name) && parts.some((part) => part.text.includes(LATER))) return undefined;
    return { text: path[name](...parts.map((part) => part.text)), placed: parts[0]?.placed && !/^(?:basename|extname|relative)$/.test(name) };
  };
  return known;
}

// ---- native addons ------------------------------------------------------------------------------

/** The places where `bindings` looks for an addon, and `node-gyp-build` for the one of a package. */
function addonOf(dir, name) {
  const found = (list) => list.find((file) => kindOf(file) === 'file');
  if (name !== undefined) {
    const file = name.endsWith('.node') ? name : `${name}.node`;
    const places = ['build', 'build/Debug', 'build/Release', 'out/Debug', 'Debug', 'out/Release', 'Release', 'build/default', `compiled/${process.versions.node}/${process.platform}/${process.arch}`, `addon-build/release/install-root`, `addon-build/debug/install-root`, `lib/binding/node-v${process.versions.modules}-${process.platform}-${process.arch}`];
    return found(places.map((place) => path.join(dir, place, file)));
  }
  const inside = (place) => { try { return fs.readdirSync(path.join(dir, place)).filter((one) => one.endsWith('.node')).sort().map((one) => path.join(dir, place, one)); } catch { return []; } };
  const libc = process.platform === 'linux' && !process.report?.getReport?.().header?.glibcVersionRuntime ? 'musl' : 'glibc';
  const fits = inside(`prebuilds/${process.platform}-${process.arch}`).filter((file) => {
    const tags = path.basename(file, '.node').split('.');
    const abi = tags.find((tag) => /^abi\d+$/.test(tag));
    return !tags.includes('electron') && (!abi || abi === `abi${process.versions.modules}`) && !tags.includes(libc === 'musl' ? 'glibc' : 'musl');
  });
  return found([...inside('build/Release'), ...inside('build/Debug'), ...fits]);
}

// ---- the files of one build -----------------------------------------------------------------------

/** The files the program needs beside it. `chosen` has the names of a build before this one, in which two files wanted the same. */
class Beside {
  constructor(base, taken, chosen) {
    Object.assign(this, { base, taken: new Set(taken), chosen, files: new Map(), wanted: new Map(), watched: new Set() });
  }
  add(file, name) {
    const at = posix(name);
    this.files.set(file, at);
    if (!this.wanted.has(at)) this.wanted.set(at, new Set());
    this.wanted.get(at).add(file);
    return this.chosen?.get(file) ?? at;
  }
  /** Names for all files when some of them want the same one: in the order of their paths, so that each build has the same. */
  settled() {
    if (this.chosen || ![...this.wanted].some(([name, files]) => files.size > 1 || this.taken.has(name))) return undefined;
    const names = new Map();
    const used = new Set(this.taken);
    for (const [file, name] of [...this.files].sort(([a], [b]) => (a < b ? -1 : 1))) {
      const ext = path.posix.extname(name);
      let free = name;
      for (let i = 1; used.has(free); i++) free = `${name.slice(0, name.length - ext.length)}${i}${ext}`;
      used.add(free);
      names.set(file, free);
    }
    return names;
  }
}

/** A plugin that changes the paths of a file's own surroundings in the source to those beside the output. */
function relocate(beside, { entry, esm, filterAssetBase }) {
  const limit = filterAssetBase === undefined || filterAssetBase === false ? undefined : path.resolve(filterAssetBase);
  const within = (dir, file) => file === dir || file.startsWith(dir.endsWith(path.sep) ? dir : dir + path.sep);
  return {
    name: 'rathkit-relocate',
    setup(build) {
      build.onResolve({ filter: /^rathkit-addon:/ }, ({ path: file }) => ({ path: file.slice(14) }));
      build.onLoad({ filter: /\.(?:[cm]?[jt]s|[jt]sx)$/ }, async ({ path: file, namespace }) => {
        if (namespace && namespace !== 'file') return undefined;
        let code = await fs.promises.readFile(file, 'utf8');
        if (!/__dirname|__filename|\brequire\.main\b|import\.meta\b|require\.resolve\b|['"](?:bindings|node-gyp-build)['"]/.test(code)) return undefined;
        if (/\.(?:[cm]?ts|[jt]sx)$/.test(file)) code = (await esbuild.transform(code, { loader: /x$/.test(file) ? path.extname(file).slice(1) : 'ts', sourcefile: file, sourcemap: 'inline', jsx: 'preserve' })).code;
        let tree;
        try { tree = parseModule(code, { allowReturnOutsideFunction: true }); } catch { return undefined; }
        const names = namesOf(tree);
        // (A CommonJS file in a bundle of ES modules keeps `__dirname`, and is no CommonJS file with an `import.meta` in it.)
        const isModule = tree.body.some((one) => /^(?:Import|Export)/.test(one.type)) || /\bimport\.meta\b/.test(code);
        const own = esm && isModule;
        const FOLDER = own ? 'import.meta.dirname' : '__dirname';
        const placeOf = (name) => `(${FOLDER} + ${JSON.stringify(`/${name}`)})`;
        const known = reader(file, names);
        const dir = path.dirname(file);
        const home = packageOf(file)?.dir ?? dir;
        const edits = [];
        const change = (node, text) => edits.push([node.start, node.end, text]);
        const allowed = (to) => !limit || within(limit, to);
        /** What stands for a path with no open part. Without an answer the expression stays. */
        const fixed = (to) => {
          const kind = kindOf(to);
          if (!allowed(to) || to === file) return undefined;
          if (kind === 'file') {
            if (/\.node$/.test(to)) fs.accessSync(to);
            return placeOf(beside.add(to, path.basename(to)));
          }
          // (The folder of the file itself, of its package or above: that is how a program says where it is, and not what it reads.)
          if (kind !== 'folder' || within(to.replace(/[\\/]$/, ''), dir) || path.basename(to) === 'node_modules') return undefined;
          beside.watched.add(to);
          const from = path.basename(to);
          const all = filesOf(to);
          if (all.length === 0) return undefined;
          const listed = all.map((one) => [one, `${from}/${posix(path.relative(to, one))}`]).map(([one, name]) => [beside.add(one, name), name]);
          const [given, name] = listed[0];
          return placeOf(given.slice(0, given.length - (name.length - from.length)));
        };
        /** With open parts: the files that fit are taken along as they lie below the package, and the folder the path starts with is that of the output. */
        const open = (node, text) => {
          const start = text.slice(0, text.indexOf(LATER));
          const under = start.slice(0, Math.max(start.lastIndexOf('/'), start.lastIndexOf(path.sep)));
          if (!under || !within(home, under) || !allowed(under) || kindOf(under) !== 'folder' || path.resolve(under) === path.resolve(home) || path.resolve(under) === dir) return false;
          const fits = new RegExp(`^${posix(text).split(LATER).map((part) => part.replace(/[\\^$.*+?()[\]{}|]/g, '\\$&')).join('.*')}`);
          beside.watched.add(under);
          const all = filesOf(under).filter((one) => fits.test(posix(one)));
          if (all.length === 0) return false;
          // The first part that says where the file is becomes the same place beside the output.
          let first;
          visit(node, (part) => {
            if (first) return false;
            const answer = part !== node && known(part);
            if (answer?.placed && !(answer.text ?? answer.url).includes(LATER)) { first = [part, answer]; return false; }
            return undefined;
          });
          if (!first) return false;
          for (const one of all) beside.add(one, path.relative(home, one));
          const [part, answer] = first;
          const at = answer.url === undefined ? answer.text : fileURLToPath(answer.url);
          const below = posix(path.relative(home, at));
          const place = below ? `(${FOLDER} + ${JSON.stringify(`/${below}${/[\\/]$/.test(at) ? '/' : ''}`)})` : FOLDER;
          change(part, answer.url === undefined ? place : urlOf(below));
          return true;
        };
        const urlOf = (name) => (own ? `new URL(${JSON.stringify(`./${encodeURI(name)}`)}, import.meta.url)` : `new URL(${JSON.stringify(`./${encodeURI(name)}`)}, require("url").pathToFileURL(__filename))`);
        visit(tree, (node) => {
          if (node.type === 'Property' && node.shorthand) return false;
          if (node.type === 'MemberExpression' && node.object.type === 'MetaProperty' && !esm) {
            const name = nameOf(node.property);
            const text = { url: 'require("url").pathToFileURL(__filename).href', dirname: '__dirname', filename: '__filename' }[name];
            if (text) change(node, text);
            return false;
          }
          // (The entry is the program itself. Inside the bundle `module` is its own.)
          if (file === entry && !esm && node.type === 'BinaryExpression' && /^[!=]==?$/.test(node.operator)) {
            const isMain = (side) => side.type === 'MemberExpression' && side.object.name === 'require' && nameOf(side.property) === 'main';
            const self = (side) => side.type === 'Identifier' && side.name === 'module' && !names.isOwn('module');
            const at = isMain(node.left) && self(node.right) ? node.right : isMain(node.right) && self(node.left) ? node.left : undefined;
            if (at) { change(at, 'require.cache[__filename]'); return false; }
          }
          if (!/^(?:CallExpression|NewExpression|BinaryExpression|TemplateLiteral|MemberExpression)$/.test(node.type)) return undefined;
          if (node.type === 'CallExpression') {
            const called = moduleName(node.callee) ?? (node.callee.type === 'Identifier' ? names.moduleOf(node.callee.name)?.from : undefined);
            const given = node.arguments[0];
            const wanted = given?.type === 'ObjectExpression' ? given.properties.find((one) => one.key && nameOf(one.key) === 'bindings')?.value : given;
            const text = known(wanted)?.text;
            const addon = called === 'bindings' && text !== undefined ? addonOf(home, text) : called === 'node-gyp-build' && text !== undefined ? addonOf(path.resolve(text)) : undefined;
            if (addon) {
              change(node, `require(${JSON.stringify(`rathkit-addon:${addon}`)})`);
              return false;
            }
          }
          const answer = known(node);
          const text = answer?.text ?? answer?.url;
          if (!answer?.placed || text === undefined) return undefined;
          if (text.includes(LATER)) return open(node, answer.url === undefined ? text : text.replace(/^file:\/\/(?:\/(?=[a-z]:))?/i, '')) ? false : undefined;
          if (answer.isPathname) return undefined;
          const place = fixed(answer.url === undefined ? text : fileURLToPath(text));
          if (!place) return undefined;
          // A URL stays one, and a file's address in letters stays that.
          change(node, answer.url === undefined ? place : `new URL(${place.replace(/^\((?:__dirname|import\.meta\.dirname) \+ "\/(.*)"\)$/, (all, name) => JSON.stringify(`./${encodeURI(name)}`))}, ${own ? 'import.meta.url' : 'require("url").pathToFileURL(__filename)'})${node.type === 'NewExpression' ? '' : '.href'}`);
          return false;
        });
        if (edits.length === 0) return undefined;
        edits.sort((a, b) => b[0] - a[0]);
        for (const [start, end, text] of edits) code = code.slice(0, start) + text + code.slice(end);
        return { contents: code, loader: /\.[jt]sx$/.test(file) ? 'jsx' : 'js', watchFiles: [...beside.files.keys()], watchDirs: [...beside.watched] };
      });
    },
  };
}

// ---- the options, and what comes back --------------------------------------------------------------

const UNUSED = ['cache', 'quiet', 'debugLog', 'production', 'transpileOnly', 'customEmit'];
const KNOWN = new Set([...UNUSED, 'externals', 'filterAssetBase', 'minify', 'sourceMap', 'sourceMapRegister', 'sourceMapBasePrefix', 'assetBuilds', 'watch', 'license', 'target', 'v8cache', 'esm', 'filename', 'mainFields', 'existingAssetNames']);

/** What stays outside: names, or as the keys of an object, where `/…/` is a pattern and the value is what is asked for. */
function outside(externals) {
  const list = Array.isArray(externals) ? externals.map((name) => [name, name]) : Object.entries(externals ?? {});
  const rules = list.map(([name, to]) => [/^\/.*\/$/.test(name) && !Array.isArray(externals) ? new RegExp(name.slice(1, -1)) : name, to]);
  return {
    name: 'rathkit-outside',
    setup(build) {
      if (rules.length === 0) return;
      build.onResolve({ filter: /^[^./]/ }, ({ path: asked, kind }) => {
        if (kind === 'entry-point') return undefined;
        for (const [name, to] of rules) {
          if (typeof name === 'string' ? name !== asked : !name.test(asked)) continue;
          return { path: typeof name === 'string' ? to : asked.replace(name, to), external: true };
        }
        return undefined;
      });
    },
  };
}

/** What is not there when the program is built is asked for when it runs, as in Node: a package that may be missing is no error. */
function missing(names) {
  return {
    name: 'rathkit-missing',
    setup(build) {
      if (names.size === 0) return;
      build.onResolve({ filter: /.*/ }, ({ path: asked, namespace, kind }) => {
        if (namespace === 'rathkit-missing') return { path: asked, external: true };
        return names.has(asked) && kind !== 'entry-point' ? { path: asked, namespace: 'rathkit-missing' } : undefined;
      });
      build.onLoad({ filter: /.*/, namespace: 'rathkit-missing' }, ({ path: asked }) => ({ contents: `module.exports = require(${JSON.stringify(asked)});`, loader: 'js' }));
    },
  };
}

/** Names the sources in the errors of the program. Node does that by itself only when it is started with `--enable-source-maps`. */
const REGISTER = `const fs = require("fs"), path = require("path"), { SourceMap } = require("module"), { fileURLToPath } = require("url");
const maps = new Map();
const mapOf = (file) => {
  if (!maps.has(file)) {
    let map = null;
    try { map = new SourceMap(JSON.parse(fs.readFileSync(file + ".map", "utf8"))); } catch {}
    maps.set(file, map);
  }
  return maps.get(file);
};
if (!process.sourceMapsEnabled) Error.prepareStackTrace = (error, frames) => {
  let text;
  try { text = String(error); } catch { text = "Error"; }
  return [text, ...frames.map((frame) => {
    const given = frame.getFileName(), line = String(frame);
    if (!given) return line;
    const file = given.startsWith("file:") ? fileURLToPath(given) : given, map = path.dirname(file) === __dirname ? mapOf(file) : null;
    const from = map && map.findEntry(frame.getLineNumber() - 1, frame.getColumnNumber() - 1);
    if (!from || from.originalSource === undefined) return line;
    const place = path.resolve(path.dirname(file), from.originalSource) + ":" + (from.originalLine + 1) + ":" + (from.originalColumn + 1);
    const at = given + ":" + frame.getLineNumber() + ":" + frame.getColumnNumber();
    return line.includes(at) ? line.replace(at, () => place) : line;
  })].join("\\n    at ");
};
`;

/** The licenses of the packages in the bundle: name, license and the text of each. */
function licensesOf(metafile, cwd, entry) {
  const own = packageOf(entry)?.dir;
  const packages = new Map();
  for (const input of Object.keys(metafile.inputs)) {
    const found = packageOf(path.resolve(cwd, input));
    if (found && found.dir !== own) packages.set(found.dir, found.own);
  }
  const texts = [...packages].map(([dir, { name, license }]) => {
    const file = fs.readdirSync(dir).sort().find((one) => /^(?:licen[cs]e|copying)/i.test(one) && kindOf(path.join(dir, one)) === 'file');
    return [name, typeof license === 'object' ? license?.type : license, file && fs.readFileSync(path.join(dir, file), 'utf8')].filter(Boolean).join('\n');
  });
  return `${[...new Set(texts)].sort().join('\n\n').trimEnd()}\n`;
}

function planOf(input, options) {
  const cwd = process.cwd();
  const asked = path.resolve(cwd, String(input));
  const entry = [asked, ...['.js', '.cjs', '.mjs', '.ts', '.tsx', '.json', '/index.js', '/index.ts'].map((end) => asked + end)].find((file) => kindOf(file) === 'file') ?? (() => { try { return createRequire(path.join(cwd, 'x')).resolve(String(input)); } catch { return undefined; } })();
  if (!entry) throw Object.assign(new Error(`Cannot find module '${input}' from '${cwd}'`), { code: 'MODULE_NOT_FOUND' });
  for (const name of Object.keys(options)) if (!KNOWN.has(name)) warn(`the option "${name}" of ncc has no effect with Pack`);
  const esm = options.esm ?? (entry.endsWith('.mjs') || (!entry.endsWith('.cjs') && hasTypeModule(entry)));
  const ext = !esm && entry.endsWith('.cjs') ? '.cjs' : esm && (entry.endsWith('.mjs') || !hasTypeModule(entry)) ? '.mjs' : '.js';
  return { cwd, entry, esm, ext, filename: `${(options.filename ?? 'index').replace(/\.[cm]?js$/, '')}${ext}`, options };
}

/** The options of a build through esbuild.mjs. */
function buildOptions(plan, beside, absent) {
  const { entry, esm, filename, options, cwd } = plan;
  return {
    absWorkingDir: cwd,
    entryPoints: [entry],
    outfile: path.join(cwd, filename),
    bundle: true,
    write: false,
    metafile: true,
    logLevel: 'silent',
    platform: 'node',
    format: esm ? 'esm' : 'cjs',
    minify: !!options.minify,
    sourcemap: options.sourceMap ? 'external' : false,
    mainFields: options.mainFields ?? ['main'],
    loader: { '.node': 'copy' },
    // (Two packages may each have a `node.napi.node`.)
    assetNames: plan.alike ? '[name]-[hash]' : '[name]',
    plugins: [outside(options.externals), missing(absent), relocate(beside, { entry, esm, filterAssetBase: options.filterAssetBase })],
  };
}

/** Whether two addons have one name. From then on each has a part that is its own. */
const isAlike = (plan, errors = []) => !plan.alike && (plan.alike = errors.some(({ text }) => /share the same path/.test(text)));
const absentIn = (error) => (error?.errors ?? []).map(({ text, pluginName }) => (pluginName ? undefined : /^Could not resolve "([^"]+)"/.exec(text)?.[1]));

/** The answer of ncc from the files of a build. */
async function answerOf(plan, beside, result) {
  const { esm, ext, filename, options, cwd, entry } = plan;
  const assets = {};
  const symlinks = Object.create(null);
  let code = '';
  let map;
  for (const { path: file, contents, text } of result.outputFiles) {
    const name = posix(path.relative(cwd, file));
    if (name === filename) code = text;
    else if (name === `${filename}.map`) map = text;
    else assets[name] = { source: Buffer.from(contents), permissions: readable | (name.endsWith('.node') ? 0o111 : 0) };
  }
  for (const [file, name] of beside.files) {
    const at = beside.chosen?.get(file) ?? name;
    let source = await fs.promises.readFile(file);
    const permissions = (await fs.promises.stat(file)).mode;
    if (options.assetBuilds && /\.(?:[cm]?js|ts)$/.test(file) && !/\.d\.ts$/.test(file)) {
      const built = await once(planOf(file, { ...options, assetBuilds: false, watch: false, filename: path.basename(at), license: '', v8cache: false }));
      source = built.code;
      for (const [other, one] of Object.entries(built.assets)) assets[other] ??= one;
    }
    assets[at] = { source, permissions };
  }
  if (map !== undefined) {
    const made = JSON.parse(map);
    const prefix = options.sourceMapBasePrefix ?? '../';
    made.sources = made.sources.map((source) => (/^[a-z]+:/i.test(source) ? source : prefix + source));
    map = JSON.stringify(made);
  }
  let hashbang = '';
  code = code.replace(/^#!.*\r?\n/, (line) => { hashbang = line; return ''; });
  const shift = (lines) => { if (map !== undefined && lines > 0) { const made = JSON.parse(map); made.mappings = ';'.repeat(lines) + made.mappings; map = JSON.stringify(made); } };
  if (options.v8cache && !esm) {
    const script = new vm.Script(`(function (exports, require, module, __filename, __dirname) { ${code}\n})`, { filename: `${filename}.cache${ext}` });
    assets[`${filename}.cache`] = { source: script.createCachedData(), permissions: readable };
    assets[`${filename}.cache${ext}`] = { source: code, permissions: readable };
    code = `const { readFileSync, writeFileSync } = require('fs'), { Script } = require('vm'), { wrap } = require('module');
const basename = __dirname + ${JSON.stringify(`/${filename}`)};
const source = readFileSync(basename + ${JSON.stringify(`.cache${ext}`)}, 'utf-8');
const cachedData = !process.pkg && require('process').platform !== 'win32' && readFileSync(basename + '.cache');
const scriptOpts = { filename: basename + ${JSON.stringify(`.cache${ext}`)}, columnOffset: -62 };
if (cachedData) scriptOpts.cachedData = cachedData;
const script = new Script(wrap(source), scriptOpts);
(script.runInThisContext())(exports, require, module, __filename, __dirname);
if (cachedData) process.on('exit', () => { try { writeFileSync(basename + '.cache', script.createCachedData()); } catch {} });
`;
  }
  if (map !== undefined && (options.sourceMapRegister ?? true)) {
    const register = `sourcemap-register${esm ? '.cjs' : ext}`;
    code = `${esm ? `import './${register}';` : `require('./${register}');`}\n${code}`;
    shift(1);
    assets[register] = { source: Buffer.from(REGISTER), permissions: readable };
  }
  if (hashbang) { code = hashbang + code; shift(1); }
  if (map !== undefined) {
    code = `${code.replace(/\n$/, '')}\n//# sourceMappingURL=${filename}.map`;
    assets[`${filename}.map`] = { source: map, permissions: readable };
  }
  // (Beside a package of ES modules the file says itself what it is.)
  if (esm && ext === '.js') assets['package.json'] ??= { source: `${JSON.stringify({ type: 'module' }, null, 2)}\n`, permissions: readable };
  if (options.license) assets[options.license] = { source: Buffer.from(licensesOf(result.metafile, cwd, entry)), permissions: readable };
  return { code, map, assets, symlinks, stats: statsOf(result.metafile) };
}

/** `stats.toJson()` with the modules, for those who ask which files are in the bundle. */
const statsOf = (metafile) => ({ toJson: () => ({ modules: Object.entries(metafile.inputs).map(([name, { bytes }]) => ({ name: `./${name}`, identifier: path.resolve(name), size: bytes })), errors: [], warnings: [] }) });

async function once(plan) {
  const absent = new Set();
  const names = [plan.filename, ...(plan.options.existingAssetNames ?? [])];
  let chosen;
  for (;;) {
    const beside = new Beside(plan.cwd, names, chosen);
    let result;
    try {
      result = await esbuild.build(buildOptions(plan, beside, absent));
    } catch (error) {
      if (isAlike(plan, error.errors)) continue;
      const list = absentIn(error);
      const found = list.filter((name) => name !== undefined && !absent.has(name));
      if (found.length === 0 || list.includes(undefined)) throw error;
      for (const name of found) absent.add(name);
      continue;
    }
    chosen = beside.settled();
    if (!chosen) return answerOf(plan, beside, result);
  }
}

/** With `watch`: an answer for each build, and a way to end it. */
function watched(plan) {
  let tell;
  let starts;
  let last;
  let first = true;
  let closed = false;
  let context;
  const give = (answer) => { if (tell) tell(answer); else last = answer; };
  const begin = async () => {
    const absent = new Set();
    let beside;
    const own = {
      name: 'rathkit-again',
      setup(build) {
        build.onStart(() => {
          beside.files.clear();
          beside.wanted.clear();
          if (!first) starts?.();
        });
        build.onEnd(async (result) => {
          first = false;
          try {
            if (result.errors.length > 0) {
              if (isAlike(plan, result.errors)) return again([]);
              const list = absentIn(result);
              if (!list.includes(undefined) && list.some((name) => !absent.has(name))) return again(list);
              throw Object.assign(new Error(result.errors.map(({ text, location }) => (location ? `${location.file}:${location.line}:${location.column}: ${text}` : text)).join('\n')), { errors: result.errors });
            }
            const chosen = beside.settled();
            if (chosen) return again([], chosen);
            give(await answerOf(plan, beside, result));
          } catch (err) { give({ err }); }
          return undefined;
        });
      },
    };
    const again = (list, chosen) => {
      for (const name of list) absent.add(name);
      const old = context;
      setImmediate(async () => { await old?.dispose(); if (!closed) await open(chosen); });
    };
    const open = async (chosen) => {
      beside = new Beside(plan.cwd, [plan.filename], chosen);
      const options = buildOptions(plan, beside, absent);
      options.plugins.push(own);
      context = await esbuild.context(options);
      await context.watch();
    };
    await open();
  };
  begin().catch((err) => give({ err }));
  return {
    handler(call) { tell = call; if (last) { const answer = last; last = undefined; call(answer); } },
    rebuild(call) { starts = call; },
    close() { closed = true; context?.dispose(); },
  };
}

export function ncc(input, options = {}) {
  // (A file that is not there is said at once, and not by the promise.)
  const plan = planOf(input, options);
  return options.watch ? watched(plan) : once(plan);
}
