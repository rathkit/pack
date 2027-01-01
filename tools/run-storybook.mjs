// Tests for Storybook under `rkp exec`: a sample is built with Pack in place of Vite's build, and each story is shown in a browser.
//   node tools/run-storybook.mjs          BROWSER=firefox and the like as for the other tools
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { dirname, extname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { tmpdir } from 'node:os';
import { browserKind, findBrowser, openBrowser } from './lib/browsers.mjs';

const repository = join(dirname(fileURLToPath(import.meta.url)), '..');
const bin = process.env.RATHKIT_PACK_BIN ?? join(repository, 'target', 'release', 'rkp');
const modules = join(process.env.RATHKIT_TEST_DEPS ?? join(repository, 'test-deps'), 'node_modules');
if (!existsSync(join(modules, 'storybook'))) {
  console.log('skipped: test-deps has no storybook');
  process.exit(process.env.CI ? 1 : 0);
}
const dir = realpathSync.native(mkdtempSync(join(tmpdir(), 'storybook-')));
let failed = 0;
let checks = 0;
const check = (name, ok, detail = '') => {
  checks++;
  if (ok) return;
  failed++;
  console.log(`FAIL ${name}${detail ? `: ${detail}` : ''}`);
};

const files = {
  'package.json': '{ "name": "sample", "private": true, "type": "module", "dependencies": { "react": "*", "react-dom": "*" } }',
  '.storybook/main.ts': `import type { StorybookConfig } from '@storybook/react-vite';
const config: StorybookConfig = {
  framework: '@storybook/react-vite',
  stories: ['../src/**/*.mdx', '../src/**/*.stories.@(ts|tsx)'],
  addons: ['@storybook/addon-docs'],
  core: { disableTelemetry: true },
};
export default config;
`,
  '.storybook/preview.tsx': `import type { Preview } from '@storybook/react-vite';
import '../src/global.css';
const preview: Preview = { decorators: [(Story) => <div className="frame"><Story /></div>] };
export default preview;
`,
  // (The alias as an object: Storybook's plugins add to it.)
  'vite.config.ts': `import react from '@vitejs/plugin-react';
import { fileURLToPath } from 'node:url';
export default { plugins: [react()], resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) } } };
`,
  'src/global.css': '.frame { padding: 7px }\n',
  'src/Button.module.css': '.button { color: rgb(1, 2, 3); background: url(./dot.svg) }\n',
  'src/dot.svg': '<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><circle r="4" cx="4" cy="4"/></svg>\n',
  'src/Button.tsx': `import { useState } from 'react';
import styles from './Button.module.css';
export interface ButtonProps {
  /** What is written on it */
  label: string;
  size?: 'small' | 'large';
}
/** A button that counts. */
export function Button({ label, size = 'small' }: ButtonProps) {
  const [count, setCount] = useState(0);
  return <button className={styles.button} data-size={size} onClick={() => setCount(count + 1)}>{label} {count}</button>;
}
`,
  'src/Button.stories.tsx': `import type { Meta, StoryObj } from '@storybook/react-vite';
import { expect, userEvent, within } from 'storybook/test';
import { Button } from '@/Button';
const meta = { component: Button, args: { label: 'Press' }, tags: ['autodocs'] } satisfies Meta<typeof Button>;
export default meta;
type Story = StoryObj<typeof meta>;
export const Small: Story = {};
export const Large: Story = { args: { size: 'large' } };
export const Pressed: Story = {
  play: async ({ canvasElement }) => {
    const button = within(canvasElement).getByRole('button');
    await userEvent.click(button);
    await expect(button).toHaveTextContent('Press 1');
  },
};
`,
  'src/Intro.mdx': `import { Meta, Canvas } from '@storybook/addon-docs/blocks';
import * as ButtonStories from './Button.stories';

<Meta title="Intro" />

# Hello from MDX

<Canvas of={ButtonStories.Small} />
`,
};
for (const [file, text] of Object.entries(files)) {
  mkdirSync(dirname(join(dir, file)), { recursive: true });
  writeFileSync(join(dir, file), text);
}
for (const dep of ['storybook', '@storybook/react-vite', '@storybook/addon-docs', '@vitejs/plugin-react', 'vite', 'react', 'react-dom', 'typescript']) {
  mkdirSync(dirname(join(dir, 'node_modules', dep)), { recursive: true });
  symlinkSync(realpathSync(join(modules, dep)), join(dir, 'node_modules', dep), 'junction');
}

const run = spawnSync(bin, ['exec', 'node_modules/storybook/dist/bin/dispatcher.js', 'build', '-o', 'out'], { cwd: dir, encoding: 'utf8', timeout: 180000, env: { ...process.env, CI: '1', NO_COLOR: '1', STORYBOOK_DISABLE_TELEMETRY: '1' } });
const said = `${run.stdout}${run.stderr}`.slice(-4000);
check('storybook build ends well', run.status === 0, `${run.status} ${run.error ?? ''}\n${said}`);
const page = existsSync(join(dir, 'out/iframe.html')) ? readFileSync(join(dir, 'out/iframe.html'), 'utf8') : '';
const script = page.match(/<script[^>]*type="module"[^>]*src="\.\/(assets\/[^"]+)"/)?.[1];
check('the page of the stories loads a script that was built', script && existsSync(join(dir, 'out', script)), `${page.slice(-600)}\n${said}`);
// (Vite's builds have these names too, from the same package: the files Pack writes are told by the script of the page.)
// (Storybook breaks long lines, and draws a line beside them.)
check('Pack built it', /iframe\.html[\s│]+page/.test(said), said);

