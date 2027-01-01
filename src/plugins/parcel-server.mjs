// The server behind `serveOptions` of `rkp('parcel', …)`: the files of the last build, the pages that read new ones when they are built, and what a
// `.proxyrc` passes on. It answers this machine, and the pages it gave out.
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import net from 'node:net';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { pathToFileURL } from 'node:url';

const EVENTS = '/__rkp_events';
const TYPES = {
  html: 'text/html; charset=utf-8', js: 'application/javascript; charset=utf-8', mjs: 'application/javascript; charset=utf-8', css: 'text/css; charset=utf-8', json: 'application/json', map: 'application/json', svg: 'image/svg+xml', png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif',
  webp: 'image/webp', avif: 'image/avif', ico: 'image/x-icon', woff: 'font/woff', woff2: 'font/woff2', ttf: 'font/ttf', otf: 'font/otf', wasm: 'application/wasm', txt: 'text/plain; charset=utf-8', xml: 'application/xml', webmanifest: 'application/manifest+json', mp4: 'video/mp4', webm: 'video/webm', mp3: 'audio/mpeg', pdf: 'application/pdf',
};

/** Runs in the page: new sheets are put in the place of old ones, anything else loads the page again. */
const client = (base) => {
  const shown = 'rkp-build-error';
  const source = new EventSource(base);
  source.onmessage = async ({ data }) => {
    const { type, text } = JSON.parse(data);
    document.getElementById(shown)?.remove();
    if (type === 'error') {
      console.error(text);
      const box = Object.assign(document.createElement('pre'), { id: shown, textContent: text });
      box.style.cssText = 'position:fixed;inset:0;margin:0;padding:2em;overflow:auto;z-index:2147483647;background:#1b1b1f;color:#ffb4ab;font:14px/1.5 monospace;white-space:pre-wrap';
      document.body?.append(box);
    } else if (type === 'sheets') {
      const next = new DOMParser().parseFromString(await (await fetch(location.href)).text(), 'text/html').querySelectorAll('link[rel~=stylesheet]');
      const now = document.querySelectorAll('link[rel~=stylesheet]');
      if (next.length !== now.length) return location.reload();
      now.forEach((link, at) => {
        const href = next[at].getAttribute('href');
        if (href === link.getAttribute('href')) return;
        const fresh = link.cloneNode();
        fresh.href = href;
        fresh.onload = fresh.onerror = () => link.remove();
        link.after(fresh);
      });
    } else if (type === 'reload') location.reload();
  };
};

