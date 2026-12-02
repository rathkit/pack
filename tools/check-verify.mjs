#!/usr/bin/env node
// The minifier's own check of its result (`rkp --minify-verify FILE`: the output has the same trees as the input up to the rewrites it is
// allowed, the same literals, and every identifier denotes the binding it did) over real modules: the JavaScript files of test-deps
// (the libraries the tests load, installed from the lockfile, so the same files on every run).
//
//   node tools/check-verify.mjs [--update] [--limit N] [--rkp PATH]
//
// A file that fails and is not named in tests/verify-known.txt fails the check: a change made the minifier write something the check
// does not accept, which is how a function that returned an undefined name was found. The names in the file are what is known not to
// pass today (the check models some rewrites less well than the minifier does them); a name that now passes is noted, and --update
// rewrites the file, in the commit that fixes it. Paths are relative to test-deps/node_modules.
import { spawn } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const modules = join(root, "test-deps", "node_modules");
const known = join(root, "tests", "verify-known.txt");
const flag = (name) => {
  const i = process.argv.indexOf(name);
  return i < 0 ? null : process.argv[i + 1];
};
const rkp = flag("--rkp") ?? process.env.RATHKIT_PACK_BIN ?? join(root, "target", "release", "rkp");
const limit = Number(flag("--limit") ?? 1e9);
const update = process.argv.includes("--update");

if (!existsSync(rkp)) {
  console.error(`${rkp} does not exist: build it (cargo build --release) or pass --rkp`);
  process.exit(2);
}
if (!existsSync(modules)) {
  console.error(`${modules} does not exist: install test-deps first`);
  process.exit(2);
}

// Files between 10 and 400 KB, so a few huge bundles do not decide how long this takes. Symbolic links are not followed: pnpm keeps
// the files themselves under node_modules/.pnpm.
function* walk(dir, depth) {
  if (depth > 9) return;
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return;
  }
  entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  for (const e of entries) {
    const path = join(dir, e.name);
    if (e.isDirectory()) yield* walk(path, depth + 1);
    else if (e.isFile() && /\.(m?js|cjs)$/.test(e.name) && !e.name.endsWith(".min.js")) {
      const size = statSync(path).size;
      if (size >= 10_000 && size <= 400_000) yield path;
    }
  }
}
const files = [...walk(modules, 0)].slice(0, limit);

function verify(file) {
  return new Promise((resolve) => {
    const child = spawn(rkp, ["--minify-verify", file], { stdio: ["ignore", "pipe", "pipe"] });
    let text = "";
    child.stdout.on("data", (d) => (text += d));
    child.stderr.on("data", (d) => (text += d));
    const timer = setTimeout(() => child.kill("SIGKILL"), 30_000);
    child.on("close", () => {
      clearTimeout(timer);
      const line = text.split("\n").find((l) => l.startsWith("FAIL"));
      resolve(line ? line.replace(/^FAIL [^:]*: /, "") : null);
    });
  });
}

const failures = new Map();
let next = 0;
const workers = Array.from({ length: 4 }, async () => {
  while (next < files.length) {
    const file = files[next++];
    const why = await verify(file);
    if (why !== null) failures.set(relative(modules, file), why);
  }
});
await Promise.all(workers);

// Read, not checked first: the file may be missing (a first run), and checking and then reading is a race.
let knownText = "";
try {
  knownText = readFileSync(known, "utf8");
} catch (e) {
  if (e.code !== "ENOENT") throw e;
}
const knownNames = new Set(knownText.split("\n").filter((l) => l && !l.startsWith("#")));
const fresh = [...failures.keys()].filter((f) => !knownNames.has(f)).sort();
const fixed = [...knownNames].filter((f) => !failures.has(f) && files.some((x) => relative(modules, x) === f)).sort();
console.log(`${files.length} modules checked, ${failures.size} fail the check (${knownNames.size} known)`);
if (update) {
  const names = [...failures.keys()].sort();
  writeFileSync(known, `# Files of test-deps/node_modules that rkp --minify-verify does not accept today (tools/check-verify.mjs --update).\n${names.join("\n")}\n`);
  console.log(`wrote ${names.length} names to tests/verify-known.txt`);
  process.exit(0);
}
if (fixed.length) console.log(`${fixed.length} known failures now pass (run with --update to keep that): ${fixed.slice(0, 5).join(", ")}${fixed.length > 5 ? ", ..." : ""}`);
if (fresh.length) {
  console.log(`\n${fresh.length} files fail the check and are not known:`);
  for (const f of fresh) console.log(`  ${f}: ${failures.get(f).slice(0, 200)}`);
  process.exit(1);
}
