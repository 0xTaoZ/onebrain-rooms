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
// Adjacent full-width punctuation does not stack two half-width gaps.
assert.match(markup, /\[text-spacing-trim:normal\]/);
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
