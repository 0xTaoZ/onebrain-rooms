import assert from 'node:assert/strict';
import { artifactPaths, summarizeWorkItems } from './sessionOverview';

assert.deepEqual(artifactPaths('["a.ts", " b.ts ", 3, ""]'), ['a.ts', 'b.ts']);
assert.deepEqual(artifactPaths('- a.ts\nb.ts\n\n'), ['a.ts', 'b.ts']);
assert.deepEqual(artifactPaths('[not json'), ['[not json']);
assert.deepEqual(artifactPaths('  '), []);

const items = [
  { id: '1', session_agent_id: 'claude', item_type: 'artifact', content: '["a.ts","b.ts"]', created_at: '2026-12-12T01:00:00Z' },
  { id: '2', session_agent_id: 'claude', item_type: 'conclusion', content: '先做了 A', created_at: '2026-12-12T01:00:01Z' },
  { id: '3', session_agent_id: 'codex', item_type: 'artifact', content: '["a.ts","a.ts"]', created_at: '2026-12-12T02:00:00Z' },
  { id: '4', session_agent_id: 'codex', item_type: 'conclusion', content: '審查通過', created_at: '2026-12-12T02:00:01Z' },
  { id: '5', session_agent_id: 'codex', item_type: 'conclusion', content: '  ', created_at: '2026-12-12T03:00:00Z' },
];
const { conclusions, files } = summarizeWorkItems(items);

// Newest first; blank conclusions dropped.
assert.deepEqual(conclusions.map((c) => c.text), ['審查通過', '先做了 A']);
assert.equal(conclusions[0].memberId, 'codex');

// Files: latest first, counted once per round, members most recent first.
assert.deepEqual(files.map((f) => f.path), ['a.ts', 'b.ts']);
assert.equal(files[0].count, 2);
assert.equal(files[0].lastAt, '2026-12-12T02:00:00Z');
assert.deepEqual(files[0].memberIds, ['codex', 'claude']);
assert.equal(files[1].count, 1);

assert.equal(summarizeWorkItems(items, 1).conclusions.length, 1);

console.log('sessionOverview tests passed');
