// Tests for `rkp serve` with html pages as entries: the scripts and style sheets a page names are built, wherever the page is; edits of the page; addresses
// that a router in the page answers; with and without --hmr. And that the launcher of the npm package stops the server when it is stopped.
//   node tools/run-serve-pages.mjs
import { spawn } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { tmpdir } from 'node:os';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const bin = process.env.RATHKIT_PACK_BIN ?? join(root, 'target', 'release', process.platform === 'win32' ? 'rkp.exe' : 'rkp');
const dir = mkdtempSync(join(tmpdir(), 'serve-pages-'));
let checks = 0;
const check = (ok, what, detail = '') => {
  checks++;
  if (!ok) throw new Error(`${what}${detail === '' ? '' : `\n${typeof detail === 'string' ? detail : JSON.stringify(detail)}`}`);
};
const pause = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (test, what, detail = () => '') => {
  for (const end = Date.now() + 15000; Date.now() < end; await pause(30)) if (await test()) return;
  throw new Error(`timed out: ${what}\n${detail()}`);
};
const write = (name, text) => {
  mkdirSync(dirname(join(dir, name)), { recursive: true });
  writeFileSync(join(dir, name), text);
};
const page = (title, ...tags) => `<!doctype html><html><head><title>${title}</title>${tags.join('')}</head><body><img src="./logo.svg"></body></html>\n`;
const script = (src) => `<script type="module" src="${src}"></script>`;
write('web/index.html', page('Shop', '<link rel="stylesheet" href="./page.css">', script('./main.ts')));
write('web/about.html', page('About', script('/web/about.ts')));
write('web/main.ts', "import { shared } from './shared';\nconst one: string = 'main-1';\nconsole.log(one, shared.count++);\n");
write('web/about.ts', "import { shared } from './shared';\nconst two: string = 'about-1';\nconsole.log(two, shared.count++);\n");
write('web/extra.ts', "const three: string = 'extra-1';\nconsole.log(three);\n");
write('web/shared.ts', "import mark from './mark.svg';\nconsole.log(mark);\nexport const shared: { count: number } = { count: 0 };\nconsole.log('shared-once');\n");
write('web/page.css', "@import './base.css';\n.page { color: red; }\n");
write('web/base.css', '.base { margin: 0; }\n');
write('web/mark.svg', '<svg xmlns="http://www.w3.org/2000/svg" id="mark"/>');
write('web/logo.svg', '<svg xmlns="http://www.w3.org/2000/svg"/>');
write('web/empty.html', page('Empty'));

