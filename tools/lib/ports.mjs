// Ports for the servers of the tests. One that the system gives out is also one that it takes for the next connection of any program, so these are
// counted from a place below those.
import { createServer } from 'node:net';

let next = 12000 + (process.pid * 37) % 16000;
const isFree = (port) => new Promise((done) => {
  const server = createServer().once('error', () => done(false)).listen(port, () => server.close(() => done(true)));
});
/** A port that nothing listens on, and that was not given before by this program. */
export async function freePort() {
  while (!(await isFree(++next)));
  return next;
}
