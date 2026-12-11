import assert from 'node:assert/strict';
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { renderToStaticMarkup } from 'react-dom/server';
import { JSDOM } from 'jsdom';
import { registerHooks } from 'node:module';
import type { ChatRunActivityLine, ChatRunActivityLineType } from '@/types';

// The panel imports its stylesheet; Node cannot load CSS, so serve it empty.
registerHooks({
  load(url, context, nextLoad) {
    if (url.endsWith('.css')) return { format: 'module', source: '', shortCircuit: true };
    return nextLoad(url, context);
  },
});
const { AgentActivityPanel } = await import('./AgentActivityPanel');

const labels = { loading: 'Loading', cleaned: 'Cleaned', error: 'Error', empty: 'Empty' };
let sequence = 0;
const line = (line_type: ChatRunActivityLineType, content: string): ChatRunActivityLine => {
  sequence += 1;
  return {
    line_id: `line-${sequence}`,
    run_id: 'run',
    session_id: 'session',
    session_agent_id: 'member',
    agent_id: 'agent',
    agent_name: 'agy',
    sequence,
    line_type,
    stream_type: 'assistant' as ChatRunActivityLine['stream_type'],
    content,
    created_at: '2026-12-11T08:00:00Z',
  };
};
const translate = (key: string) =>
  key === 'agentActivity.thinking.summary' ? '思考過程' : key;

const reasoning = 'SECRET_REASONING about which files to inspect first';
const lines = [
  line('thinking', '**Inspecting files**'),
  line('thinking', reasoning),
  line('thinking', 'and more SECRET_REASONING on the next line'),
  line('assistant', 'VISIBLE_REPLY to the user'),
  line('error', 'VISIBLE_ERROR happened'),
];

// Folded by default to its label alone: no preview that reads like the reply.
const folded = renderToStaticMarkup(
  <AgentActivityPanel lines={lines} labels={labels} translate={translate} />,
);
assert.match(folded, /<details class="wf-log-collapsed-group wf-log-thinking-group">/);
assert.match(folded, /<span class="wf-log-collapsed-label">思考過程<\/span>/);
assert.doesNotMatch(folded, /SECRET_REASONING/);
assert.doesNotMatch(folded, /wf-log-thinking-body/);
// Headers, replies and errors stay visible.
assert.match(folded, /wf-log-thinking-text[^>]*>.*Inspecting files/);
assert.match(folded, /VISIBLE_REPLY/);
assert.match(folded, /VISIBLE_ERROR/);

// Workflow logs keep their plain lines expanded.
const expanded = renderToStaticMarkup(
  <AgentActivityPanel lines={lines} labels={labels} translate={translate} collapseThinking={false} />,
);
assert.doesNotMatch(expanded, /wf-log-thinking-group/);
assert.match(expanded, /next line/);

// An opened block stays open while more thinking streams in.
const dom = new JSDOM('<div id="root"></div>', { pretendToBeVisual: true });
Object.assign(globalThis, { window: dom.window, document: dom.window.document, IS_REACT_ACT_ENVIRONMENT: true });
const root = createRoot(document.getElementById('root')!);
const streaming = lines.slice(0, 3);
await act(async () => root.render(<AgentActivityPanel lines={streaming} labels={labels} translate={translate} />));
const details = () => document.querySelector('details.wf-log-thinking-group') as HTMLDetailsElement;
await act(async () => {
  details().open = true;
  details().dispatchEvent(new dom.window.Event('toggle'));
});
assert.ok(document.querySelector('.wf-log-thinking-body'), 'opening renders the reasoning');
const opened = details();
await act(async () =>
  root.render(
    <AgentActivityPanel
      lines={[...streaming, line('thinking', 'LATE_CHUNK of reasoning')]}
      labels={labels}
      translate={translate}
    />,
  ),
);
assert.equal(details(), opened, 'the same block is kept');
assert.ok(details().open, 'new chunks do not close it');
assert.match(document.querySelector('.wf-log-thinking-body')!.textContent ?? '', /LATE_CHUNK/);
await act(async () => root.unmount());
dom.window.close();

console.log('agent activity thinking tests passed');
