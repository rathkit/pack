#!/usr/bin/env node
// Starts the rkp program for this platform. The program itself comes in a package of its own
// (@rathkit/pack-<platform>) that the package manager installs because its `os`, `cpu` and `libc` fit; nothing runs at install time.
'use strict';
const { spawn } = require('node:child_process');
const { binaryPath } = require('../index.js');

let bin;
try {
  bin = binaryPath();
} catch (error) {
  console.error(error.message);
  process.exit(1);
}
const child = spawn(bin, process.argv.slice(2), { stdio: 'inherit' });
// Whoever stops this process means the program: a development server would go on, and keep its port.
const signals = ['SIGINT', 'SIGTERM', 'SIGHUP'];
for (const signal of signals) process.on(signal, () => child.kill(signal));
child.on('error', (error) => {
  console.error(`rkp: cannot start ${bin}: ${error.message}`);
  process.exit(1);
});
child.on('exit', (status, signal) => {
  if (!signal) process.exit(status ?? 1);
  // Ends the way the program did.
  for (const own of signals) process.removeAllListeners(own);
  process.kill(process.pid, signal);
});
