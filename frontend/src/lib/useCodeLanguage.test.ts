import assert from 'node:assert/strict';

const { findCodeLanguage } = await import('./useCodeLanguage');

// Code files get a language, so the preview highlights them.
for (const [path, name] of [
  ['crates/server/src/lib.rs', 'Rust'],
  ['src/App.tsx', 'TSX'],
  ['tools/run.py', 'Python'],
  ['config/settings.json', 'JSON'],
] as const) {
  assert.equal(findCodeLanguage(path)?.name, name, path);
}
// Plain text stays plain.
assert.equal(findCodeLanguage('notes.txt'), null);
assert.equal(findCodeLanguage('LICENSE'), null);

console.log('useCodeLanguage: PASS');
