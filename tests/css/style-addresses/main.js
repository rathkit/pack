// Sass and Less put the files that a sheet imports in it, and leave each `url()` as it was written: from the file it is in. A name that is only right from the
// sheet that imports the file stays.
import './a.scss';
import './b.less';
import fs from 'node:fs';
import path from 'node:path';

const css = fs.readFileSync(path.join(process.env.OUT_DIR, 'bundle.css'), 'utf8');
const all = [...css.matchAll(/url\("?([^")]*)/g)].map(([, address]) => address);
console.log(all.length, all.filter((address) => /^https:/.test(address) || fs.existsSync(path.join(process.env.OUT_DIR, address.split('?')[0]))).length);
