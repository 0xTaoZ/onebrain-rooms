import assert from 'node:assert/strict';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { AgentMarkdown, extractAgentMarkdownParts } from './AgentMarkdown';
import { htmlLangForLocale } from '../context/workspace/workspaceContextUtils';

// Only the first non-empty line addresses anyone.
const parts = extractAgentMarkdownParts('\n@you @codex 結論在前\n\n@claude 這行是內文，不是收件人');
assert.deepEqual(parts.mentions, ['@you', '@codex']);
assert.match(parts.markdown, /^結論在前/);
assert.match(parts.markdown, /@claude 這行是內文/);

// Body text sits above secondary text; inline code is light and wraps with
// rounded ends on each line.
const markup = renderToStaticMarkup(<AgentMarkdown content={'用 `brain.rs` 修好了'} />);
assert.match(markup, /text-\[var\(--ink-body,var\(--ink\)\)\]/);
assert.doesNotMatch(markup, /text-\[var\(--ink-muted\)\][^"]*select-text/);
assert.match(markup, /\[text-autospace:normal\]/);
// Adjacent full-width punctuation: the first mark is set half-width, so the
// pair does not show a whole empty cell; lone marks and code are untouched.
const punctuation = renderToStaticMarkup(
  <AgentMarkdown content={'結論（效果最明顯）：可以。用 `a）：b` 試，好」。'} />,
);
assert.match(punctuation, /明顯<span class="cjk-halt">）<\/span>：可以。/);
assert.match(punctuation, /<code[^>]*>a）：b<\/code>/, 'code keeps its text');
assert.match(punctuation, /試，好<span class="cjk-halt">」<\/span>。/);
assert.doesNotMatch(punctuation, /text-spacing-trim/);
const code = markup.match(/<code class="([^"]*)"/)?.[1] ?? '';
assert.doesNotMatch(code, /\bborder\b/);
assert.match(code, /font-normal/);
assert.match(code, /\[box-decoration-break:clone\]/);

// Chinese names its script, so CSS can pick Traditional or Simplified glyphs.
assert.equal(htmlLangForLocale('zh-TW'), 'zh-Hant');
assert.equal(htmlLangForLocale('zh'), 'zh-Hans');
assert.equal(htmlLangForLocale('ja'), 'ja');
assert.equal(htmlLangForLocale('en'), 'en');

console.log('agent markdown tests passed');
