import assert from 'node:assert/strict';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import {
  AgentMarkdown,
  cjkFriendlyEmphasis,
  extractAgentMarkdownParts,
} from './AgentMarkdown';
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
assert.match(punctuation, /明顯<span class="cjk-halt cjk-halt-close">）<\/span>：可以。/);
assert.match(punctuation, /<code[^>]*>a）：b<\/code>/, 'code keeps its text');
assert.match(punctuation, /試，好<span class="cjk-halt cjk-halt-close">」<\/span>。/);
assert.doesNotMatch(punctuation, /text-spacing-trim/);
// An opening mark first in a pair is marked half-width but not as closing.
assert.match(
  renderToStaticMarkup(<AgentMarkdown content={'見（「甲」）'} />),
  /見<span class="cjk-halt cjk-halt-open">（<\/span>「甲<span class="cjk-halt cjk-halt-close">」<\/span>）/,
);

// A pair split by markup still closes up: the mark before the boundary is
// the one set half-width. Separate paragraphs and code never pair.
const across = renderToStaticMarkup(
  <AgentMarkdown
    content={'**第一階段（效果）**：開始。\n\n他說「**好**」，然後。\n\n結尾。\n\n「下一段\n\n看 `x`：y（`z`）。'}
  />,
);
assert.match(across, /效果<span class="cjk-halt cjk-halt-close">）<\/span><\/strong>：開始/);
assert.match(across, /<strong>好<\/strong><span class="cjk-halt cjk-halt-close">」<\/span>，然後/);
assert.match(across, /結尾。<\/p>/, 'no pair across paragraphs');
assert.match(across, /<\/code>：y（<code/, 'code breaks a pair');
assert.match(
  across,
  /<\/code><span class="cjk-halt cjk-halt-close">）<\/span>。<\/p>/,
  'a pair after code still closes up within its text',
);
const code = markup.match(/<code class="([^"]*)"/)?.[1] ?? '';
assert.doesNotMatch(code, /\bborder\b/);
assert.match(code, /font-normal/);
assert.match(code, /\[box-decoration-break:clone\]/);

// Chinese names its script, so CSS can pick Traditional or Simplified glyphs.
assert.equal(htmlLangForLocale('zh-TW' as Parameters<typeof htmlLangForLocale>[0]), 'zh-Hant');
assert.equal(htmlLangForLocale('zh'), 'zh-Hans');
assert.equal(htmlLangForLocale('ja'), 'ja');
assert.equal(htmlLangForLocale('en'), 'en');

// ---- Bold next to Chinese punctuation ----------------------------------------
const bold = (md: string) => renderToStaticMarkup(<AgentMarkdown content={md} />);
// A closing ** after punctuation and before a letter still closes.
assert.match(bold('**他說「好」。**接著是一般文字。'), /<strong>他說「好<span class="cjk-halt cjk-halt-close">」<\/span>。<\/strong>接著/);
// An opening ** after a letter and before punctuation still opens.
assert.match(bold('文字**「引號」**後面'), /文字<strong>「引號」<\/strong>後面/);
// No zero-width space is added to the page.
assert.ok(!bold('**他說「好」。**接著').includes('​'));
// Runs of bold separated by punctuation still pair up as written.
assert.match(bold('**重點**、**次重點**、**再一個**。'), /<strong>重點<\/strong>、<strong>次重點<\/strong>、<strong>再一個<\/strong>。/);
// Code is left alone.
assert.equal(cjkFriendlyEmphasis('`。**接`'), '`。**接`');
assert.equal(cjkFriendlyEmphasis('```\n。**接\n```'), '```\n。**接\n```');
// Plain English emphasis is untouched.
assert.equal(cjkFriendlyEmphasis('a **b** c'), 'a **b** c');
// The private-use mark used for this never reaches the page.
assert.ok(!bold('**他說「好」。**接著').includes(''));
// Every fence family and length is code: tildes, longer fences, unclosed fences.
assert.equal(cjkFriendlyEmphasis('~~~python\nname = "。**接"\n~~~'), '~~~python\nname = "。**接"\n~~~');
assert.equal(cjkFriendlyEmphasis('````\n```\n。**接\n````'), '````\n```\n。**接\n````');
assert.equal(cjkFriendlyEmphasis('~~~\n。**接\n```\n。**接'), '~~~\n。**接\n```\n。**接');
assert.equal(cjkFriendlyEmphasis('``a ` 。**接``'), '``a ` 。**接``');
// Copied code keeps its exact text even when prose around it is adjusted.
assert.match(
  bold('**他說「好」。**接著\n\n~~~\nname = "。**接"\n~~~'),
  /name = &quot;。\*\*接&quot;/,
);
// Link destinations, reference definitions and URLs keep every character.
assert.equal(cjkFriendlyEmphasis('[開啟](https://example.com/。**接)'), '[開啟](https://example.com/。**接)');
assert.equal(cjkFriendlyEmphasis('[a]: https://example.com/。**接'), '[a]: https://example.com/。**接');
assert.equal(cjkFriendlyEmphasis('見 https://example.com/。**接'), '見 https://example.com/。**接');
assert.match(
  bold('**他說「好」。**接著 [開啟](https://example.com/。**接)'),
  /href="https:\/\/example.com\/%E3%80%82\*\*%E6%8E%A5"/,
);
// Zero-width spaces the author wrote are kept.
assert.match(bold('alpha​beta'), /alpha​beta/);
assert.match(bold('**他說「好」。**接著 alpha​beta'), /alpha​beta/);

// An opening pair split by markup trims the first mark.
assert.match(
  bold('見（**「甲」**）與（「乙」）。'),
  /見<span class="cjk-halt cjk-halt-open cjk-halt-cross">（<\/span><strong>/,
);

console.log('agent markdown tests passed');
