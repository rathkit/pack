# Command line options

Part of the [Rathkit Pack](../README.md) documentation.

```
rkp bundle [NAME=]ENTRY... [--outfile FILE | --outdir DIR --splitting] [--no-treeshake]
    [--format esm|cjs|iife] [--global-name NAME] [--global SPEC=NAME]...
    [--minify | --minify-whitespace --minify-identifiers --minify-syntax] [--keep-names | --no-keep-names]
    [--sourcemap[=inline|external]] [--no-sources-content]
    [--config FILE | --no-config] [--mode NAME] [--watch]
rkp serve ENTRY... [--port N] [--host H] [--open[=/PAGE]] [--ready-file FILE] [the options above] [--define KEY=VALUE]... [--loader .ext=NAME]... [--asset-names T] [--public-path P] [--external NAME]... [--condition NAME]... [--main-field NAME]...
    [--alias NAME=PATH]... [--tsconfig FILE | --no-tsconfig]
    [--jsx automatic|classic] [--jsx-import-source S] [--jsx-factory F] [--jsx-fragment F]
    [--experimental-decorators] [--decorator-metadata] [--strict-null-checks] [--original-paths] [--platform-browser] [--ssr] [--environment NAME | --app] [--mode M] [--env-dir D] [--env-prefix P]... [--no-env-files]
rkp analyze META.json [--outfile REPORT.html]
rkp migrate [DIR] [--write] [--no-run]
rkp exec COMMAND [ARGUMENTS]...
```

`rkp exec COMMAND` runs a command of the project (from `node_modules/.bin`, or a JavaScript file) and answers its calls of Vite's `build` and `createBuilder`: `rkp exec astro build`. It is for frameworks that
start Vite themselves and have no Vite config to build from. The rest of `vite` is the installed one, development servers included, and `build` with `watch` is left to it. It ends with the exit code of the command.

`tsconfig.json` is found automatically and supplies `paths`, `baseUrl`, `jsx`,
`jsxImportSource`, `jsxFactory`, `jsxFragmentFactory`, `experimentalDecorators`,
`emitDecoratorMetadata` and `strictNullChecks`, following `extends`. A name that `baseUrl` finds in the project comes before an installed
package of that name, except in the files of installed packages themselves and with a `vite.config` (Vite does not read `baseUrl`).

Development commands (`--estree FILE`, which prints a file as ESTree JSON, `--globals FILE`, `--graph`, `--parse-check`, `--ts-verdicts`, `--resolve-dump`,
`--link-dump`, ...) are listed by running the binary with no arguments.
