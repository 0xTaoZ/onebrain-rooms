import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolvePaperScheme } from './workspaceContextUtils';

// The preference picks the paper layout's colours.
assert.equal(resolvePaperScheme('paper', 'dark'), 'light');
assert.equal(resolvePaperScheme('light', 'dark'), 'light');
assert.equal(resolvePaperScheme('dark', 'light'), 'dark');
assert.equal(resolvePaperScheme('system', 'dark'), 'dark');
assert.equal(resolvePaperScheme('system', 'light'), 'light');

// Dark rules apply only with the dark scheme, so light paper is unchanged.
const css = readFileSync(new URL('../../styles/ui-paper-dark.css', import.meta.url), 'utf8');
const selectors = css
  .replace(/\/\*[\s\S]*?\*\//g, '')
  .split('}')
  .map((rule) => rule.split('{')[0].trim())
  .filter(Boolean);
for (const selectorList of selectors) {
  for (const selector of selectorList.split(/,(?![^(]*\))/)) {
    assert.ok(
      selector.trim().startsWith('body[data-mode="paper"][data-paper-scheme="dark"]'),
      `unscoped dark rule: ${selector.trim()}`,
    );
  }
}

console.log('paper scheme tests passed');
