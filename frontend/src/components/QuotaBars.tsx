import { useEffect, useState } from 'react';
import { quotaApi } from '@/lib/api';
import type { RuntimeQuota } from '../../../shared/types';

let cache: { at: number; data: RuntimeQuota[] } | null = null;
const listeners = new Set<(data: RuntimeQuota[]) => void>();

/** Re-read every quota now, including sources that otherwise wait for a run. */
export function refreshRuntimeQuota(): void {
  cache = null;
  void quotaApi.list(true)
    .then(result => {
      cache = { at: Date.now(), data: result };
      for (const listener of listeners) listener(result);
    })
    .catch(() => undefined);
}

/** Quota per runtime, refreshed every minute and shared by every caller. */
export function useRuntimeQuota(): RuntimeQuota[] {
  const [data, setData] = useState<RuntimeQuota[]>(cache?.data ?? []);
  useEffect(() => {
    let alive = true;
    const onUpdate = (next: RuntimeQuota[]) => {
      if (alive) setData(next);
    };
    listeners.add(onUpdate);
    const load = () => {
      if (cache && Date.now() - cache.at < 30_000) {
        setData(cache.data);
        return;
      }
      quotaApi.list()
        .then(result => {
          cache = { at: Date.now(), data: result };
          if (alive) setData(result);
        })
        .catch(() => undefined);
    };
    load();
    const timer = window.setInterval(load, 60_000);
    return () => {
      alive = false;
      listeners.delete(onUpdate);
      window.clearInterval(timer);
    };
  }, []);
  return data;
}

/** Short and weekly usage of one runtime, plus learned limits and cooldown state. */
export function QuotaBars({ quota, zh, locale, nowSeconds }: { quota: RuntimeQuota; zh: boolean; locale?: string; nowSeconds?: number }) {
  const tw = zh && locale === 'zh-TW';
  /** Chinese text in the user's script: Traditional for zh-TW, otherwise Simplified. */
  const cn = (simplified: string, traditional: string) => (tw ? traditional : simplified);
  const [resetting, setResetting] = useState(false);
  const now = nowSeconds ?? Date.now() / 1000;
  const rows = [
    { window: quota.primary, label: quota.source === 'learned' ? (zh ? '估算' : 'Est.') : (zh ? cn('5 小时', '5 小時') : '5 h') },
    { window: quota.secondary, label: zh ? cn('本周', '本週') : 'Week' },
  ].filter(row => row.window);
  const cooldownRemainingMin = quota.cooldown_until && quota.cooldown_until > now
    ? Math.max(1, Math.ceil((quota.cooldown_until - now) / 60))
    : null;
  if (rows.length === 0 && cooldownRemainingMin === null) return null;

  const resetText = (at: number | null) => {
    if (!at) return '';
    const minutes = Math.max(0, Math.round((at - now) / 60));
    if (minutes < 60) return zh ? cn(`${minutes} 分钟后重置`, `${minutes} 分鐘後重置`) : `resets in ${minutes} min`;
    const hours = Math.round(minutes / 60);
    if (hours < 48) return zh ? cn(`${hours} 小时后重置`, `${hours} 小時後重置`) : `resets in ${hours} h`;
    return zh ? cn(`${Math.round(hours / 24)} 天后重置`, `${Math.round(hours / 24)} 天後重置`) : `resets in ${Math.round(hours / 24)} d`;
  };

  const resetCooldown = async (event: React.MouseEvent) => {
    event.stopPropagation();
    if (resetting) return;
    setResetting(true);
    try {
      await quotaApi.resetCooldown(quota.scope_key);
      refreshRuntimeQuota();
    } catch {
      // ignore reset errors; next poll will refresh
    } finally {
      setResetting(false);
    }
  };

  return (
    <span className="ui-quota" title={quota.observed_at ? `${zh ? cn('记录于', '記錄於') : 'recorded'} ${new Date(quota.observed_at).toLocaleString()}` : undefined}>
      {quota.source === 'learned' && (
        <span className="ui-quota-badge">
          {zh ? cn(`自学习 · 已学 ${quota.learned_samples} 次`, `自學習 · 已學 ${quota.learned_samples} 次`) : `Est. · ${quota.learned_samples} hits`}
        </span>
      )}
      {rows.map(({ window, label }) => {
        // A window whose reset time has passed starts from zero again.
        const used = window!.resets_at && window!.resets_at < now ? 0 : window!.used_percent;
        const level = used >= 90 ? 'high' : used >= 80 ? 'mid' : undefined;
        return (
          <span key={label} className="ui-quota-row" data-level={level} data-source={quota.source}>
            <span className="ui-quota-label">{label}</span>
            <span className="ui-quota-track" data-source={quota.source}>
              <span style={{ width: `${Math.min(100, used)}%` }} />
            </span>
            <span className="ui-quota-value">{Math.round(used)}%</span>
            <span className="ui-quota-reset">{resetText(window!.resets_at)}</span>
          </span>
        );
      })}
      {cooldownRemainingMin !== null && (
        <span className="ui-quota-cooldown">
          <span>{zh ? cn(`冷却中 · ${cooldownRemainingMin}m`, `冷卻中 · ${cooldownRemainingMin}m`) : `Cooldown · ${cooldownRemainingMin}m`}</span>
          <button
            type="button"
            className="ui-quota-reset-btn"
            disabled={resetting}
            onClick={event => void resetCooldown(event)}
          >
            {zh ? '解除' : 'Reset'}
          </button>
        </span>
      )}
    </span>
  );
}
