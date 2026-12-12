import assert from 'node:assert/strict';
import {
  applyAgentDelta,
  clearLiveReply,
  getLiveReplyText,
  isAgentDeltaEvent,
  liveStructuredReplyText,
  type AgentDeltaEvent,
} from './liveReplyStore';

const delta = (run: string, content: string, extra: Partial<AgentDeltaEvent> = {}): AgentDeltaEvent => ({
  type: 'agent_delta',
  session_id: 's',
  run_id: run,
  stream_type: 'assistant',
  content,
  delta: true,
  ...extra,
});

assert.ok(isAgentDeltaEvent({ type: 'agent_delta' }));
assert.ok(!isAgentDeltaEvent({ type: 'message_new' }));

// Deltas accumulate per run; thinking is ignored; a replacement resets.
applyAgentDelta(delta('r1', '[{"type":"send","content":"逐'));
applyAgentDelta(delta('r1', '字出'));
applyAgentDelta(delta('r1', '思考', { stream_type: 'thinking' }));
applyAgentDelta(delta('r2', 'other'));
assert.equal(getLiveReplyText('r1'), '[{"type":"send","content":"逐字出');
assert.equal(liveStructuredReplyText(getLiveReplyText('r1')), '逐字出');
applyAgentDelta(delta('r1', '[{"type":"send","content":"重來', { delta: false }));
assert.equal(liveStructuredReplyText(getLiveReplyText('r1')), '重來');
clearLiveReply('r1');
assert.equal(getLiveReplyText('r1'), '');
assert.equal(getLiveReplyText('r2'), 'other');

// Narration before the array, on the same line or the next.
assert.equal(liveStructuredReplyText('I will check.[{"type":"send","content":"好'), '好');
assert.equal(liveStructuredReplyText('I will check.\n[\n{"type":"send","content":"好'), '好');
assert.equal(liveStructuredReplyText('```json\n[{"type":"send","content":"圍欄'), '圍欄');
// Plain text, or an array only quoted in a string, is not a protocol reply.
assert.equal(liveStructuredReplyText('Just text'), null);
assert.equal(liveStructuredReplyText('Use [link](x) here'), null);
assert.equal(liveStructuredReplyText('say \\"[{\\"type\\"'), null);

// Old runs are dropped past the cap.
for (let i = 0; i < 40; i += 1) applyAgentDelta(delta(`cap${i}`, 'x'));
assert.equal(getLiveReplyText('cap0'), '');
assert.equal(getLiveReplyText('cap39'), 'x');

console.log('liveReplyStore tests passed');
