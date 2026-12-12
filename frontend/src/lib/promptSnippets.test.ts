import assert from 'node:assert/strict';

const storage = new Map<string, string>();
(globalThis as { window?: unknown }).window = {
  localStorage: {
    getItem: (key: string) => storage.get(key) ?? null,
    setItem: (key: string, value: string) => void storage.set(key, value),
  },
};

const {
  deleteSnippet,
  filterSnippets,
  loadSnippets,
  parseSaveCommand,
  saveSnippet,
  slashQueryOf,
} = await import('./promptSnippets');

// Defaults per locale until something is saved.
assert.equal(loadSnippets('zh-TW')[0].name, 'review');
assert.match(loadSnippets('zh-TW')[0].body, /審查/);
assert.match(loadSnippets('en')[0].body, /review/);

// The menu opens only while the draft is a bare /name.
assert.equal(slashQueryOf('/'), '');
assert.equal(slashQueryOf('/rev'), 'rev');
assert.equal(slashQueryOf('/審查'), '審查');
assert.equal(slashQueryOf('/review now'), null);
assert.equal(slashQueryOf('text /review'), null);
assert.equal(slashQueryOf(''), null);

// /save name text stores a template.
assert.deepEqual(parseSaveCommand('/save 打包 請打包\n第二行'), { name: '打包', body: '請打包\n第二行' });
assert.equal(parseSaveCommand('/save onlyname'), null);
assert.equal(parseSaveCommand('/save  '), null);
assert.equal(parseSaveCommand('hello'), null);

let snippets = loadSnippets('zh-TW');
snippets = saveSnippet(snippets, 'ship', '出貨');
assert.ok(snippets.some((s) => s.name === 'ship'));
// Saved templates survive a reload and replace the defaults.
assert.deepEqual(loadSnippets('en'), snippets);
snippets = saveSnippet(snippets, 'ship', '再出貨');
assert.equal(snippets.filter((s) => s.name === 'ship').length, 1);
assert.equal(snippets.find((s) => s.name === 'ship')?.body, '再出貨');
snippets = deleteSnippet(snippets, 'ship');
assert.ok(!loadSnippets('en').some((s) => s.name === 'ship'));

assert.deepEqual(filterSnippets(snippets, 'RE').map((s) => s.name), ['review']);
assert.equal(filterSnippets(snippets, '').length, snippets.length);

console.log('promptSnippets tests passed');
