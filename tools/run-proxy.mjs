// Tests for `server.proxy` of a Vite config under `rkp serve`: a target of its own answers what the rules pass on, over HTTP and HTTPS, with event
// streams, large bodies and WebSockets, and a page of another site gets nothing.
//   node tools/run-proxy.mjs
import { spawn } from 'node:child_process';
import crypto from 'node:crypto';
import http from 'node:http';
import https from 'node:https';
import net from 'node:net';
import tls from 'node:tls';
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync, rmSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { tmpdir } from 'node:os';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const bin = process.env.RATHKIT_PACK_BIN ?? join(root, 'target', 'release', 'rkp');
const dir = mkdtempSync(join(tmpdir(), 'proxy-'));
let checks = 0;
const check = (cond, what, detail = '') => {
  checks++;
  if (!cond) throw new Error(`${what}${detail === '' ? '' : `\n  ${typeof detail === 'string' ? detail : JSON.stringify(detail)}`}`);
};
const within = (promise, what, ms = 10000) => Promise.race([promise, new Promise((_, no) => setTimeout(() => no(new Error(`${what}: nothing in ${ms} ms`)), ms).unref())]);

// ---- the target ----------------------------------------------------------------------------------------------
let gone = 0;
const reached = [];
const target = http.createServer((req, res) => {
  reached.push(req.url);
  if (req.url.startsWith('/api/events')) {
    res.writeHead(200, { 'content-type': 'text/event-stream' });
    res.write('data: one\n\n');
    res.on('close', () => gone++);
    // The second comes only when the first has been read (`/api/next`): an answer that is held back until it is whole never ends.
    target.once('next', () => res.write('data: two\n\n'));
    return;
  }
  if (req.url.startsWith('/api/next')) target.emit('next');
  if (req.url.startsWith('/api/moved')) return void res.writeHead(302, { location: `http://${req.headers.host}/api/there`, 'set-cookie': ['a=1; Domain=target.test; Path=/', 'b=2; Path=/api'] }).end();
  if (req.url.startsWith('/api/none')) return void res.writeHead(204).end();
  const hash = crypto.createHash('sha256');
  let length = 0;
  req.on('data', (chunk) => (hash.update(chunk), (length += chunk.length)));
  req.on('end', () => {
    const { 'x-rathkit-pack-proxy': token, ...headers } = req.headers;
    res.writeHead(req.url.includes('teapot') ? 418 : 200, { 'content-type': 'application/json', 'X-Target': 'yes' });
    res.end(JSON.stringify({ method: req.method, url: req.url, headers, token: token ?? null, length, hash: hash.digest('hex') }));
  });
});
// A WebSocket as far as this goes: the handshake, and then what comes in goes back.
target.on('upgrade', (req, socket, head) => {
  const accept = crypto.createHash('sha1').update(req.headers['sec-websocket-key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest('base64');
  socket.write(`HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-accept: ${accept}\r\n\r\nhello ${req.url} from ${req.headers.origin};`);
  if (head.length) socket.write(head);
  socket.on('data', (d) => socket.write(d));
  socket.on('error', () => {});
});
await new Promise((r) => target.listen(0, '127.0.0.1', r));
const port = target.address().port;
// A port nothing listens on. (One that was just closed: a fixed low one is not refused at once on every machine.)
const closed = await new Promise((r) => {
  const other = net.createServer().listen(0, '127.0.0.1', () => {
    const { port: free } = other.address();
    other.close(() => r(free));
  });
});

// ---- the project ---------------------------------------------------------------------------------------------
mkdirSync(join(dir, 'public'));
writeFileSync(join(dir, 'main.js'), 'console.log("main");\n');
writeFileSync(join(dir, 'public', 'local.txt'), 'a file of the project\n');
writeFileSync(join(dir, 'index.html'), '<!doctype html><title>the page</title><script type="module" src="/main.js"></script>\n');
// Without functions or patterns among the rules, and without a plugin, nothing is asked of the config for a request that no rule is about.
writeFileSync(join(dir, 'plain.config.mjs'), `export default { server: { proxy: { '/api': 'http://127.0.0.1:${port}', '/ws': { target: 'ws://127.0.0.1:${port}' } } } };\n`);
writeFileSync(join(dir, 'full.config.mjs'), `
const target = 'http://127.0.0.1:${port}';
export default {
  plugins: [
    { name: 'more-rules', config: () => ({ server: { proxy: { '/from-plugin': { target } } } }) },
    { name: 'first', configureServer: (server) => { server.middlewares.use('/api/mine', (req, res) => res.end('the middleware')); } },
  ],
  server: { proxy: {
    '/api/kept': { target },
    '/api/moved': { target, autoRewrite: true, cookieDomainRewrite: { 'target.test': 'page.test' }, cookiePathRewrite: '/' },
    '/api': target,
    '/strip': { target: target + '/base', changeOrigin: true, rewrite: (path) => path.replace(/^\\/strip/, ''), headers: { 'x-added': 'by the rule' } },
    '^/v\\\\d+/': { target, xfwd: true },
    '/spa': { target, bypass: (req) => (req.headers.accept?.includes('html') ? '/index.html' : req.url.includes('no') ? false : undefined) },
    '/hooked': { target, configure: (proxy) => {
      proxy.on('proxyReq', (out) => out.setHeader('x-hook', 'asked'));
      proxy.on('proxyRes', (from) => { from.headers['x-hook'] = 'answered'; delete from.headers['x-target']; });
    } },
    '/down': { target: 'http://127.0.0.1:${closed}' },
    '/socket': { target, ws: true, rewriteWsOrigin: true },
  } },
};
`);

const started = [];
const serve = async (...args) => {
  const child = spawn(bin, ['serve', 'main.js', '--port', '0', ...args], { cwd: dir, stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, RATHKIT_CERT_DIR: join(dir, 'certs') } });
  started.push(child);
  const said = { err: '' };
  child.stderr.on('data', (d) => (said.err += d));
  const base = await within(new Promise((resolve, reject) => {
    let out = '';
    child.stdout.on('data', (d) => {
      const m = (out += d).match(/serving at (https?:\/\/[^\s]+)/);
      if (m) resolve(new URL(m[1]));
    });
    child.on('exit', () => reject(new Error(`the server stopped\n${said.err}`)));
  }), 'the server did not start', 30000);
  return { base, said, child };
};
/** For a request over HTTPS: only the certificate this server made is trusted. */
const trusted = () => ({ ca: readFileSync(join(dir, 'certs', 'dev-cert.pem')), servername: 'localhost' });
/** One request, and its whole answer. */
const ask = (base, path, { method = 'GET', headers = {}, body, onFirst } = {}) =>
  within(new Promise((resolve, reject) => {
    const req = (base.protocol === 'https:' ? https : http).request({ hostname: '127.0.0.1', port: base.port, path, method, headers: { host: base.host, ...headers }, ...(base.protocol === 'https:' ? trusted() : {}), agent: false }, (res) => {
      let text = '';
      res.on('data', (d) => {
        text += d;
        onFirst?.(text, req);
      });
      res.on('error', reject);
      res.on('end', () => resolve({ status: res.statusCode, headers: res.headers, raw: res.rawHeaders, text, json: () => JSON.parse(text) }));
    });
    req.on('error', reject);
    req.end(body);
  }), `${method} ${path}`);
/** A handshake, then a message: what came back. */
const socketTo = (base, path, origin) =>
  within(new Promise((resolve, reject) => {
    const at = { host: '127.0.0.1', port: base.port };
    const socket = base.protocol === 'https:' ? tls.connect({ ...at, ...trusted(), ALPNProtocols: ['http/1.1'] }) : net.connect(at);
    let text = '';
    socket.write(`GET ${path} HTTP/1.1\r\nhost: ${base.host}\r\norigin: ${origin}\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-version: 13\r\nsec-websocket-key: ${crypto.randomBytes(16).toString('base64')}\r\n\r\n`);
    socket.on('data', (d) => {
      const before = text.includes(';');
      text += d;
      if (!before && text.includes(';')) socket.write('ping back');
      if (text.includes('ping back')) socket.destroy();
    });
    socket.on('error', reject);
    socket.on('close', () => resolve(text));
  }), `WebSocket ${path}`);

let failed;
let passed = false;
try {
  {
    const { base, child } = await serve('--config', 'plain.config.mjs');
    const got = (await ask(base, '/api/a?b=1&c=%20')).json();
    check(got.url === '/api/a?b=1&c=%20' && got.method === 'GET', 'a string rule passes the address on as it is', got);
    check(got.headers.host === `127.0.0.1:${port}`, 'a string rule tells the target its own name', got.headers);
    check(got.token === null, 'the target is not told the token', got);
    check((await ask(base, '/local.txt')).text === 'a file of the project\n', 'the files of the project are served as before');
    check((await ask(base, '/')).text.includes('the page'), 'so is the page');
    const own = await socketTo(base, '/ws/a', base.origin);
    check(own.includes('101 Switching') && own.includes('hello /ws/a') && own.endsWith('ping back'), 'a ws: target takes WebSockets', own);
    child.kill();
  }
  for (const secure of [false, true]) {
    const { base, said, child } = await serve('--config', 'full.config.mjs', ...(secure ? ['--https'] : []));
    const name = secure ? 'https: ' : '';
    check((await ask(base, '/api/kept/x')).json().headers.host === base.host, `${name}a rule keeps the Host unless it has changeOrigin`);
    check((await ask(base, '/api/mine')).text === 'the middleware', `${name}the middlewares of plugins come first`);
    check((await ask(base, '/from-plugin')).json().url === '/from-plugin', `${name}a rule of a plugin's config hook`);
    const strip = (await ask(base, '/strip/a?b')).json();
    check(strip.url === '/base/a?b' && strip.headers['x-added'] === 'by the rule', `${name}rewrite, the path of the target, and headers`, strip);
    check((await ask(base, '/v2/x')).json().headers['x-forwarded-host'] === base.host, `${name}a pattern, and xfwd`);
    check((await ask(base, '/version')).status === 404, `${name}a pattern that does not match`);
    const teapot = await ask(base, '/api/teapot', { method: 'DELETE' });
    check(teapot.status === 418 && teapot.json().method === 'DELETE' && teapot.raw.includes('X-Target') === !secure, `${name}the status, the method and the headers' names`, teapot);
    const moved = await ask(base, '/api/moved');
    check(moved.status === 302 && new URL(moved.headers.location).host === base.host, `${name}autoRewrite`, moved.headers);
    check(JSON.stringify(moved.headers['set-cookie']) === '["a=1; Domain=page.test; Path=/","b=2; Path=/"]', `${name}cookies stay apart and are rewritten`, moved.headers);
    check((await ask(base, '/api/none')).status === 204, `${name}an answer without a body`);
    const hooked = await ask(base, '/hooked');
    check(hooked.json().headers['x-hook'] === 'asked' && hooked.headers['x-hook'] === 'answered' && !hooked.headers['x-target'], `${name}hooks of configure()`, hooked);
    check((await ask(base, '/spa/deep', { headers: { accept: 'text/html' } })).text.includes('the page'), `${name}bypass: another address`);
    check((await ask(base, '/spa/no')).status === 404, `${name}bypass: false`);
    check((await ask(base, '/spa/data')).json().url === '/spa/data', `${name}bypass: nothing`);
    const down = await ask(base, '/down/x');
    // (The answer and the message come by different ways, either one first.)
    for (let i = 0; i < 200 && !said.err.includes('/down/x'); i++) await new Promise((r) => setTimeout(r, 25));
    check(down.status === 500 && /\[proxy\] \/down\/x/.test(said.err), `${name}a target that is not there is an error, and is said`, said.err);

    // Bodies: one with its length, larger than what the server takes itself, and one in pieces.
    const large = crypto.randomBytes(20 << 20);
    const sum = crypto.createHash('sha256').update(large).digest('hex');
    const whole = (await ask(base, '/api/up', { method: 'POST', body: large, headers: { 'content-length': large.length } })).json();
    check(whole.length === large.length && whole.hash === sum, `${name}a body of 20 MB`, { ...whole, sum });
    const pieces = (await ask(base, '/api/up', { method: 'PUT', body: large, headers: { 'transfer-encoding': 'chunked' } })).json();
    check(pieces.length === large.length && pieces.hash === sum, `${name}a body in pieces`, { ...pieces, sum });

    // An event stream: the first event arrives while the answer is still open, and the target hears when the page goes.
    const before = gone;
    let asked = false;
    const stream = ask(base, '/api/events', { onFirst: (text, req) => {
      if (text.includes('one') && !asked) {
        asked = true;
        ask(base, '/api/next').catch(() => {});
      }
      if (text.includes('two')) req.destroy();
    } });
    await stream.catch((error) => check(/aborted|hang up|ECONNRESET/.test(`${error.message} ${error.code}`), `${name}an event stream, with another request while it is open`, error.message));
    for (let i = 0; i < 100 && gone === before; i++) await new Promise((r) => setTimeout(r, 50));
    check(gone === before + 1, `${name}the target hears that the page has gone`);

    const ws = await socketTo(base, '/socket/a', base.origin);
    check(ws.includes('hello /socket/a') && ws.includes(`from http://127.0.0.1:${port};`) && ws.endsWith('ping back'), `${name}a WebSocket, with the origin of the target`, ws);
    check((await socketTo(base, '/api/kept', base.origin)).startsWith('HTTP/1.1 404'), `${name}a rule without ws takes none`);

    // What another site may not do with the server it may not do with the target either.
    const seen = reached.length;
    check((await ask(base, '/api/a', { method: 'POST', headers: { origin: 'https://evil.test' } })).status === 403, `${name}another site cannot send`);
    check((await ask(base, '/api/a', { headers: { host: 'evil.test' } })).status === 403, `${name}nor a name that is made to point here`);
    check((await socketTo(base, '/socket/a', 'https://evil.test')).startsWith('HTTP/1.1 403'), `${name}nor open a WebSocket`);
    check((await ask(base, '/api/a', { headers: { 'x-rathkit-pack-proxy': 'guess' } })).json().token === null, `${name}a token of the client's is dropped`);
    check(reached.length === seen + 1, `${name}nothing of that reached the target`, reached.slice(seen));
    child.kill();
  }
  passed = true;
} catch (error) {
  failed = error;
}
for (const child of started) child.kill('SIGKILL');
target.closeAllConnections();
target.close();
try {
  rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
} catch (error) {
  if (process.platform !== 'win32') throw error;
}
if (!passed) {
  // One line, whatever a request had in it.
  console.log(`FAIL proxy: ${failed.message.replace(/\n|\r/g, ' ')}`);
  process.exit(1);
}
console.log(`proxy: all ${checks} checks pass`);
process.exit(0);
