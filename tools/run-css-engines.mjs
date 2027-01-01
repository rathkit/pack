// Style sheets that are written for older browsers, in a browser: a page with the sheet as it is and the same page with the one Pack makes of it
// for some targets must give every element the same computed style, in a narrow and a wide window. And what is made holds nothing that the
// oldest of the targets does not read.
//
//   node tools/run-css-engines.mjs [PATH OF rkp]
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { browserKind, findBrowser, openBrowser } from './lib/browsers.mjs';

const root = path.dirname(import.meta.dirname);
const exe = process.argv[2] ?? process.env.RATHKIT_PACK_BIN ?? path.join(root, 'target', 'release', process.platform === 'win32' ? 'rkp.exe' : 'rkp');
const from = path.join(root, 'tests', 'css-engines');
const sheet = fs.readFileSync(path.join(from, 'sheet.css'), 'utf8');
const html = fs.readFileSync(path.join(from, 'page.html'), 'utf8');
const work = fs.mkdtempSync(path.join(os.tmpdir(), 'css-engines-'));
const problems = [];

const made = {};
for (const target of ['chrome60,safari11', 'chrome80', 'safari13.1,firefox78', 'chrome111,edge111,firefox114,safari16.4,ios16.4', 'chrome140']) for (const more of [[], ['--minify'], ['--minify', '--sourcemap']]) {
  const name = `${target} ${more.join(' ')}`.trim();
  const out = path.join(work, 'out');
  const { status, stderr } = spawnSync(exe, ['bundle', path.join(from, 'sheet.css'), '--no-config', '--outdir', out, `--target=${target}`, ...more], { encoding: 'utf8' });
  if (status !== 0) problems.push(`${name}: ${stderr.trim()}`);
  else made[name] = fs.readFileSync(path.join(out, 'bundle.css'), 'utf8').replace(/\n?\/\*# sourceMappingURL.*/, '');
  fs.rmSync(out, { recursive: true, force: true });
}
for (const [name, css] of Object.entries(made)) {
  if (name.endsWith('--sourcemap') && css.trim() !== made[name.replace(' --sourcemap', '')].trim()) problems.push(`${name}: not what is made without a map`);
  if (!name.startsWith('chrome60')) continue;
  const code = css.replace(/"[^"]*"/g, '""').replace(/\\./g, '').replace(/@supports[^{]*\{[^{}]*\{[^{}]*\}\s*\}/g, '');
  for (const [what, found] of Object.entries({ 'a nested rule': /&/, 'a range': /@media[^{]*[<>=]/, ':is()': /:is\(/, 'a list in :not()': /:not\([^)]*,/, 'inset': /[{;\s]inset:/, 'hwb()': /hwb\(/, 'a hex color with alpha': /#(?:[\da-f]{8}|[\da-f]{4})\b/, 'rgb() without commas': /rgb\([^,)]*\)/ })) if (found.test(code)) problems.push(`${name}: ${what} is left: ${code.match(new RegExp(`.{0,40}${found.source}.{0,40}`))?.[0]}`);
}

const kind = browserKind();
const binary = findBrowser(kind);
if (!binary) console.log(`css engines: no ${kind} browser found (see tools/lib/browsers.mjs); only the text of the sheets is checked`);
else {
  const page = await openBrowser(kind, binary);
  fs.writeFileSync(path.join(work, 'index.html'), '<!doctype html><title>x</title><body>');
  await page.navigate(pathToFileURL(path.join(work, 'index.html')).href);
  for (let i = 0; i < 500 && !(await page.evaluate('document.title === "x" && !!document.body')); i++) await new Promise((done) => setTimeout(done, 10));
  /** Every computed value of every element, in a frame of each width. A color is what it paints. */
  const look = async (css) => JSON.parse(await page.evaluate(`(() => { try {
    const canvas = document.createElement('canvas').getContext('2d', { willReadFrequently: true });
    const paints = new Map();
    const paint = (color) => {
      if (!paints.has(color)) { canvas.clearRect(0, 0, 1, 1); canvas.fillStyle = color; canvas.fillRect(0, 0, 1, 1); paints.set(color, 'rgba ' + [...canvas.getImageData(0, 0, 1, 1).data].join(' ')); }
      return paints.get(color);
    };
    const out = {};
    for (const width of [500, 800, 1000]) {
      const frame = document.createElement('iframe');
      frame.style.cssText = 'height: 300px; width: ' + width + 'px';
      document.body.append(frame);
      const doc = frame.contentDocument;
      doc.open(); doc.write('<!doctype html><style></style>' + ${JSON.stringify(html)}); doc.close();
      doc.querySelector('style').textContent = ${JSON.stringify(css)};
      let n = 0;
      for (const element of doc.querySelectorAll('body, body *')) {
        n++;
        for (const part of [null, '::before']) {
          const style = frame.contentWindow.getComputedStyle(element, part);
          // (Safari knows some only with a prefix, which the sheet may lack: there the two differ, as they should.)
          for (const name of style) if (!name.startsWith('-webkit-')) out[width + ' ' + n + ' ' + element.className + (part ?? '') + ' ' + name] = style.getPropertyValue(name).replace(/(?:rgba?|hsla?|hwb|(?:ok)?lab|(?:ok)?lch|color)\\((?:[^()]|\\([^()]*\\))*\\)|#[\\da-f]{3,8}\\b/g, paint);
        }
      }
      frame.remove();
    }
    return JSON.stringify(out);
  } catch (error) { return JSON.stringify({ error: String(error.stack) }); } })()`) ?? '{}');
  const near = (a, b) => {
    const [x, y] = [a, b].map((text) => text.split(/(rgba \d+ \d+ \d+ \d+)/));
    return x.length === y.length && x.every((part, i) => part === y[i] || part.startsWith('rgba ') && y[i].startsWith('rgba ') && part.split(' ').slice(1).every((n, k) => Math.abs(n - y[i].split(' ')[k + 1]) <= 3));
  };
  const want = await look(sheet);
  let compared = 0;
  for (const [name, css] of Object.entries(made)) {
    const got = await look(css);
    const other = Object.keys(want).filter((key) => { compared++; return !near(want[key], got[key] ?? 'nothing'); });
    if (other.length) problems.push(`${name}: ${other.length} values differ, such as\n${other.slice(0, 8).map((key) => `    ${key}: ${want[key]} is ${got[key]}`).join('\n')}`);
  }
  await page.close();
  console.log(`css engines: ${compared} computed values of ${Object.keys(made).length} sheets compared (${kind})`);
}
fs.rmSync(work, { recursive: true, force: true });
for (const problem of problems) console.log(`FAIL ${problem}`);
console.log(problems.length ? `${problems.length} problem(s)` : 'style sheets for older browsers look the same');
process.exit(problems.length ? 1 : 0);
