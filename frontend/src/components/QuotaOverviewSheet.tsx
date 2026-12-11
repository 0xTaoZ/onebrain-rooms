import { useEffect, useState } from 'react';
import { Activity, RefreshCw, ShieldAlert, SlidersHorizontal, X } from 'lucide-react';
import { sessionAgentsApi } from '@/lib/api';
import { useWorkspace } from '@/context/WorkspaceContext';
import { AgentCharacterAvatar } from './AgentCharacterAvatar';
import { AgentProfileSheet } from './AgentProfileSheet';
import { QuotaBars, refreshRuntimeQuota, useRuntimeQuota } from './QuotaBars';
import type { BackendChatSessionAgent } from '@/types';
import type { FailoverTarget, RuntimeQuota } from '../../../shared/types';

function quotaSourceLabel(quota: RuntimeQuota, locale: string): string {
  const zh = locale === 'zh' || locale === 'zh-TW';
  switch (quota.source) {
    case 'exact_local':
      return zh ? (locale === 'zh-TW' ? '本機精確讀取' : '本地精确读取') : 'Local probe';
    case 'exact_api':
      return zh ? (locale === 'zh-TW' ? '官方即時介面' : '官方实时接口') : 'Live API';
    case 'learned':
      return zh ? (locale === 'zh-TW' ? '自學習限額' : '自学习限额') : 'Self-learned';
    case 'observed_cooldown':
      return zh ? (locale === 'zh-TW' ? '限流冷卻' : '限流冷却') : 'Cooldown';
  }
}

function failoverModeLabel(mode: string | undefined, locale: string): string {
  const zh = locale === 'zh' || locale === 'zh-TW';
  switch (mode) {
    case 'preemptive':
      return zh ? (locale === 'zh-TW' ? '達閾值提前換家' : '达阈值提前换家') : 'Preemptive';
    case 'on_limit':
      return zh ? (locale === 'zh-TW' ? '撞限立即換家' : '撞限立即换家') : 'On limit';
    case 'off':
      return zh ? (locale === 'zh-TW' ? '關閉' : '关闭') : 'Off';
    default:
      return zh ? (locale === 'zh-TW' ? '撞限立即換家（預設）' : '撞限立即换家（默认）') : 'On limit (default)';
  }
}

