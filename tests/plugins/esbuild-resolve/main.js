import facts from 'facts';
import { path, from } from 'wrapped:one';
import bytes from './bytes.js';
import note from './note.txt';
import raw from './raw.bin';

console.log(JSON.stringify(facts));
console.log(path, '|', from);
console.log(bytes, '|', note, '|', [...raw].join());
