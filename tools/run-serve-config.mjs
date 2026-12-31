// Tests for `server` of a Vite config under `rkp serve`: port, strictPort, host, https, headers, allowedHosts, cors, hmr.overlay and open, that a
// flag of the command line comes first, and that keys and settings of the project are not served.
//   node tools/run-serve-config.mjs
import { spawn } from 'node:child_process';
import http from 'node:http';
import https from 'node:https';
import net from 'node:net';
import { chmodSync, existsSync, mkdtempSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { tmpdir } from 'node:os';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const bin = process.env.RATHKIT_PACK_BIN ?? join(root, 'target', 'release', 'rkp');
const dir = mkdtempSync(join(tmpdir(), 'serve-config-'));
let checks = 0;
const check = (cond, what, detail = '') => {
  checks++;
  if (!cond) throw new Error(`${what}${detail === '' ? '' : `\n  ${typeof detail === 'string' ? detail : JSON.stringify(detail)}`}`);
};
const until = async (cond, what, ms = 15000) => {
  for (const from = Date.now(); !cond(); ) {
    if (Date.now() - from > ms) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 25));
  }
};
mkdirSync(join(dir, 'public'));
writeFileSync(join(dir, 'main.js'), 'console.log("main");\n');
writeFileSync(join(dir, 'data.json'), '{}\n');
for (const name of ['server.key', 'server.pem', 'store.P12', '.env', 'public/shown.pem']) writeFileSync(join(dir, name), 'SECRET\n');

const started = [];
let number = 0;
const serve = async (server, { args = [], env = {} } = {}) => {
  const config = `c${number++}.config.mjs`;
  writeFileSync(join(dir, config), `export default { server: ${server} };\n`);
  const child = spawn(bin, ['serve', 'main.js', '--config', config, ...args], { cwd: dir, stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, BROWSER: 'none', RATHKIT_CERT_DIR: join(dir, 'certs'), ...env } });
  started.push(child);
  const said = { out: '', err: '', code: null };
  child.stdout.on('data', (d) => (said.out += d));
  child.stderr.on('data', (d) => (said.err += d));
  // (`close`: all that it said has come in.)
  child.on('close', (code) => (said.code = code));
  await until(() => said.code !== null || /serving at .*\n/.test(said.out), 'the server');
  const url = said.out.match(/serving at (https?:\/\/[^\s]+)/)?.[1];
  return { url: url && new URL(url), said, stop: () => new Promise((r) => (said.code === null ? (child.on('close', r), child.kill()) : r())) };
};
/** For a request over HTTPS: only the certificate this server made is trusted. */
const trusted = () => ({ ca: readFileSync(join(dir, 'certs', 'dev-cert.pem')), servername: 'localhost' });
const get = (url, path, headers = {}) =>
  new Promise((resolve, reject) => {
    const req = (url.protocol === 'https:' ? https : http).get({ hostname: '127.0.0.1', port: url.port, path, headers: { host: url.host, ...headers }, ...(url.protocol === 'https:' ? trusted() : {}), agent: false }, (res) => {
      let text = '';
      res.on('data', (d) => (text += d));
      res.on('end', () => resolve({ status: res.statusCode, headers: res.headers, text, certificate: res.socket.getPeerCertificate?.() }));
    });
    req.on('error', reject);
    req.setTimeout(10000, () => req.destroy(new Error(`GET ${path}: nothing in 10 s`)));
  });
/** Two ports in a row that are free, and one that is held. */
const holdPort = async () => {
  for (;;) {
    const held = net.createServer();
    await new Promise((r) => held.listen(0, '127.0.0.1', r));
    const { port } = held.address();
    const next = net.createServer();
    const free = port < 65535 && (await new Promise((r) => next.once('error', () => r(false)).listen(port + 1, '127.0.0.1', () => next.close(() => r(true)))));
    if (free) return { port, release: () => new Promise((r) => held.close(r)) };
    await new Promise((r) => held.close(r));
  }
};

