import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const { nonSystemLibraries } = require('./sidecar-links.js');

test('system libraries are accepted', () => {
  const out = [
    'target/release/server:',
    '\t/System/Library/Frameworks/Security.framework/Versions/A/Security (compatibility version 1.0.0, current version 61439.1.1)',
    '\t/usr/lib/libiconv.2.dylib (compatibility version 7.0.0, current version 7.0.0)',
    '\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1351.0.0)',
  ].join('\n');
  assert.deepEqual(nonSystemLibraries(out), []);
});

test('package-manager libraries are rejected', () => {
  const out = [
    '/Applications/OneBrain.app/Contents/MacOS/server:',
    '\t/opt/homebrew/opt/libgit2/lib/libgit2.1.9.dylib (compatibility version 1.9.0, current version 1.9.7)',
    '\t/opt/local/lib/libssh2.1.dylib (compatibility version 2.0.0, current version 2.0.1)',
    '\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1351.0.0)',
  ].join('\n');
  assert.deepEqual(nonSystemLibraries(out), [
    '/opt/homebrew/opt/libgit2/lib/libgit2.1.9.dylib',
    '/opt/local/lib/libssh2.1.dylib',
  ]);
});
