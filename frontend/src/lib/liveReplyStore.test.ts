import assert from 'node:assert/strict';
import {
  applyAgentDelta,
  clearLiveReply,
  followLiveReply,
  getLiveReplyText,
  isAgentDeltaEvent,
  liveStructuredReplyText,
  resetLiveReplies,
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

followLiveReply('r1');
followLiveReply('r2');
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

// A run not seen from its start is not stitched (it may have a gap).
applyAgentDelta(delta('late', '答'));
assert.equal(getLiveReplyText('late'), '');
// After a reconnect, earlier text is dropped and runs are no longer followed,
// so "正式回答" with "回" missed never shows as "正答".
followLiveReply('gap');
applyAgentDelta(delta('gap', '[{"type":"send","content":"正式'));
resetLiveReplies();
assert.equal(getLiveReplyText('gap'), '');
applyAgentDelta(delta('gap', '答'));
assert.equal(getLiveReplyText('gap'), '');

// A complete example array before the reply does not hide the reply.
assert.equal(
  liveStructuredReplyText('範例 [{"a":1}]\n[{"type":"send","content":"正式回答'),
  '正式回答',
);
assert.equal(liveStructuredReplyText('範例 [{"a":1}] 而已'), '');
// A complete example that does show text still gives way to the reply after it.
assert.equal(
  liveStructuredReplyText(
    'Example [{"type":"send","content":"This is only an example"}]\n[{"type":"send","content":"Done"',
  ),
  'Done',
);
// An array quoted inside the open reply is part of it, not a new reply.
assert.equal(
  liveStructuredReplyText('[{"type":"send","content":"see [{\\"type\\":\\"send\\"}] here'),
  'see [{"type":"send"}] here',
);

// Old runs are dropped past the cap.
for (let i = 0; i < 40; i += 1) {
  followLiveReply(`cap${i}`);
  applyAgentDelta(delta(`cap${i}`, 'x'));
}
assert.equal(getLiveReplyText('cap0'), '');
assert.equal(getLiveReplyText('cap39'), 'x');

console.log('liveReplyStore tests passed');

// The same rule as the backend's parse (`last_separate_protocol_array`): the
// last complete separate array is the reply, so what streams is what is kept.
assert.equal(
  liveStructuredReplyText(
    'Example:\n[{"type":"send","to":"you","content":"Example"}]\nReply: [{"type":"send","to":"you","content":"Actual"}]',
  ),
  'Actual',
);
// Data after the reply does not replace it, and inline arrays follow the
// same rule (backend: `parse_agent_protocol_messages_keeps_the_reply_over_later_data_and_inline_examples`).
assert.equal(
  liveStructuredReplyText('[{"type":"send","to":"you","content":"Actual"}]\nMetrics: [{"ms":43}]'),
  'Actual',
);
assert.equal(
  liveStructuredReplyText(
    'Example: [{"type":"send","to":"you","content":"Example"}]\nReply: [{"type":"send","to":"you","content":"Actual"}]',
  ),
  'Actual',
);
