# From ncc

[ncc](https://github.com/vercel/ncc) puts a program for Node and all its packages in one file. Pack does the same.

## The command

```sh
rkp exec ncc build index.js -o dist   # in place of: ncc build index.js -o dist
rkp exec ncc run index.js
```

Your project keeps `@vercel/ncc` for this, because the command is its own.

## In a program

`@vercel/ncc` is not needed here.

```js
import { rkp } from '@rathkit/pack';

const { code, map, assets } = await rkp('ncc', '/path/to/index.js', { minify: true, sourceMap: true });
```

## Files the program reads

A program often reads a file that is next to its own source. These are found, and come back in `assets`:

| In the source | What is taken along |
| --- | --- |
| `path.join(__dirname, 'a.txt')`, `` `${__dirname}/a.txt` `` | the file |
| `path.join(__dirname, 'views')` | the folder |
| `path.join(__dirname, 'views', name + '.html')` | every file that fits |
| `new URL('./a.txt', import.meta.url)` | the file |
| `require.resolve('./a.txt')` | the file |
| `require('bindings')('name')`, `require('node-gyp-build')(__dirname)`, `require('./a.node')` | the native addon |

A path that is put together in another function is not found.

## What is different

- Types are not checked, and no declaration files are made. Run `tsc --noEmit`.
- An `import()` is in the one file too. ncc writes another file for it.
- More files may be taken along: ncc leaves out some that it does not find, and those outside the folder it runs in. `filterAssetBase` sets a limit.
- `target` has no effect: the syntax stays as it is written.
- `require.resolve('package')` is a path, and the file is copied. With ncc it is a number.
