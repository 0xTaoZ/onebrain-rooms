import assert from 'node:assert/strict';
import { countUnseen, finishedReplyIds } from './unseenReplies';

const ids = finishedReplyIds([
  { id: 'u', isUser: true },
  { id: 'a' },
  { id: 'run', isAgentRunning: true },
  { id: 'think', isThinking: true },
  { id: 'b' },
]);
assert.deepEqual(ids, ['a', 'b']);
assert.equal(countUnseen(ids, new Set(['a'])), 1);
assert.equal(countUnseen(ids, new Set(['a', 'b'])), 0);
assert.equal(countUnseen([], new Set()), 0);
console.log('unseenReplies tests passed');
