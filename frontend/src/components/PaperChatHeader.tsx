import { Activity, Brain, CalendarClock, ClipboardList, Database, Eraser, History, ListRestart, PanelRight, Users } from 'lucide-react';
import { useWorkspace } from '@/context/WorkspaceContext';
import { openGroupMemberPicker } from '@/lib/teamNavigation';
import { openAppPanel } from './AppPanels';
import { useRuntimeQuota } from './QuotaBars';

export function PaperChatHeader({ filesOpen, filesAvailable, onToggleFiles, screenCleared, onToggleScreenClear, onToggleOverview }: { filesOpen: boolean; filesAvailable: boolean; onToggleFiles: () => void; screenCleared: boolean; onToggleScreenClear: () => void; onToggleOverview?: () => void }) {
  const { sessions, activeSessionId, members, membersAsync, locale, t } = useWorkspace();
  const quotas = useRuntimeQuota();
  const zh = (locale === 'zh' || locale === 'zh-TW');
  const session = sessions.find(item => item.id === activeSessionId);
  const working = members.filter(member => member.status === 'run').length;
  const subtitle = membersAsync.loading
    ? (zh ? (locale === 'zh-TW' ? '正在載入成員…' : '正在加载成员…') : 'Loading members…')
    : membersAsync.error
      ? (zh ? (locale === 'zh-TW' ? '成員資訊不可用' : '成员信息不可用') : 'Members unavailable')
      : working > 0
        ? (zh ? (locale === 'zh-TW' ? `${members.length} 位成員 · ${working} 位正在工作` : `${members.length} 位成员 · ${working} 位正在工作`) : `${members.length} members · ${working} working`)
        : (zh ? (locale === 'zh-TW' ? `${members.length} 位成員` : `${members.length} 位成员`) : `${members.length} members`);
  const nowSec = Date.now() / 1000;
  const topQuota = quotas[0];
  const topPercent = topQuota
    ? Math.max(
        topQuota.primary && (!topQuota.primary.resets_at || topQuota.primary.resets_at > nowSec)
          ? topQuota.primary.used_percent
          : 0,
        topQuota.secondary && (!topQuota.secondary.resets_at || topQuota.secondary.resets_at > nowSec)
          ? topQuota.secondary.used_percent
          : 0,
      )
    : 0;
  const topCooldownMin = topQuota?.cooldown_until && topQuota.cooldown_until > nowSec
    ? Math.max(1, Math.ceil((topQuota.cooldown_until - nowSec) / 60))
    : null;
  const quotaLevel = topCooldownMin !== null || topPercent >= 90 ? 'high' : topPercent >= 80 ? 'mid' : 'ok';
  const quotaLabel = topCooldownMin !== null
    ? (zh ? (locale === 'zh-TW' ? `${topQuota?.runner} 冷卻 ${topCooldownMin}m` : `${topQuota?.runner} 冷却 ${topCooldownMin}m`) : `${topQuota?.runner} ${topCooldownMin}m`)
    : topQuota
      ? `${topQuota.runner} ${Math.round(topPercent)}%`
      : (zh ? (locale === 'zh-TW' ? '額度' : '额度') : 'Quotas');
  const tool = (label: string, onClick: () => void, icon: React.ReactNode) => (
    <button type="button" className="paper-icon-button" aria-label={label} title={label} onClick={onClick}>{icon}</button>
  );
  return <header className="paper-chat-heading">
    <div><h1>{session?.title ?? (zh ? (locale === 'zh-TW' ? '協作聊天' : '协作聊天') : 'Team chat')}</h1><p>{subtitle}</p></div>
    <div className="paper-chat-actions">
      <button
        type="button"
        className="paper-quota-pill"
        data-level={quotaLevel}
        title={zh ? (locale === 'zh-TW' ? '檢視即時額度與自動換家策略' : '查看实时额度与自动换家策略') : 'View subscription quotas and auto-failover'}
        onClick={() => openAppPanel('quota')}
      >
        <i className="paper-quota-dot" aria-hidden="true" />
        <Activity size={13} />
        <span>{quotaLabel}</span>
      </button>
      {tool(zh ? (locale === 'zh-TW' ? '歷史證據召回 (Brain Recall)' : '历史证据召回 (Brain Recall)') : 'Brain Recall (Evidence)', () => openAppPanel('recall'), <Database size={20} />)}
      {tool(zh ? (locale === 'zh-TW' ? '共享大腦' : '共享大脑') : 'Shared brain', () => openAppPanel('brain'), <Brain size={20} />)}
      {tool(zh ? (locale === 'zh-TW' ? '定時任務' : '定时任务') : 'Schedules', () => openAppPanel('schedules'), <CalendarClock size={20} />)}
      {tool(zh ? (locale === 'zh-TW' ? '活動記錄' : '活动记录') : 'Activity log', () => openAppPanel('activity'), <History size={20} />)}
      {onToggleOverview && tool(t('overview.title'), onToggleOverview, <ClipboardList size={20} />)}
      {tool(screenCleared ? t('chat.screenClear.restore') : t('chat.screenClear.action'), onToggleScreenClear, screenCleared ? <ListRestart size={20} /> : <Eraser size={20} />)}
      <span className="paper-chat-actions-divider" aria-hidden="true" />
      {tool(zh ? (locale === 'zh-TW' ? '新增成員' : '添加成员') : 'Add members', openGroupMemberPicker, <Users size={20} />)}
      <button type="button" className="paper-icon-button" aria-label={zh ? (locale === 'zh-TW' ? '檔案與變更' : '文件与变更') : 'Files and changes'} disabled={!filesAvailable} title={filesAvailable ? (zh ? (locale === 'zh-TW' ? '檔案與變更' : '文件与变更') : 'Files and changes') : (zh ? (locale === 'zh-TW' ? '請放大視窗檢視檔案與變更' : '请放大窗口查看文件与变更') : 'Widen the window to view files and changes')} aria-pressed={filesOpen} onClick={onToggleFiles}><PanelRight size={20} /></button>
    </div>
  </header>;
}
