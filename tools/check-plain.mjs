#!/usr/bin/env node
// Output that is not minified leaves out parentheses, line breaks and semicolons that mean nothing. This bundles real files, each on its own,
// with that turned on and off (RATHKIT_LAYOUT=off), and the two must be the same program: one syntax tree, apart from where things stand.
//
//   node tools/check-plain.mjs [--files N] [--seed N] [--list] [FOLDER ...]
//
// The files are the JavaScript and TypeScript ones below the folders (test-deps/node_modules by default); of more than N (3000), a sample that
// `--seed` changes. Those that hold what went wrong once (a parenthesis alone on its line, before or after code) are taken first. A file that is not built (it is not a module of its own, or not valid) is not counted. `--list` names those.
import { execFile } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { availableParallelism, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const bin = resolve(process.env.RATHKIT_PACK_BIN ?? join(root, "target", "release", "rkp"));
const args = process.argv.slice(2);
const number = (name, fallback) => {
  const i = args.indexOf(name);
  return i < 0 ? fallback : Number(args.splice(i, 2)[1]);
};
const limit = number("--files", 3000);
let state = number("--seed", 1) >>> 0 || 1;
const list = args.includes("--list");
const folders = args.filter((a) => !a.startsWith("--"));
if (!folders.length) folders.push(join(root, "test-deps", "node_modules"));
if (!existsSync(bin)) {
  console.error(`${bin} does not exist: build it (cargo build --release) or set RATHKIT_PACK_BIN`);
  process.exit(2);
}
const acorn = createRequire(join(root, "test-deps", "node_modules", "acorn", "package.json"))("acorn");

const files = new Set();
const seen = new Set();
function look(folder) {
  const real = realpathSync(folder);
  if (seen.has(real)) return;
  seen.add(real);
  for (const entry of readdirSync(real, { withFileTypes: true })) {
    const path = join(real, entry.name);
    if (entry.isDirectory()) look(path);
    else if (entry.isSymbolicLink()) existsSync(path) && statSync(path).isDirectory() && look(path);
    else if (/\.([cm]?js|jsx|[cm]?ts|tsx)$/.test(entry.name) && !/\.(d\.[cm]?ts|min\.[cm]?js)$/.test(entry.name) && statSync(path).size < 400_000) files.add(path);
  }
}
folders.forEach((folder) => look(resolve(folder)));
const random = () => {
  state ^= state << 13;
  state ^= state >>> 17;
  state ^= state << 5;
  return (state >>> 0) / 2 ** 32;
};
const all = [...files].sort();
for (let i = 0; i < Math.min(limit, all.length); i++) {
  const j = i + Math.floor(random() * (all.length - i));
  [all[i], all[j]] = [all[j], all[i]];
}
// A closing parenthesis that begins a line after the end of a function or list, or ends the file.
const risky = all.slice(limit, limit * 10).filter((file) => /^\s*\}\s*\(\)\)$|\n\s*\)\s*$/m.test(readFileSync(file, "utf8")));
const chosen = [...all.slice(0, limit), ...risky.slice(0, limit)];

const dir = mkdtempSync(join(tmpdir(), "check-plain-"));
const build = (file, out, layout) =>
  new Promise((done) => {
    const env = { ...process.env, RATHKIT_CACHE: "off", ...(layout ? {} : { RATHKIT_LAYOUT: "off" }) };
    execFile(bin, ["bundle", file, "--outfile", out, "--format=esm", "--platform=node", "--no-config", "--external", "*", "--define", 'process.env.NODE_ENV="production"'], { cwd: dir, env, timeout: 60_000 }, (error) => done(error ? null : readFileSync(out, "utf8")));
  });
// Where a node stands and how it is spelled is not the program.
const tree = (text) =>
  JSON.stringify(acorn.parse(text, { ecmaVersion: "latest", sourceType: "module", allowHashBang: true }), (key, value) =>
    key === "start" || key === "end" || key === "raw" || key === "shorthand" ? undefined : typeof value === "bigint" ? `${value}n` : value,
  );

let [same, changed, skipped] = [0, 0, 0];
const wrong = [];
let next = 0;
await Promise.all(
  Array.from({ length: Math.min(8, availableParallelism()) }, async (_, worker) => {
    while (next < chosen.length) {
      const file = chosen[next++];
      const [off, on] = await Promise.all([build(file, join(dir, `${worker}-off.mjs`), false), build(file, join(dir, `${worker}-on.mjs`), true)]);
      let before;
      try {
        before = off === null ? null : tree(off);
      } catch {
        before = null;
      }
      if (before === null) {
        if (on === null || off !== null) {
          skipped++;
          if (list) console.log(`not built: ${file}`);
        } else wrong.push(`${file}: built only with the layout`);
        continue;
      }
      let after = "";
      try {
        after = on === null ? "" : tree(on);
      } catch (error) {
        after = String(error);
      }
      if (before !== after) wrong.push(`${file}: ${after.startsWith("SyntaxError") ? after : "another program"}`);
      else {
        same++;
        if (on !== off) changed++;
      }
    }
  }),
);
rmSync(dir, { recursive: true, force: true });
wrong.slice(0, 20).forEach((line) => console.log(`FAIL ${line}`));
console.log(`${same} files are the same program, ${changed} of them written shorter; ${wrong.length} are not; ${skipped} were not built`);
process.exit(wrong.length || !changed ? 1 : 0);
