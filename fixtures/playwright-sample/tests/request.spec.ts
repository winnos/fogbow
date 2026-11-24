import { createServer } from 'node:http';
import { expect, test } from '@playwright/test';

test('requests a local server without a browser', async ({ request }) => {
  const server = createServer((_request, response) => response.end('hello'));
  await new Promise<void>((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  try {
    const address = server.address();
    if (!address || typeof address === 'string') throw new Error('expected a TCP address');
    const response = await request.get(`http://127.0.0.1:${address.port}/`);
    expect(response.ok()).toBe(true);
    expect(await response.text()).toBe('hello');
  } finally {
    await new Promise<void>((resolve, reject) => {
      server.close(error => error ? reject(error) : resolve());
    });
  }
});