const escaped = (text) => text.replace(/[&<>]/g, (one) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;' })[one]);
const textOf = (event) => event.diagnostics.map(({ message, codeFrames, hints }) => [message, ...(codeFrames ?? []).map(({ filePath, codeHighlights: [at] }) => `  ${filePath ?? ''}${at ? `:${at.start.line}:${at.start.column}` : ''}`), ...(hints ?? [])].join('\n')).join('\n\n');
const isOwn = (name, allowed) => name === 'localhost' || name.endsWith('.localhost') || net.isIP(name.replace(/^\[|\]$/g, '')) !== 0 || name === allowed;

/** `.proxyrc` as a list of functions in the way of connect: `(request, response, next)`. */
async function passedOn(root) {
  const find = (names) => names.map((name) => path.join(root, name)).find((file) => fs.existsSync(file));
  const script = find(['.proxyrc.js', '.proxyrc.cjs', '.proxyrc.mjs', '.proxyrc.ts']);
  const all = [];
  const use = (at, call) => { all.push(typeof at === 'function' ? ['', at] : [at.replace(/\/$/, ''), call]); return { use }; };
  if (script) {
    const own = await import(pathToFileURL(script).href);
    const set = [own.default?.default, own.default, own].find((one) => typeof one === 'function');
    if (!set) throw new Error(`${path.basename(script)} has to export a function`);
    await set({ use });
  } else {
    const file = find(['.proxyrc', '.proxyrc.json']);
    if (file) for (const [at, options] of Object.entries(JSON.parse(fs.readFileSync(file, 'utf8')))) all.push([options.pathFilter ?? options.context ?? at, forward(options), true]);
  }
  return all;
}
/** Passes a request on to `target`, with the options that http-proxy-middleware has most often. */
function forward({ target, pathRewrite = {}, changeOrigin, secure = true, headers }) {
  const to = new URL(target);
  return (request, response) => {
    const own = Object.entries(pathRewrite).find(([pattern]) => new RegExp(pattern).test(request.url));
    const url = own ? request.url.replace(new RegExp(own[0]), own[1]) : request.url;
    const passed = (to.protocol === 'https:' ? https : http).request(to, {
      method: request.method, path: to.pathname.replace(/\/$/, '') + url, headers: { ...request.headers, ...(changeOrigin && { host: to.host }), ...headers }, rejectUnauthorized: secure,
    }, (answer) => { response.writeHead(answer.statusCode, answer.headers); answer.pipe(response); });
    passed.on('error', (error) => { if (!response.headersSent) response.writeHead(502, { 'content-type': 'text/plain' }); response.end(`${target}: ${error.message}`); });
    response.on('close', () => passed.destroy());
    request.pipe(passed);
  };
}

/** Starts the server. `built(event)` is called after each build. */
export async function serve(options, planNow) {
  const { port = 1234, host, https: secure, publicUrl = '/' } = options.serveOptions;
  const base = `/${publicUrl.replace(/^\/|\/$/g, '')}/`.replace('//', '/');
  const pages = new Set();
  let event;
  let first;
  const ready = new Promise((done) => { first = done; });
  const middle = await passedOn(process.cwd());
  const reads = `<script>(${client})(${JSON.stringify(base.slice(0, -1) + EVENTS)})</script>`;

  const answer = async (request, response) => {
    const name = (request.headers.host ?? '').replace(/:\d+$/, '');
    if (!isOwn(name, host)) return response.writeHead(403, { 'content-type': 'text/plain' }).end('this name is not one of the server\'s');
    const { origin } = request.headers;
    let asks;
    try { asks = origin && new URL(origin).hostname; } catch {}
    if (asks && isOwn(asks, host)) for (const [key, value] of [['origin', origin], ['methods', 'GET, HEAD, PUT, PATCH, POST, DELETE'], ['headers', 'Origin, X-Requested-With, Content-Type, Accept, Content-Type']]) response.setHeader(`Access-Control-Allow-${key[0].toUpperCase()}${key.slice(1)}`, value);
    const { pathname } = new URL(request.url, 'http://x');
    if (pathname === base.slice(0, -1) + EVENTS) {
      response.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-store' });
      response.write(':\n\n');
      if (event?.type === 'buildFailure') response.write(`data: ${JSON.stringify({ type: 'error', text: textOf(event) })}\n\n`);
      pages.add(response);
      response.on('close', () => pages.delete(response));
      return undefined;
    }
    for (const [at, call, isPattern] of middle) {
      const fits = [at].flat().some((one) => (isPattern && one.includes('*') ? path.matchesGlob(pathname, one) : one === '' || (isPattern ? pathname.startsWith(one) : pathname === one || pathname.startsWith(`${one}/`))));
      if (!fits) continue;
      const whole = request.url;
      if (!isPattern && at) request.url = whole.slice(at.length) || '/';
      if (isPattern) return call(request, response);
      const goes = await new Promise((done, failed) => { response.on('close', () => done(false)); Promise.resolve(call(request, response, (error) => (error ? failed(error) : done(true)))).catch(failed); });
      request.url = whole;
      if (!goes) return undefined;
    }
    await ready;
    if (event.type === 'buildFailure') return response.writeHead(500, { 'content-type': TYPES.html, 'cache-control': 'no-store' }).end(`<!doctype html><title>Build error</title><body><pre>${escaped(textOf(event))}</pre>${reads}`);
    if (!['GET', 'HEAD'].includes(request.method)) return response.writeHead(405).end();
    const bundles = event.bundleGraph.getBundles();
    const dirs = [...new Set(bundles.map((bundle) => bundle.target.distDir))];
    let asked;
    try { asked = decodeURIComponent(pathname); } catch { return response.writeHead(400).end(); }
    const at = `${asked}/`.startsWith(base) ? asked.slice(base.length) : undefined;
    const inside = (dir, file) => { const whole = path.join(dir, file); return (whole === dir || whole.startsWith(dir + path.sep)) && fs.statSync(whole, { throwIfNoEntry: false })?.isFile() ? whole : undefined; };
    const file = at === undefined ? undefined : dirs.flatMap((dir) => [at, `${at}.html`, path.join(at, 'index.html')].map((one) => inside(dir, one))).find(Boolean);
    // (An address of the program's own is answered with the page, as Parcel does, whatever it looks like.)
    const stable = bundles.filter((bundle) => bundle.type === 'html' && bundle.needsStableName);
    const page = file ?? (stable.find((bundle) => bundle.name === 'index.html') ?? stable[0])?.filePath;
    if (!page) return response.writeHead(404, { 'content-type': 'text/plain' }).end('404 Not Found');
    const type = TYPES[path.extname(page).slice(1).toLowerCase()] ?? 'application/octet-stream';
    response.setHeader('cache-control', 'max-age=0, must-revalidate');
    if (!type.startsWith('text/html')) return sent(request, response, page, type);
    const html = await fs.promises.readFile(page, 'utf8');
    const head = /<head[^>]*>/i.exec(html) ?? /<html[^>]*>/i.exec(html) ?? /<!doctype[^>]*>/i.exec(html);
    const cut = head ? head.index + head[0].length : 0;
    return response.writeHead(200, { 'content-type': type }).end(request.method === 'HEAD' ? undefined : html.slice(0, cut) + reads + html.slice(cut));
  };
  const server = http.createServer((request, response) => answer(request, response).catch((error) => { if (!response.headersSent) response.writeHead(500, { 'content-type': 'text/plain' }); response.end(String(error?.message ?? error)); }));
  const listen = (...at) => new Promise((done, failed) => { server.once('error', failed); server.listen(...at, done); });
  let secured;
  if (secure) {
    await listen(0, '127.0.0.1');
    const given = JSON.stringify({ host: host ?? '0.0.0.0', port, upstream: server.address().port, cert: secure.cert, key: secure.key, names: [host].filter(Boolean) });
    // The same program that `rkp serve --https` has in front of it. It ends with its standard input.
    const script = spawnSync(process.env.RATHKIT_EXE, ['--plugin-host', 'https'], { encoding: 'utf8' }).stdout;
    secured = spawn(process.execPath, ['--input-type=module', '--eval', script, 'https', given], { stdio: ['pipe', 'pipe', 'inherit'] });
    await new Promise((done, failed) => { createInterface({ input: secured.stdout }).on('line', (line) => { if (line.startsWith('listening')) done(); }); secured.on('exit', () => failed(new Error(`Port ${port} could not be used`))); });
  } else {
    await listen(port, ...(host ? [host] : [])).catch((error) => { throw new Error(error.code === 'EADDRINUSE' ? `Port ${port} is already in use` : error.message); });
  }

  return {
    built(next) {
      const before = event;
      event = next;
      first();
      const changed = next.type === 'buildSuccess' ? [...next.changedAssets.values()] : [];
      const message = next.type === 'buildFailure' ? { type: 'error', text: textOf(next) } : before?.type === 'buildSuccess' && changed.length > 0 && changed.every((asset) => asset.type === 'css') ? { type: 'sheets' } : { type: 'reload' };
      if (before) for (const page of pages) page.write(`data: ${JSON.stringify(message)}\n\n`);
    },
    async close() {
      secured?.stdin.end();
      for (const page of pages) page.end();
      server.closeAllConnections();
      await new Promise((done) => server.close(done));
    },
  };
}

/** A file, or the part of it that a video asks for. */
function sent(request, response, file, type) {
  const { size } = fs.statSync(file);
  const [, from, to] = /^bytes=(\d*)-(\d*)$/.exec(request.headers.range ?? '') ?? [];
  const isPart = from || to;
  const start = isPart ? (from ? Number(from) : Math.max(size - Number(to), 0)) : 0;
  const end = isPart && from && to ? Math.min(Number(to), size - 1) : size - 1;
  if (isPart && start > end) return response.writeHead(416, { 'content-range': `bytes */${size}` }).end();
  response.writeHead(isPart ? 206 : 200, { 'content-type': type, 'accept-ranges': 'bytes', 'content-length': end - start + 1, ...(isPart && { 'content-range': `bytes ${start}-${end}/${size}` }) });
  if (request.method === 'HEAD' || size === 0) return response.end();
  return fs.createReadStream(file, { start, end }).pipe(response);
}