export function QuotaOverviewSheet({
  sessionId,
  onClose,
}: {
  sessionId: string;
  onClose: () => void;
}) {
  const { locale, members } = useWorkspace();
  const zh = (locale === 'zh' || locale === 'zh-TW');
  const quotas = useRuntimeQuota();
  const [sessionAgents, setSessionAgents] = useState<BackendChatSessionAgent[]>([]);
  const [editingMemberId, setEditingMemberId] = useState<string | null>(null);

  useEffect(() => {
    refreshRuntimeQuota();
    void sessionAgentsApi.list(sessionId).then(setSessionAgents).catch(() => undefined);
  }, [sessionId]);

  const byId = new Map(sessionAgents.map(sa => [sa.id, sa]));

  return (
    <>
      {editingMemberId && (
        <AgentProfileSheet
          memberId={editingMemberId}
          onClose={() => {
            setEditingMemberId(null);
            void sessionAgentsApi.list(sessionId).then(setSessionAgents).catch(() => undefined);
          }}
        />
      )}
      <div
        className="ui-sheet-backdrop"
        role="dialog"
        aria-modal="true"
        aria-label={zh ? (locale === 'zh-TW' ? '訂閱額度與自動換家總覽' : '订阅额度与自动换家总览') : 'Quotas & Auto-Failover'}
        onClick={onClose}
      >
        <div className="ui-sheet ui-sheet-wide" onClick={e => e.stopPropagation()}>
          <div className="ui-sheet-head">
            <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
              <Activity size={18} />
              <strong>{zh ? (locale === 'zh-TW' ? '額度監控與自動換家策略' : '额度监控与自动换家策略') : 'Subscription Quotas & Auto-Failover'}</strong>
            </div>
            <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
              <button
                type="button"
                className="ui-sheet-close"
                title={zh ? (locale === 'zh-TW' ? '重新整理額度' : '刷新额度') : 'Refresh'}
                aria-label={zh ? (locale === 'zh-TW' ? '重新整理額度' : '刷新额度') : 'Refresh'}
                onClick={() => refreshRuntimeQuota()}
              >
                <RefreshCw size={15} />
              </button>
              <button type="button" className="ui-sheet-close" onClick={onClose} aria-label={zh ? (locale === 'zh-TW' ? '關閉' : '关闭') : 'Close'}>
                <X size={18} />
              </button>
            </div>
          </div>

          <p className="ui-sheet-hint">
            {zh
              ? (locale === 'zh-TW' ? '按緊張程度自動排序：超過 80% 橙色預警、90% 紅色告警或觸發冷卻；設定接力鏈後，舊訂閱耗盡會零斷點切到新模型並自帶共享大腦上下文。' : '按紧张程度自动排序：超过 80% 橙色预警、90% 红色告警或触发冷却；配置接力链后，旧订阅耗尽会零断点切到新模型并自带共享大脑上下文。')
              : 'Sorted by urgency. Configure per-member failover chains to switch providers seamlessly without losing Team Brain context.'}
          </p>

          <p className="ui-sheet-label">{zh ? (locale === 'zh-TW' ? '各訂閱即時額度與自學習狀態' : '各订阅实时额度与自学习状态') : 'Runtime Quotas'}</p>
          {quotas.length === 0 ? (
            <p className="ui-page-empty" style={{ padding: '16px 0' }}>
              {zh ? (locale === 'zh-TW' ? '尚無已觀測到的額度資料；各 Agent 跑起來後會自動取樣或記錄限流。' : '暂无已观测到的额度数据；各 Agent 跑起来后会自动采样或记录限流。') : 'No quota telemetry yet; telemetry populates automatically as agents run.'}
            </p>
          ) : (
            <div className="ui-quota-sheet-grid">
              {quotas.map(quota => (
                <div key={quota.scope_key} className="ui-panel ui-quota-sheet-card">
                  <div className="ui-quota-sheet-card-head">
                    <strong>{quota.runner}{quota.model_name ? ` · ${quota.model_name}` : ''}</strong>
                    <span className="ui-brain-pill">{quotaSourceLabel(quota, locale)}</span>
                  </div>
                  <QuotaBars quota={quota} zh={zh} locale={locale} />
                </div>
              ))}
            </div>
          )}

          <p className="ui-sheet-label">{zh ? (locale === 'zh-TW' ? '目前群成員接力鏈' : '当前群成员接力链') : 'Group Member Failover Chains'}</p>
          <ul className="ui-sheet-list">
            {members.map(member => {
              const sa = byId.get(member.id);
              const failover = sa?.execution_config?.failover;
              const targets = failover?.chain ?? [];
              return (
                <li key={member.id} className="ui-quota-failover-row">
                  <span className="paper-person-avatar" style={{ width: 32, height: 32 }}>
                    <AgentCharacterAvatar identity={`${member.runner ?? ''} ${member.name} ${member.modelName}`}>
                      {member.avatar}
                    </AgentCharacterAvatar>
                  </span>
                  <div className="ui-sheet-name">
                    <strong>{member.name.replace(/^@/, '')}</strong>
                    <small>
                      {member.modelName || member.runner || 'default'} · {failoverModeLabel(failover?.mode, locale)}
                      {targets.length > 0
                        ? ` → ${targets.map((t: FailoverTarget) => (t.model_name ? `${t.runner_type}/${t.model_name}` : t.runner_type)).join(' → ')}`
                        : (zh ? (locale === 'zh-TW' ? ' · 尚未繫結備用模型' : ' · 尚未绑定备用模型') : ' · no fallback targets')}
                    </small>
                  </div>
                  <button
                    type="button"
                    className="ui-btn"
                    onClick={() => setEditingMemberId(member.id)}
                  >
                    <SlidersHorizontal size={13} />
                    {zh ? (locale === 'zh-TW' ? '設定換家' : '配置换家') : 'Configure'}
                  </button>
                </li>
              );
            })}
            {members.length === 0 && (
              <li style={{ color: 'var(--ink-tertiary)', fontSize: 12 }}>
                <ShieldAlert size={14} />
                {zh ? (locale === 'zh-TW' ? '目前群聊還沒有成員。' : '当前群聊还没有成员。') : 'No members in this group yet.'}
              </li>
            )}
          </ul>
        </div>
      </div>
    </>
  );
}