let failed;
let passed = false;
try {
  const { port, release } = await holdPort();
  {
    const taken = await serve(`{ port: ${port}, strictPort: true }`);
    check(taken.said.code !== null && taken.said.code !== 0 && taken.said.err.includes(String(port)), 'strictPort: a port that is taken is an error', taken.said);
    const flag = await serve(`{ port: ${port + 1} }`, { args: ['--port', String(port)] });
    check(flag.said.code !== null && flag.said.code !== 0, 'a port of the command line comes first, and is that port or an error', flag.said);
    const next = await serve(`{ port: ${port} }`);
    check(Number(next.url?.port) > port, 'the next free port is taken', next.said);
    await next.stop();
    await release();
    // The other address of `localhost` counts too: a browser may ask that one first.
    const six = net.createServer();
    if (await new Promise((r) => six.once('error', () => r(false)).listen(port, '::1', () => r(true)))) {
      const other = await serve(`{ port: ${port}, strictPort: true }`);
      check(other.said.code !== null && other.said.code !== 0, 'a port that is taken at [::1] alone is an error too', other.said);
      await new Promise((r) => six.close(r));
    }
    const own = await serve(`{ port: ${port} }`);
    check(Number(own.url?.port) === port, 'the port of the config', own.said);
    await own.stop();
  }
  {
    const { url, stop } = await serve(`{ headers: { 'x-own': 'yes', 'cache-control': 'max-age=5' }, allowedHosts: ['.example.test', 'one.test'], cors: { origin: ['https://friend.test'] }, hmr: { overlay: false } }`, { args: ['--port', '0'] });
    for (const path of ['/', '/main.js', '/data.json', '/nothing-there']) check((await get(url, path)).headers['x-own'] === 'yes', `headers: ${path}`);
    check((await get(url, '/data.json')).headers['cache-control'] === 'no-store', 'headers: what the server sets itself is not said twice');
    for (const [host, status] of [['example.test', 200], ['a.b.example.test:80', 200], ['ONE.test', 200], ['two.one.test', 403], ['badexample.test', 403], ['evil.test', 403]]) check((await get(url, '/', { host })).status === status, `allowedHosts: ${host} is ${status}`);
    const friend = await get(url, '/data.json', { origin: 'https://friend.test' });
    check(friend.status === 200, 'cors: an origin that is named', friend);
    for (const path of ['/', '/main.js', '/data.json']) check((await get(url, path, { origin: 'https://friend.test' })).headers['access-control-allow-origin'] === 'https://friend.test', `cors: the origin is answered for ${path}`);
    check((await get(url, '/data.json')).headers['access-control-allow-origin'] === undefined, 'cors: nothing is said to who does not ask');
    check((await get(url, '/data.json', { origin: 'https://evil.test' })).status === 403, 'cors: one that is not');
    check((await get(url, '/__rathkit/client.js')).text.includes('const overlays = false;'), 'hmr.overlay: false');
    for (const path of ['/server.key', '/server.pem', '/store.P12', '/%73erver.key', '/.env', '/public/../server.key', '/c0.config.mjs/../server.key']) check((await get(url, path)).status === 404, `${path} is not served`);
    check((await get(url, '/shown.pem')).status === 200, 'a file of public/ is');
    await stop();
  }
  {
    mkdirSync(join(dir, 'other'), { recursive: true });
    writeFileSync(join(dir, 'other', 'mine.txt'), 'mine');
    const { url, stop } = await serve("{}, publicDir: 'other'");
    check((await get(url, '/mine.txt')).text === 'mine', 'publicDir: a file of the folder it names');
    check((await get(url, '/shown.pem')).status === 404, 'publicDir: and none of public/');
    await stop();
  }
  {
    const { url, stop } = await serve('{}', { args: ['--port', '0'] });
    check((await get(url, '/', { host: 'example.test' })).status === 403, 'without allowedHosts a foreign name is refused');
    check((await get(url, '/__rathkit/client.js')).text.includes('const overlays = true;'), 'the overlay is there without a setting');
    check((await get(url, '/data.json', { origin: 'https://friend.test' })).status === 403, 'without cors another site is refused');
    await stop();
  }
  {
    const all = await serve('{ allowedHosts: true, host: true }', { args: ['--port', '0'] });
    check(all.url.hostname === '0.0.0.0' && (await get(all.url, '/', { host: 'any.test' })).status === 200, 'host: true and allowedHosts: true', all.said);
    check((await get(all.url, '/data.json')).status === 404, 'a server others can reach has only public/ of the files');
    await all.stop();
    const flag = await serve('{ host: true }', { args: ['--port', '0', '--host', 'localhost'] });
    check(flag.url.hostname === 'localhost', 'a host of the command line comes first', flag.said);
    await flag.stop();
  }
  {
    const secure = await serve('{ https: true }', { args: ['--port', '0'] });
    check(secure.url.protocol === 'https:' && (await get(secure.url, '/main.js')).status === 200, 'https', secure.said);
    await secure.stop();
    const made = readdirSync(join(dir, 'certs')).map((f) => join(dir, 'certs', f));
    const cert = made.find((f) => readFileSync(f, 'utf8').includes('BEGIN CERTIFICATE'));
    const key = made.find((f) => /BEGIN [A-Z ]*PRIVATE KEY/.test(readFileSync(f, 'utf8')));
    const files = await serve(`{ https: { cert: ${JSON.stringify(cert)}, key: ${JSON.stringify(key)} } }`, { args: ['--port', '0'], env: { RATHKIT_CERT_DIR: join(dir, 'other-certs') } });
    check((await get(files.url, '/')).status === 200 && !existsSync(join(dir, 'other-certs')), 'https: the files of the config are used', files.said);
    await files.stop();
  }
  if (process.platform !== 'win32') {
    const browser = join(dir, 'browser.sh');
    writeFileSync(browser, `#!/bin/sh\necho "$1" >> "${join(dir, 'opened')}"\n`);
    chmodSync(browser, 0o755);
    const { url, stop } = await serve(`{ open: '/data.json' }`, { args: ['--port', '0'], env: { BROWSER: browser } });
    const opened = () => (existsSync(join(dir, 'opened')) ? readFileSync(join(dir, 'opened'), 'utf8') : '');
    await until(() => opened().includes('\n'), 'the browser');
    check(opened() === `${url.href}data.json\n`, 'open: the page of the config', opened());
    // A changed config starts the server again; the page is open already.
    writeFileSync(join(dir, `c${number - 1}.config.mjs`), `export default { server: { open: true, headers: { 'x-again': 'yes' } } };\n`);
    for (let i = 0; i < 200 && (await get(url, '/').catch(() => null))?.headers['x-again'] !== 'yes'; i++) await new Promise((r) => setTimeout(r, 50));
    check((await get(url, '/')).headers['x-again'] === 'yes', 'a changed config is used, at the same address');
    check(opened().split('\n').length === 2, 'and nothing is opened again', opened());
    await stop();
  }
  passed = true;
} catch (error) {
  failed = error;
}
for (const child of started) child.kill('SIGKILL');
try {
  rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
} catch (error) {
  if (process.platform !== 'win32') throw error;
}
if (!passed) {
  // One line, whatever a request had in it.
  console.log(`FAIL serve config: ${failed.message.replace(/\n|\r/g, ' ')}`);
  process.exit(1);
}
console.log(`serve config: all ${checks} checks pass`);
process.exit(0);
