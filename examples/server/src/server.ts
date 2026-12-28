import { createServer } from 'node:http';
import { greeting } from './greeting';

// Written into the program by `--define` of the build.
declare const VERSION: string;

const server = createServer((request, response) => {
  const { pathname, searchParams } = new URL(request.url ?? '/', 'http://localhost');
  response.setHeader('content-type', 'application/json');
  if (pathname !== '/') response.statusCode = 404;
  response.end(JSON.stringify(pathname === '/' ? { version: VERSION, text: greeting(searchParams.get('name')) } : { error: 'not found' }));
});
server.listen(Number(process.env.PORT ?? 3000), '127.0.0.1', () => {
  const address = server.address();
  console.log(`listening on ${typeof address === 'object' ? address?.port : address}`);
});
