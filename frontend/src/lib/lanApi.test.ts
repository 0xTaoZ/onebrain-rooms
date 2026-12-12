import assert from 'node:assert/strict';

const { readLanResponse } = await import('./lanApi');

// The backend answers with the status itself, not a { success, data } envelope.
const status = { enabled: false, url: null, suggested_bind_address: '100.64.0.1' };
assert.deepEqual(await readLanResponse(new Response(JSON.stringify(status))), status);

// An envelope still works.
assert.deepEqual(
  await readLanResponse(new Response(JSON.stringify({ success: true, data: status }))),
  status,
);

// Errors come back as plain text and keep their message.
await assert.rejects(
  readLanResponse(new Response('LAN settings are available only on this Mac.', { status: 403 })),
  /only on this Mac/,
);

console.log('lanApi: PASS');
