import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';

// ChatComposer imports stylesheets; Node only needs its pure helpers.
registerHooks({
  load(url, context, nextLoad) {
    if (url.endsWith('.css')) {
      return { format: 'module', source: 'export default {};', shortCircuit: true };
    }
    return nextLoad(url, context);
  },
});

const { mentionQueryAt, filterMentionMembers } = await import('./ChatComposer');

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

console.log('mention picker tests passed');
