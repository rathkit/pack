# One very large module

A file of 64 KB or more is parsed on several threads (`src/parser/ahead.rs`). This page says how that stays exact.
[#130](https://github.com/rathkit/pack/issues/130) had first decided against it, because the places to cut cannot be found without reading the text as the parser does.
The way out is not to need them to be right.

## How it works

- Lines that look like the start of a statement (`function`, `var` and so on) are picked before anything is known of the text around them. A helper thread parses
  the statements from each, up to the next.
- The parser that reads the file from its start takes what a helper made only when it comes to that very place, in a list of statements and in the state the helper started in.
  What follows then depends on nothing else, so the result is the one a single thread gives, down to the number of every node, name, symbol and scope.
- A place that was no start of a statement (a line in a comment or a template) is never come to, and what was made there is dropped. A wrong guess costs time, not correctness.

The tests in `src/parser/ahead.rs` compare a file parsed in segments with the same file parsed in one, and the errors of both.

## What it gives

The TypeScript 5.9 compiler is one file of 9 MB. Its graph phase (`RATHKIT_TIMING=1`, three runs of 0.8.0-beta.0 each, on the development machine with 16 threads) takes 45 to 52 ms, and
103 to 107 ms when the program may use one core.
