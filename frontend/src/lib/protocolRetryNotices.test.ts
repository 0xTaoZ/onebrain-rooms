import assert from 'node:assert/strict';
import { hideRecoveredRetryNotices } from './protocolRetryNotices';

type Msg = {
  id: string;
  protocolRetryNotice?: boolean;
  protocolRetryWithdrawn?: boolean;
  protocolRawFallback?: boolean;
  sourceMessageId?: string;
  sessionAgentId?: string;
  isAgentRunning?: boolean;
};
const ids = (messages: Msg[]) => hideRecoveredRetryNotices(messages).map((m) => m.id);

const ask: Msg = { id: 'ask' };
const notice: Msg = { id: 'notice', protocolRetryNotice: true, sourceMessageId: 'ask', sessionAgentId: 'agy' };

// The retry replied: the notice goes.
assert.deepEqual(
  ids([ask, notice, { id: 'reply', sourceMessageId: 'ask', sessionAgentId: 'agy' }]),
  ['ask', 'reply'],
);
// The retry is still running or has not replied: the notice stays.
assert.deepEqual(ids([ask, notice]), ['ask', 'notice']);
assert.deepEqual(
  ids([ask, notice, { id: 'card', sourceMessageId: 'ask', sessionAgentId: 'agy', isAgentRunning: true }]),
  ['ask', 'notice', 'card'],
);
// Another member's reply to the same message does not count.
assert.deepEqual(
  ids([ask, notice, { id: 'other', sourceMessageId: 'ask', sessionAgentId: 'codex' }]),
  ['ask', 'notice', 'other'],
);
// A reply before the notice (the failed attempt's own output) does not count.
assert.deepEqual(
  ids([ask, { id: 'early', sourceMessageId: 'ask', sessionAgentId: 'agy' }, notice]),
  ['ask', 'early', 'notice'],
);
// Two notices then a reply: both go.
assert.deepEqual(
  ids([ask, notice, { ...notice, id: 'notice2' }, { id: 'reply', sourceMessageId: 'ask', sessionAgentId: 'agy' }]),
  ['ask', 'reply'],
);
// Retries that all failed leave the raw text: the notice stays, since
// nothing recovered.
assert.deepEqual(
  ids([
    ask,
    notice,
    { id: 'raw', sourceMessageId: 'ask', sessionAgentId: 'agy', protocolRawFallback: true },
  ]),
  ['ask', 'notice', 'raw'],
);
// A notice whose retry the user stopped is dropped: no retry is coming.
assert.deepEqual(ids([ask, { ...notice, protocolRetryWithdrawn: true }]), ['ask']);

console.log('protocolRetryNotices tests passed');
