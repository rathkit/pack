#!/usr/bin/env node
// Checks that a rebuild in watch mode writes the same text as a build from nothing of the same files: every program under tests/fixtures
// (and, with --project DIR --entry FILE --edit FILE, one project of your own) is watched, then one of its files is changed in turn by
// several kinds of edit (a statement added, a number changed, an export added, a comment added, the file put back) and after each the
// watched output is compared with a cold build, plain and minified.
//
//   node tools/check-rebuild.mjs [--edits N] [--only NAME] [--project DIR --entry FILE --edit FILE]
import { spawn, spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const bin = process.env.RATHKIT_PACK_BIN ?? join(root, "target", "release", "rkp");
const flag = (name) => {
  const i = process.argv.indexOf(name);
  return i < 0 ? null : process.argv[i + 1];
};
const edits = Number(flag("--edits") ?? 10);
const only = flag("--only");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const stable = async (file) => {
  let last = "", same = 0;
  for (let i = 0; i < 400 && same < 8; i++) {
    await sleep(25);
    let text = "";
    try { text = readFileSync(file, "utf8"); } catch {}
    if (text && text === last) same++;
    else { same = 0; last = text; }
  }
  return last;
};

const kinds = [
  (s, n) => `${s}\nglobalThis.__rkEdit = ${n};\n`,
  (s, n) => s.replace(/\b(\d{2,})\b/, (m) => String(Number(m) + n)),
  (s, n) => `${s}\nexport const __rkExport${n} = ${n};\n`,
  (s, n) => `${s}\n// comment ${n}\n`,
];

const check = async (dir, entry, edit, minify) => {
  const out = mkdtempSync(join(tmpdir(), "rkp-rebuild-out-"));
  const warmOut = join(out, "warm.mjs"), coldOut = join(out, "cold.mjs");
  const args = (file, more = []) => ["bundle", entry, "--outfile", file, "--no-config", ...(minify ? ["--minify"] : []), ...more];
  const watcher = spawn(bin, args(warmOut, ["--watch"]), { cwd: dir, stdio: "ignore" });
  let bad = 0;
  let originalOf = null;
  try {
    await sleep(1200);
    await stable(warmOut);
    const file = join(dir, edit);
    const original = readFileSync(file, "utf8");
    originalOf = original;
    for (let n = 1; n <= edits; n++) {
      const text = n % 5 === 0 ? original : kinds[n % kinds.length](readFileSync(file, "utf8"), n);
      writeFileSync(file, text);
      await sleep(250);
      const warm = await stable(warmOut);
      rmSync(coldOut, { force: true });
      const cold = spawnSync(bin, args(coldOut), { cwd: dir, encoding: "utf8" });
      const coldText = existsSync(coldOut) ? readFileSync(coldOut, "utf8") : "";
      if (cold.status !== 0 || warm !== coldText) {
        bad++;
        if (process.env.RKP_DEBUG) console.log(`--- warm\n${warm}\n--- cold\n${coldText}\n--- stderr ${cold.status}: ${cold.stderr}`);
        console.log(`  edit ${n} (${minify ? "minified" : "plain"}): the rebuild differs from a build from nothing`);
      }
    }
  } finally {
    if (originalOf !== null) writeFileSync(join(dir, edit), originalOf);
    // It may be building what was put back, and writes that into the folder.
    const ended = watcher.exitCode !== null || watcher.signalCode !== null ? null : new Promise((r) => watcher.once("exit", r));
    watcher.kill();
    await ended;
    rmSync(out, { recursive: true, force: true });
  }
  return bad;
};

let failures = 0, checked = 0;
const targets = [];
if (flag("--project")) targets.push({ name: flag("--project"), dir: flag("--project"), entry: flag("--entry"), edit: flag("--edit") });
else {
  for (const name of readdirSync(join(root, "tests", "fixtures")).sort()) {
    if (only && name !== only) continue;
    const dir = join(root, "tests", "fixtures", name);
    if (existsSync(join(dir, "main.js"))) targets.push({ name, dir, entry: "main.js", edit: "main.js" });
  }
}
for (const t of targets) {
  // Edited in a copy: the fixture itself is not touched.
  const copy = mkdtempSync(join(tmpdir(), "rkp-rebuild-"));
  cpSync(t.dir, copy, { recursive: true });
  for (const minify of [false, true]) {
    const bad = await check(copy, t.entry, t.edit, minify);
    checked++;
    failures += bad ? 1 : 0;
  }
  rmSync(copy, { recursive: true, force: true });
  console.log(`${t.name}: ok`);
}
console.log(`${checked} watched builds checked, ${failures} differ`);
process.exit(failures ? 1 : 0);
