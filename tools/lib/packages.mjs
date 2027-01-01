// Packages of a test folder for a project that a check makes elsewhere.
import fs from 'node:fs';
import path from 'node:path';

/** Links packages, or all those of a scope (`@parcel`), into a `node_modules` folder. Each leads to its real place: on Windows a link that
 *  is relative, as those of pnpm are, leads nowhere when it is reached through a linked folder. */
export function linkPackages(from, names, to) {
  for (const name of names.flatMap((name) => (/^@[^/]+$/.test(name) ? fs.readdirSync(path.join(from, name)).map((one) => `${name}/${one}`) : [name]))) {
    fs.mkdirSync(path.dirname(path.join(to, name)), { recursive: true });
    fs.symlinkSync(fs.realpathSync(path.join(from, name)), path.join(to, name), 'junction');
  }
}
