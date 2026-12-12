import assert from 'node:assert/strict';
import { messagesWithReplies, roundMessages } from './roundFocus';

const messages = [
  { id: 'q1' },
  { id: 'claude1', sourceMessageId: 'q1' },
  { id: 'q2' },
  { id: 'codex1', sourceMessageId: 'q1' },
  // claude passed work to codex; codex answered claude's message.
  { id: 'codex-to-claude', sourceMessageId: 'claude1' },
  { id: 'claude2', sourceMessageId: 'q2' },
  { id: 'card', sourceMessageId: 'q1' },
];

assert.deepEqual(
  roundMessages(messages, 'q1').map((m) => m.id),
  ['q1', 'claude1', 'codex1', 'codex-to-claude', 'card'],
);
assert.deepEqual(roundMessages(messages, 'q2').map((m) => m.id), ['q2', 'claude2']);
// Out of order: the reply listed before what it answers still joins.
assert.deepEqual(
  roundMessages([{ id: 'r2', sourceMessageId: 'r1' }, { id: 'q' }, { id: 'r1', sourceMessageId: 'q' }], 'q').map((m) => m.id),
  ['r2', 'q', 'r1'],
);
// An unknown root shows nothing.
assert.deepEqual(roundMessages(messages, 'missing'), []);

const withReplies = messagesWithReplies(messages);
assert.ok(withReplies.has('q1') && withReplies.has('q2') && withReplies.has('claude1'));
assert.ok(!withReplies.has('codex1'));

console.log('roundFocus tests passed');
