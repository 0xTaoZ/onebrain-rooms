import assert from 'node:assert/strict';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { QuotaBars } from './QuotaBars';
import type { RuntimeQuota } from '../../../shared/types';

const now = 1_765_000_000;

const exactQuota: RuntimeQuota = {
  scope_key: 'CLAUDE_CODE',
  runner: 'CLAUDE_CODE',
  model_name: null,
  source: 'exact_api',
  plan: 'max_20x',
  primary: { used_percent: 82, window_minutes: 300, resets_at: now + 3600 },
  secondary: { used_percent: 94, window_minutes: 10080, resets_at: now + 86400 },
  limit_reached: false,
  learned_samples: 0,
  cooldown_until: null,
  last_hit_kind: null,
  severity_percent: 94,
  observed_at: null,
};

const exactMarkup = renderToStaticMarkup(
  <QuotaBars quota={exactQuota} zh={false} nowSeconds={now} />,
);
assert.match(exactMarkup, /data-level="mid"/);
assert.match(exactMarkup, /data-level="high"/);
assert.match(exactMarkup, /82%/);
assert.match(exactMarkup, /94%/);

const learnedQuota: RuntimeQuota = {
  scope_key: 'KIMI_CODE::kimi-k2',
  runner: 'KIMI_CODE',
  model_name: 'kimi-k2',
  source: 'learned',
  plan: null,
  primary: { used_percent: 65, window_minutes: 300, resets_at: now + 1800 },
  secondary: null,
  limit_reached: false,
  learned_samples: 3,
  cooldown_until: null,
  last_hit_kind: null,
  severity_percent: 65,
  observed_at: null,
};

const learnedMarkup = renderToStaticMarkup(
  <QuotaBars quota={learnedQuota} zh={true} nowSeconds={now} />,
);
assert.match(learnedMarkup, /自学习 · 已学 3 次/);
assert.match(learnedMarkup, /data-source="learned"/);
assert.match(learnedMarkup, /65%/);

const cooldownOnlyQuota: RuntimeQuota = {
  scope_key: 'GEMINI',
  runner: 'GEMINI',
  model_name: null,
  source: 'observed_cooldown',
  plan: null,
  primary: null,
  secondary: null,
  limit_reached: true,
  learned_samples: 0,
  cooldown_until: now + 600,
  last_hit_kind: 'soft_rate_limit',
  severity_percent: 100,
  observed_at: null,
};

const cooldownMarkup = renderToStaticMarkup(
  <QuotaBars quota={cooldownOnlyQuota} zh={true} nowSeconds={now} />,
);
assert.match(cooldownMarkup, /冷却中 · 10m/);
assert.match(cooldownMarkup, /解除/);

const twExactMarkup = renderToStaticMarkup(
  <QuotaBars quota={exactQuota} zh={true} locale="zh-TW" nowSeconds={now} />,
);
assert.match(twExactMarkup, /5 小時/);
assert.match(twExactMarkup, /本週/);
assert.match(twExactMarkup, /1 小時後重置/);
assert.doesNotMatch(twExactMarkup, /小时|本周|后重置/);

const twDaysMarkup = renderToStaticMarkup(
  <QuotaBars
    quota={{ ...exactQuota, secondary: { used_percent: 13, window_minutes: 10080, resets_at: now + 5 * 86400 } }}
    zh={true}
    locale="zh-TW"
    nowSeconds={now}
  />,
);
assert.match(twDaysMarkup, /5 天後重置/);

const twLearnedMarkup = renderToStaticMarkup(
  <QuotaBars quota={learnedQuota} zh={true} locale="zh-TW" nowSeconds={now} />,
);
assert.match(twLearnedMarkup, /自學習 · 已學 3 次/);

const twCooldownMarkup = renderToStaticMarkup(
  <QuotaBars quota={cooldownOnlyQuota} zh={true} locale="zh-TW" nowSeconds={now} />,
);
assert.match(twCooldownMarkup, /冷卻中 · 10m/);

const zhExactMarkup = renderToStaticMarkup(
  <QuotaBars quota={exactQuota} zh={true} locale="zh" nowSeconds={now} />,
);
assert.match(zhExactMarkup, /5 小时/);
assert.match(zhExactMarkup, /本周/);

console.log('QuotaBars rendering tests: PASS');
