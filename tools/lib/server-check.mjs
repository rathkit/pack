// Starts the server a framework built and asks it for pages: each must answer with 200 and hold the given text, and the scripts and sheets
// the page names must be there. No browser is needed; with one, the first page is also loaded (see browser-check.mjs).
//
//   const result = await checkServer('/path/to/project', { file: '.output/server/index.mjs', pages: { '/': 'text' } }, browser);
//   // { ok, problems: [string] }
import { spawn } from 'node:child_process';
import net from 'node:net';
import { checkPage } from './browser-check.mjs';

const freePort = () => new Promise((resolve, reject) => {
  const probe = net.createServer().on('error', reject).listen(0, '127.0.0.1', () => {
    const { port } = probe.address();
    probe.close(() => resolve(port));
  });
});

export async function checkServer(dir, { file, pages, page }, browser) {
  const port = await freePort();
  const origin = `http://127.0.0.1:${port}`;
  const child = spawn(process.execPath, [file], { cwd: dir, env: { ...process.env, HOST: '127.0.0.1', PORT: String(port), NODE_ENV: 'production' }, stdio: ['ignore', 'pipe', 'pipe'] });
  let said = '';
  let ended = false;
  for (const stream of [child.stdout, child.stderr]) stream.setEncoding('utf8').on('data', (text) => (said = (said + text).slice(-3000)));
  child.on('exit', () => (ended = true)).on('error', (error) => { ended = true; said += error.message; });
  const problems = [];
  const get = async (url) => {
    const answer = await fetch(new URL(url, origin), { signal: AbortSignal.timeout(20000) });
    return { status: answer.status, text: await answer.text() };
  };
  try {
    const end = Date.now() + 30000;
    let up = false;
    while (!up && !ended && Date.now() < end) {
      up = await fetch(origin, { signal: AbortSignal.timeout(20000) }).then(() => true, () => false);
      if (!up) await new Promise((r) => setTimeout(r, 100));
    }
    if (!up) return { ok: false, problems: [`${file} ${ended ? 'ended' : 'did not answer in 30 seconds'}: ${said}`] };
    const files = new Set();
    for (const [url, text] of Object.entries(pages)) {
      const answer = await get(url);
      if (answer.status !== 200) problems.push(`${answer.status} for ${url}`);
      else if (!answer.text.includes(text)) problems.push(`${url} does not hold ${JSON.stringify(text)}`);
      for (const [, name] of answer.text.matchAll(/(?:src|href)="(\/[^"/][^"]*\.(?:js|css))"/g)) files.add(name);
    }
    for (const name of files) {
      const { status } = await get(name);
      if (status !== 200) problems.push(`${status} for ${name}`);
    }
    if (browser && problems.length === 0) problems.push(...(await checkPage(origin, page, browser)).problems);
    if (problems.length > 0 && said) problems.push(`the server said: ${said}`);
  } catch (error) {
    problems.push(`${error.message}; the server said: ${said}`);
  } finally {
    child.kill();
  }
  return { ok: problems.length === 0, problems };
}
