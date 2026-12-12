import assert from 'node:assert/strict';

const store = new Map<string, string>();
(globalThis as { window?: unknown }).window = {
  localStorage: {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => void store.set(key, value),
  },
};

const {
  applyChatClear,
  chatClearPoint,
  getChatClearedAt,
  nextChatClearPoint,
  setChatClearedAt,
} = await import('./chatScreenClear');

const at = (minute: number) => `2026-12-12T03:${String(minute).padStart(2, '0')}:00Z`;
type Msg = { id: string; createdAt?: string; isAgentRunning?: boolean; isThinking?: boolean };
const messages: Msg[] = [
  { id: 'a', createdAt: at(1) },
  { id: 'b', createdAt: at(2) },
  { id: 'c', createdAt: at(3), isAgentRunning: true },
  { id: 'd', createdAt: at(4), isThinking: true },
];

// The clear point is the newest finished message, not a running reply.
assert.equal(chatClearPoint(messages), at(2));
assert.equal(chatClearPoint([]), null);
assert.equal(chatClearPoint([{ createdAt: undefined }]), null);

// Nothing cleared: everything shows.
assert.deepEqual(applyChatClear(messages, null), { visible: messages, hiddenCount: 0 });

// Cleared at b: a and b hide, running replies stay.
const cleared = applyChatClear(messages, at(2));
assert.deepEqual(cleared.visible.map((m) => m.id), ['c', 'd']);
assert.equal(cleared.hiddenCount, 2);

// Later messages and ones without a time (just sent here) show.
const later = applyChatClear(
  [...messages, { id: 'e', createdAt: at(5) }, { id: 'f' }] as Msg[],
  at(2),
);
assert.deepEqual(later.visible.map((m) => m.id), ['c', 'd', 'e', 'f']);

// A finished reply that ran across the clear is hidden only if it is older.
assert.deepEqual(
  applyChatClear<Msg>([{ id: 'c', createdAt: at(3) }], at(2)).visible.map((m) => m.id),
  ['c'],
);

// After a clear, newer finished messages can be cleared again; with nothing
// newer the button brings the hidden ones back.
assert.deepEqual(nextChatClearPoint(messages, null), { kind: 'clear', point: at(2) });
assert.deepEqual(nextChatClearPoint(messages, at(2)), { kind: 'restore' });
assert.deepEqual(
  nextChatClearPoint([...messages, { id: 'e', createdAt: at(5) }], at(2)),
  { kind: 'clear', point: at(5) },
);
assert.deepEqual(nextChatClearPoint([], null), { kind: 'none' });

// Kept per session; restoring removes it.
setChatClearedAt('s1', at(2));
setChatClearedAt('s2', at(9));
assert.equal(getChatClearedAt('s1'), at(2));
assert.equal(getChatClearedAt('s2'), at(9));
setChatClearedAt('s1', null);
assert.equal(getChatClearedAt('s1'), null);
assert.equal(getChatClearedAt('s2'), at(9));

// Bad stored data reads as nothing cleared.
store.set('onebrain-chat-cleared-at', '{oops');
assert.equal(getChatClearedAt('s2'), null);

console.log('chatScreenClear: PASS');
