import assert from 'node:assert/strict';
import {
  filterMentionMembers,
  insertMentionText,
  isBroadcastHandle,
  isImeComposingKey,
  mentionQueryAt,
} from './mentionPicker';

// Broadcast handles never open the picker, even when a member's name
// contains them, so pasting @all and pressing Enter sends the broadcast.
assert.ok(isBroadcastHandle('all'));
assert.ok(isBroadcastHandle('ALL'));
assert.ok(isBroadcastHandle('全體'));
assert.ok(isBroadcastHandle('全体'));
assert.ok(!isBroadcastHandle('alli'), 'typing on past @all completes members again');
assert.deepEqual(
  filterMentionMembers([{ name: 'allison' }], 'all').map((m) => m.name),
  ['allison'],
  'the filter alone would match, so the composer must check isBroadcastHandle',
);

// The picker follows the @ word at the cursor.
assert.equal(mentionQueryAt('@', 1), '');
assert.equal(mentionQueryAt('hi @ag', 6), 'ag');
assert.equal(mentionQueryAt('@all', 4), 'all');
assert.equal(mentionQueryAt('@all 大家看一下', 9), null, 'a space ends the mention');
assert.equal(mentionQueryAt('mail@host', 9), null, 'an @ inside a word is not a mention');
assert.equal(mentionQueryAt('@ag 之後', 3), 'ag', 'the cursor decides, not the end');

const members = [{ name: 'claude' }, { name: '@agy' }, { name: 'codex' }];
assert.deepEqual(filterMentionMembers(members, null), members, 'button: every member');
assert.deepEqual(filterMentionMembers(members, ''), members);
assert.deepEqual(filterMentionMembers(members, 'AG').map((m) => m.name), ['@agy']);
assert.deepEqual(
  filterMentionMembers(members, 'd').map((m) => m.name),
  ['claude', 'codex'],
  'contains, after starts-with',
);
// @all names no member, so the picker closes and Enter sends the message.
assert.deepEqual(filterMentionMembers(members, 'all'), []);

// Inserting a member replaces the @ word and leaves exactly one space after it.
assert.deepEqual(insertMentionText('hi @ag', 6, 6, '@agy'), { value: 'hi @agy ', cursor: 8 });
assert.deepEqual(
  insertMentionText('@cl 看一下', 3, 3, '@claude'),
  { value: '@claude 看一下', cursor: 8 },
  'an existing space is reused, not doubled',
);
assert.deepEqual(
  insertMentionText('請看看', 3, 3, '@codex'),
  { value: '請看看 @codex ', cursor: 11 },
  'glued text gets a leading space',
);

// Enter while an IME is composing (Zhuyin, Pinyin) never sends.
assert.equal(isImeComposingKey({ key: 'Enter', nativeEvent: { isComposing: true } }), true);
assert.equal(isImeComposingKey({ key: 'Enter', keyCode: 229 }), true, 'WebKit after compositionend');
assert.equal(isImeComposingKey({ key: 'Process' }), true);
assert.equal(isImeComposingKey({ key: 'Enter', keyCode: 13, nativeEvent: { isComposing: false } }), false);

console.log('mention picker tests passed');
