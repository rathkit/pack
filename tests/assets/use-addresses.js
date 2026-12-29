// The ways a file is named beside `new URL("./file", import.meta.url)`.
import { readFileSync } from 'node:fs';
const text = (url) => readFileSync(url, 'utf8').trim();
const name = (url) => url.href.replace(/^.*\//, '');
const any = (file) => new URL(`./any/${file}`, import.meta.url);
console.log(text(new URL('beside.bin', import.meta.url)), text(any('one.txt')));
console.log('file', name(any('types.d.ts')));
// Neither is a file: both stay as written.
console.log(name(new URL('nowhere.bin', import.meta.url)), name(new URL(`./none/${process.argv.length}.txt`, import.meta.url)));
// Only the plugin knows this name.
console.log(typeof (() => new Worker(new URL('internal:wrapped:/worker-script.js', import.meta.url), { type: 'module' })));
