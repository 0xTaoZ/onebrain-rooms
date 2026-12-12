import assert from 'node:assert/strict';
import { buildMarkdownDraft } from './markdownDraft';

const messages = [
  { id: 'q', sender: 'you', text: '有什麼建議？\n第二行', createdAt: '2026-12-12T04:00:00Z' },
  { id: 'a', sender: '@codex', text: 'raw', replyText: '建議 A', sourceMessageId: 'q', createdAt: '2026-12-12T04:01:00Z' },
  { id: 'b', sender: '@antigravity', text: '建議 B', sourceMessageId: 'q' },
  { id: 'c', sender: '@claude', text: '沒選' },
];
const labels = { title: '整理', question: '問題：' };

const md = buildMarkdownDraft(messages, new Set(['b', 'a']), labels);
// Chat order, not pick order; the reply text, not the raw protocol.
assert.ok(md.indexOf('## codex') < md.indexOf('## antigravity'));
assert.ok(md.startsWith('# 整理\n\n## codex · 2026-12-12 '));
assert.ok(md.includes('> 問題：有什麼建議？\n'));
assert.ok(!md.includes('第二行'));
assert.ok(md.includes('建議 A') && !md.includes('raw'));
assert.ok(md.includes('\n\n---\n\n## antigravity\n> 問題：'));
assert.ok(!md.includes('沒選'));

// Nothing picked: just the title.
assert.equal(buildMarkdownDraft(messages, new Set(), labels), '# 整理\n\n\n');

console.log('markdownDraft tests passed');