const started = [];
const serve = async (args, command = bin, before = []) => {
  const child = spawn(command, [...before, 'serve', ...args, '--port', '0'], { cwd: dir, stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, RATHKIT_PACK_BIN: bin } });
  started.push(child);
  const said = { text: '', code: null };
  for (const stream of [child.stdout, child.stderr]) stream.on('data', (d) => (said.text += d));
  child.on('exit', (code) => (said.code = code ?? 'signal'));
  await until(() => said.code !== null || /serving at \S+\n/.test(said.text), 'the server', () => said.text);
  const url = /serving at (\S+)\//.exec(said.text)?.[1];
  const get = async (path, accept = '*/*') => {
    const answer = await fetch(url + path, { redirect: 'manual', headers: { accept } });
    return { status: answer.status, type: answer.headers.get('content-type'), to: answer.headers.get('location'), text: await answer.text() };
  };
  return { url, said, get, child, stop: () => new Promise((r) => (said.code === null ? (child.on('exit', r), child.kill()) : r())) };
};
/** The scripts of a page that are not the server's own, with their code. */
const scripts = async (server, html) => Promise.all([...html.matchAll(/<script type="module" src="(\/(?!__rathkit)[^"]+)"/g)].map(async (m) => ({ src: m[1], ...(await server.get(m[1])) })));

let failed;
try {
  for (const flags of [[], ['--hmr']]) {
    const name = flags[0] ?? 'plain';
    write('web/index.html', page('Shop', '<link rel="stylesheet" href="./page.css">', script('./main.ts')));
    write('web/main.ts', "import { shared } from './shared';\nconst one: string = 'main-1';\nconsole.log(one, shared.count++);\n");
    const server = await serve(['web/index.html', 'web/about.html', ...flags]);
    const { get } = server;
    const first = await get('/');
    check(first.status === 302 && first.to === '/web/', `${name}: / leads to the page`, first);
    const shop = await get('/web/');
    check(shop.status === 200 && shop.text.includes('<title>Shop</title>') && shop.text.includes('/__rathkit/client.js'), `${name}: the page, with the reload client`, shop);
    const [main, ...others] = await scripts(server, shop.text);
    check(others.length === 0 && main.status === 200 && /javascript/.test(main.type) && main.text.includes('main-1') && !main.text.includes(': string'), `${name}: its script is built`, { main, shop });
    check(!shop.text.includes('./page.css'), `${name}: the style sheet as it was written is gone`, shop.text);
    const sheets = await Promise.all([...shop.text.matchAll(/href="(\/[^"]+\.css)"/g)].map((m) => get(m[1])));
    const css = sheets.map((s) => s.text).join('\n');
    check(css.includes('.page') && css.includes('.base') && !css.includes('@import'), `${name}: the style sheet is built`, css);
    check((await get('/web/logo.svg')).status === 200, `${name}: a picture beside the page`);
    // The address of a picture that a script imports is good from any page.
    const everything = (await Promise.all([main.src, ...[...main.text.matchAll(/["']\.\/([^"']+\.js)["']/g)].map((m) => '/' + m[1])].map((f) => get(f)))).map((f) => f.text).join('\n');
    const mark = /["']([^"']*mark-[^"']*\.svg)["']/.exec(everything)?.[1];
    check(mark?.startsWith('/') && (await get(mark)).text.includes('id="mark"'), `${name}: a picture a script imports`, { mark, everything });
    const about = await get('/web/about.html');
    const [other] = await scripts(server, about.text);
    check(about.text.includes('<title>About</title>') && other.text.includes('about-1'), `${name}: the second page has its own script`, about);
    const route = await get('/orders/12', 'text/html,*/*');
    check(route.status === 200 && route.text.includes('<title>Shop</title>') && (await scripts(server, route.text))[0]?.src === main.src, `${name}: an address for a router in the page`, route);
    check((await get('/orders/12')).status === 404 && (await get('/web/nothing.js', 'text/html')).status === 404, `${name}: a file that is not there is not the page`);

    const messages = [];
    const stream = new AbortController();
    fetch(server.url + '/__rathkit/events', { signal: stream.signal }).then(async (r) => {
      for await (const part of r.body) messages.push(Buffer.from(part).toString());
    }).catch(() => {});
    await until(() => messages.length > 0, `${name}: the page hears the server`);
    write('web/main.ts', "import { shared } from './shared';\nconst one: string = 'main-2';\nconsole.log(one, shared.count++);\n");
    await until(async () => (await get(main.src)).text.includes('main-2'), `${name}: an edited script`, () => server.said.text);
    await until(() => messages.join('').includes(name === 'plain' ? 'full-reload' : 'main-2'), `${name}: the page is told`, () => messages.join(''));
    messages.length = 0;
    write('web/index.html', page('Shop again', '<link rel="stylesheet" href="./page.css">', script('./main.ts')));
    await until(() => messages.join('').includes('full-reload'), `${name}: an edited page loads again`, () => messages.join('') + server.said.text);
    check((await get('/web/')).text.includes('Shop again') && !server.said.text.includes('starting again'), `${name}: its new text, from the same server`, server.said.text);
    stream.abort();
    write('web/index.html', page('Shop', script('./main.ts'), script('./extra.ts')));
    await until(async () => {
      const now = await get('/web/').catch(() => null);
      const all = now?.status === 200 ? await scripts(server, now.text).catch(() => []) : [];
      return all.length === 2 && all.some((s) => /javascript/.test(s.type) && s.text.includes('extra-1') && !s.text.includes(': string'));
    }, `${name}: a script that is added to the page is built`, () => server.said.text);
    await server.stop();
  }
  {
    // One page, two scripts: what both import is there once.
    write('web/index.html', page('Shop', script('./main.ts'), script('./about.ts')));
    const server = await serve(['web/index.html']);
    const files = await scripts(server, (await server.get('/web/')).text);
    check(files.length === 2 && files.every((f) => !f.text.includes('shared-once')), 'two scripts of a page share their modules', files);
    await server.stop();
  }
  {
    const none = await serve(['web/empty.html']);
    check(none.said.code === 1 && none.said.text.includes('no <script type="module"'), 'a page without a script is an error', none.said);
    const missing = await serve(['web/not-there.html']);
    check(missing.said.code === 1 && missing.said.text.includes('web/not-there.html'), 'so is one that is not there', missing.said);
  }
  {
    // At the top of the project, `/` is the page itself; with a script as the entry too, and its edits load it again.
    write('index.html', page('Top', script('./web/main.ts')));
    for (const entry of ['index.html', 'web/main.ts']) {
      const server = await serve([entry]);
      const top = await server.get('/');
      check(top.status === 200 && top.text.includes('Top') && (await scripts(server, top.text))[0]?.text.includes('main-2'), `${entry}: / is the page`, top);
      await server.stop();
    }
  }
  if (process.platform !== 'win32') {
    const pack = join(dir, 'pack');
    cpSync(join(root, 'npm', 'pack'), pack, { recursive: true });
    for (const signal of ['SIGTERM', 'SIGINT']) {
      const server = await serve(['index.html'], process.execPath, [join(pack, 'bin', 'rkp.js')]);
      check((await server.get('/')).status === 200, 'through the launcher');
      server.child.kill(signal);
      await until(() => server.said.code !== null, `${signal}: the launcher ends`);
      await until(() => server.get('/').then(() => false, () => true), `${signal} to the launcher ends the server`);
    }
  }
} catch (error) {
  failed = error;
}
for (const child of started) child.kill('SIGKILL');
try {
  rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
} catch {}
if (failed) {
  console.log(`FAIL serve pages: ${failed.message}`);
  process.exit(1);
}
console.log(`serve pages: all ${checks} checks pass`);
process.exit(0);
