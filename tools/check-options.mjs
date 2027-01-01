// The options in src/help.txt are those the program and the API take: every option of the parser (src/main.rs) and every field of `Options` in
// npm/pack/index.d.ts has its line there, and nothing else has one. docs/options.md is made from that file.
//   node tools/check-options.mjs           compares
//   node tools/check-options.mjs --write   writes docs/options.md again
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const read = (file) => readFileSync(join(root, file), 'utf8').replaceAll('\r\n', '\n');
const problems = [];

const sections = read('src/help.txt').split('\n# ').slice(1).map((section) => {
  const [title, ...lines] = section.trimEnd().split('\n');
  return {
    title,
    lines: lines.filter(Boolean).map((line) => {
      const match = /^(.+?) \| (?:([A-Za-z]+) )?\| (.+)$/.exec(line);
      if (!match) problems.push(`src/help.txt: not OPTION | NAME | TEXT: ${line}`);
      return { option: match?.[1] ?? '', name: match?.[2], text: match?.[3] ?? '' };
    }),
  };
});
const lines = sections.flatMap((s) => s.lines);

// What the parser takes: the arms of its `match`.
const main = read('src/main.rs');
const from = main.indexOf('fn bundle_once(');
const parser = main.slice(main.indexOf('match arg.as_str() {', from), main.indexOf('error: unknown option {arg}', from));
const taken = new Set([...parser.matchAll(/(?:^|\s|\()"(--[a-z][a-z-]*)[=:]?[a-z]*"/gm)].map((m) => m[1]).filter((o) => o !== '--help'));
const named = new Set(lines.map((l) => /^--[a-z-]+/.exec(l.option)?.[0]).filter(Boolean));
if (taken.size < 80) problems.push(`only ${taken.size} options were found in the parser: this check has to be looked at`);
for (const o of taken) if (!named.has(o)) problems.push(`${o} is an option of the parser and has no line in src/help.txt`);
for (const o of named) if (!taken.has(o)) problems.push(`${o} has a line in src/help.txt and is not an option of the parser`);

// What the API takes: the fields of `Options`.
const types = read('npm/pack/index.d.ts');
const body = types.slice(types.indexOf('export interface Options {'), types.indexOf('\n}\n', types.indexOf('export interface Options {')));
const fields = new Set([...body.matchAll(/^  ([A-Za-z]+)\??:/gm)].map((m) => m[1]));
const names = new Set(lines.map((l) => l.name).filter(Boolean));
for (const f of fields) if (!names.has(f)) problems.push(`${f} is an option of the API and has no line in src/help.txt`);
for (const f of names) if (!fields.has(f)) problems.push(`${f} has a line in src/help.txt and is not an option of the API`);

// `--name VALUE` can be written `--name=VALUE`, and `--name:VALUE` when it can be given more than once: the program knows each of them. (None of these builds
// anything: the entry does not exist.)
const bin = process.env.RATHKIT_PACK_BIN ?? join(root, 'target', 'release', process.platform === 'win32' ? 'rkp.exe' : 'rkp');
if (existsSync(bin)) {
  const dir = mkdtempSync(join(tmpdir(), 'options-'));
  const rkp = (...args) => spawnSync(bin, args, { cwd: dir, encoding: 'utf8', timeout: 20000 });
  const help = rkp('serve', '--help');
  if (help.status !== 0 || help.stderr) problems.push(`rkp serve --help: exit ${help.status} ${help.stderr}`);
  for (const { option } of lines) {
    if (option !== '-' && !help.stdout.includes(`\n  ${option}\n`)) problems.push(`${option} is not in what rkp serve --help prints`);
    const [, name, more] = /^(--[a-z-]+) .+?(\.\.\.)?$/.exec(option) ?? [];
    for (const sign of name ? (more ? ['=', ':'] : ['=']) : []) {
      const { stderr } = rkp('bundle', 'missing.js', `${name}${sign}X`);
      if (/unknown option/.test(stderr)) problems.push(`${name}${sign}VALUE: ${stderr.trim()}`);
    }
  }
  rmSync(dir, { recursive: true, force: true });
}

const cell = (text) => text.replaceAll('|', '\\|');
const page = `# Options

Part of the [Rathkit Pack](../README.md) documentation. Made from \`src/help.txt\` by \`node tools/check-options.mjs --write\`: change that file, not this one.

\`\`\`
rkp bundle ENTRY... --outfile FILE | --outdir DIR [OPTIONS]
rkp serve ENTRY... [OPTIONS]
\`\`\`

\`--name VALUE\` can be written \`--name=VALUE\`. An option that ends in \`...\` can be given more than once. \`rkp bundle --help\` prints the same list. The second column is
the name of the option in the JavaScript API (\`build({ ... })\`, \`serve({ ... })\`), whose types are in \`index.d.ts\` of the package.
${sections.map((s) => `\n## ${s.title}\n\n| Option | API | |\n|---|---|---|\n${s.lines.map((l) => `| ${l.option === '-' ? '' : `\`${cell(l.option)}\``} | ${l.name ? `\`${l.name}\`` : ''} | ${cell(l.text)} |`).join('\n')}\n`).join('')}
## Other commands

- \`rkp exec COMMAND\` runs a command of the project (from \`node_modules/.bin\`, or a JavaScript file) and answers its calls of Vite's \`build\` and \`createBuilder\`: \`rkp exec astro build\`.
  It is for frameworks that start Vite themselves and have no Vite config to build from. The rest of \`vite\` is the installed one, development servers included, and \`build\` with \`watch\`
  is left to it. It ends with the exit code of the command.
- \`rkp exec vite build\` is \`rkp bundle --app\` with the options of Vite's command line. (\`--watch\` is left to Vite.)
- \`rkp exec webpack build\`, \`webpack serve\`, \`rspack build\` and \`rspack serve\` run those commands with the builds made by rkp.
- \`rkp exec rollup -c\` and \`rkp exec rolldown -c\` run those commands, with \`--watch\` too, and the builds are made by rkp.
- \`rkp exec rsbuild build\` and \`rkp exec rsbuild dev\` run Rsbuild's own commands, with the builds that they ask \`@rspack/core\` for made by rkp.
- \`rkp exec storybook build\` builds a Storybook that uses its Vite builder. (\`rkp exec storybook dev\` runs too, with Vite's server; the webpack builder is left as it is.)
- \`rkp exec ng build\` and \`rkp exec ng serve\` build Angular applications (the \`application\` builder) with rkp in place of esbuild. Angular compiles the templates; the style sheets of components stay with esbuild.
- \`rkp exec vitest\` runs Vitest with the project's modules and test files made ready by Pack, together, where Vite does them one by one. The configuration, the plugins, mocks and
  reports stay Vitest's. Vite still makes a module that a plugin of the project changes, that uses \`import.meta.glob\`, or that mocks (\`vi.mock\` and the like), and all of them
  with coverage, in browser mode, or where Vite's dependency optimizer is on for tests. A test on the text of a function (\`fn.toString()\`) sees it as it was written, not as
  Vite prints it.
- \`rkp migrate [DIR] [--write] [--no-run]\` finds the bundler a project uses and prints the \`rkp\` commands that replace it; \`--write\` adds them to the scripts of package.json.
- \`rkp analyze META.json [--outfile REPORT.html]\` makes a page that shows what is in a build, from what \`--metafile\` wrote.
- \`rkp check FILE.ts...\` runs the optional checker, if it is installed; it finds some mistakes in types and does not replace \`tsc\` ([typechecker.md](typechecker.md)).

## tsconfig.json

It is found automatically and supplies \`paths\`, \`baseUrl\`, \`jsx\`, \`jsxImportSource\`, \`jsxFactory\`, \`jsxFragmentFactory\`, \`experimentalDecorators\`,
\`emitDecoratorMetadata\` and \`strictNullChecks\`, following \`extends\`. A name that \`baseUrl\` finds in the project comes before an installed
package of that name, except in the files of installed packages themselves and with a \`vite.config\` (Vite does not read \`baseUrl\`).

Development commands (\`--estree FILE\`, which prints a file as ESTree JSON, \`--globals FILE\`, \`--graph\`, ...) are listed by running the program with no arguments.
`;
if (process.argv.includes('--write')) writeFileSync(join(root, 'docs/options.md'), page);
else if (read('docs/options.md') !== page) problems.push('docs/options.md is not what src/help.txt says: node tools/check-options.mjs --write');

for (const p of problems) console.log(p);
console.log(problems.length ? `options: ${problems.length} problem(s)` : `options: ${named.size} options of the command line and ${names.size} of the API have their line`);
process.exit(problems.length ? 1 : 0);