const kind = browserKind();
const browser = findBrowser(kind);
if (!browser) console.log(`storybook: no ${kind} browser found (see tools/lib/browsers.mjs); the stories are not shown`);
else if (!failed) {
  const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml', '.json': 'application/json' };
  const server = createServer((request, response) => {
    const file = join(dir, 'out', decodeURIComponent(new URL(request.url, 'http://x').pathname));
    const found = existsSync(file) && extname(file);
    response.writeHead(found ? 200 : 404, { 'content-type': types[extname(file)] ?? 'application/octet-stream' });
    response.end(found ? readFileSync(file) : '');
  });
  await new Promise((done) => server.listen(0, '127.0.0.1', done));
  const show = await openBrowser(kind, browser);
  const errors = [];
  show.onEvent((e) => {
    if (e.url?.endsWith('/favicon.ico')) return; // some browsers ask for one
    if (e.type === 'exception' || (e.type === 'console' && e.level === 'error') || (e.type === 'response' && e.status >= 400)) errors.push(JSON.stringify(e).slice(0, 400));
  });
  const until = async (expression, wanted) => {
    let got = null;
    for (const end = Date.now() + 20000; Date.now() < end && !wanted(got); await new Promise((r) => setTimeout(r, 50))) got = await show.evaluate(expression).catch(String);
    return got;
  };
  const story = `(() => { const b = document.querySelector('#storybook-root button'); if (!b) return null; const c = getComputedStyle(b); return [b.innerText, b.dataset.size, c.color, c.backgroundImage.includes('svg'), getComputedStyle(document.querySelector('.frame')).padding].join(' | '); })()`;
  const docs = `document.querySelector('#storybook-docs')?.innerText.replace(/\\s+/g, ' ') + ' buttons: ' + document.querySelectorAll('#storybook-docs .frame button').length`;
  const shown = {
    'button--small': [story, 'Press 0 | small | rgb(1, 2, 3) | true | 7px'],
    'button--large': [story, 'Press 0 | large | rgb(1, 2, 3) | true | 7px'],
    'button--pressed': [story, 'Press 1 | small | rgb(1, 2, 3) | true | 7px'],
    'button--docs': [docs, /Stories.*buttons: 4$/],
    'intro--docs': [docs, /Hello from MDX.*buttons: 1$/],
  };
  const index = JSON.parse(readFileSync(join(dir, 'out/index.json'), 'utf8'));
  check('the index has all stories', Object.keys(index.entries).sort().join() === Object.keys(shown).sort().join(), Object.keys(index.entries).join());
  for (const [id, [expression, wanted]] of Object.entries(shown)) {
    await show.navigate(`http://127.0.0.1:${server.address().port}/iframe.html?id=${id}&viewMode=${id.endsWith('docs') ? 'docs' : 'story'}`);
    const fits = (got) => (typeof wanted === 'string' ? got === wanted : typeof got === 'string' && wanted.test(got));
    const got = await until(expression, fits);
    check(`${id} is shown`, fits(got), `${got}\n${errors.join('\n')}`);
  }
  check('the browser has no errors', !errors.length, errors.join('\n'));
  await show.close();
  server.close();
}

console.log(failed ? `${failed} of ${checks} checks failed (${dir})` : `all ${checks} Storybook checks pass`);
if (!failed) try { rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch {} // Windows may still hold a file of a process that just ended
process.exit(failed ? 1 : 0);
