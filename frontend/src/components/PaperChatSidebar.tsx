import { AgentProfileSheet } from './AgentProfileSheet';
import { useCallback, useId, useState, type MouseEvent, type ReactNode } from 'react';
import { ArrowLeft, Brain, ChevronsLeft, FolderKanban, MessageCircle, MoreHorizontal, Plus, Search, Settings, Users, X } from 'lucide-react';
import { useWorkspace } from '@/context/WorkspaceContext';
import { AgentCharacterAvatar } from './AgentCharacterAvatar';
import { MemberActivityHeatmap } from './MemberActivityHeatmap';
import { openAppPanel } from './AppPanels';
import { SessionActionsMenu, type SessionMenuAnchor } from './SessionActionsMenu';

/** One line of plain text for a list preview: no Markdown markers or line breaks. */
const plainPreview = (text: string) =>
  text.replace(/```[\s\S]*?```/g, ' ').replace(/[*_`#>~]+/g, '').replace(/\[([^\]]*)\]\([^)]*\)/g, '$1').replace(/\s+/g, ' ').trim();
import { QuotaBars, useRuntimeQuota } from './QuotaBars';
import { openGroupMemberPicker } from '@/lib/teamNavigation';
import { copyPlainText } from '@/lib/clipboard';
import { sessionAgentsApi, type MemberCliSessions } from '@/lib/api';
import { projectDisplayName } from '@/lib/projectDisplay';
import type { Member, Session, SidebarNavigationTarget } from '@/types';

const LIST_COLLAPSED_KEY = 'onebrain-paper-list-collapsed';
const readListCollapsed = () => {
  try { return localStorage.getItem(LIST_COLLAPSED_KEY) === '1'; } catch { return false; }
};

export function PaperMemberAvatar({ member }: { member: Member }) {
  return <span className="paper-person-avatar"><AgentCharacterAvatar identity={`${member.runner ?? ''} ${member.name} ${member.modelName}`}>{member.avatar}</AgentCharacterAvatar></span>;
}

export function PaperChatSidebar({ activePage, workspaceNavigation, onSessionSelect, onCreateSession, onNavigate }: {
  activePage: SidebarNavigationTarget;
  workspaceNavigation: ReactNode;
  onSessionSelect: (id: string) => void;
  onCreateSession: () => void;
  onNavigate: (page: SidebarNavigationTarget) => void;
}) {
  const { locale, members, membersAsync, sessions, sessionsAsync, activeSessionId, messages, messagesAsync, projects, selectedProjectId, setSelectedProjectId, refreshSessions, showToast } = useWorkspace();
  const zh = (locale === 'zh' || locale === 'zh-TW');
  const panelId = useId();
  const [tab, setTab] = useState<'chats' | 'contacts'>('chats');
  const quotas = useRuntimeQuota();
  // A member without a chosen model shows that it uses its CLI's default.
  const modelLabel = (member: Member) =>
    !member.modelName || member.modelName.toUpperCase() === member.modelName && member.modelName === member.runner
      ? (zh ? (locale === 'zh-TW' ? '預設模型' : '默认模型') : 'Default model')
      : member.modelName;
  const [selectedMemberId, setSelectedMemberId] = useState<string | null>(null);

  const [showWorkspace, setShowWorkspace] = useState(false);
  // The conversation list folds away to leave just the rail; "Me" brings it back.
  const [listCollapsed, setListCollapsedState] = useState(readListCollapsed);
  const setListCollapsed = (value: boolean) => {
    setListCollapsedState(value);
    try { localStorage.setItem(LIST_COLLAPSED_KEY, value ? '1' : '0'); } catch { /* Storage may be disabled. */ }
  };
  const [editingMemberId, setEditingMemberId] = useState<string | null>(null);
  const [query, setQuery] = useState('');
  const [sessionMenu, setSessionMenu] = useState<SessionMenuAnchor | null>(null);
  const closeSessionMenu = useCallback(() => setSessionMenu(null), []);
  // Right-click, the menu key or Shift+F10 open the row's own menu instead of the webview's "Reload".
  const openSessionMenu = (session: Session, event: MouseEvent<HTMLElement>, fromButton = false) => {
    event.preventDefault();
    event.stopPropagation();
    const rect = event.currentTarget.getBoundingClientRect();
    const fromKeyboard = event.clientX === 0 && event.clientY === 0;
    setSessionMenu(current => fromButton && current?.session.id === session.id ? null : {
      session,
      x: fromButton || fromKeyboard ? rect.right - 180 : event.clientX,
      y: fromButton || fromKeyboard ? rect.bottom + 4 : event.clientY,
    });
  };
  const visibleMembers = membersAsync.loading || membersAsync.error ? [] : members;
  const selectedMember = visibleMembers.find(member => member.id === selectedMemberId);
  // Pages such as settings or the shared brain keep the chat list beside them.
  const navigationVisible = showWorkspace;
  const status = (member: Member) => member.status === 'run' ? (zh ? '正在工作' : 'Working') : member.status === 'on' ? (zh ? (locale === 'zh-TW' ? '空閒' : '空闲') : 'Idle') : (zh ? '不可用' : 'Unavailable');
  const showChats = () => { setListCollapsed(false); setShowWorkspace(false); setSelectedMemberId(null); setTab('chats'); onNavigate('workspace'); };
  const showMember = (id: string) => { setListCollapsed(false); setSelectedMemberId(id); setShowWorkspace(false); setTab('contacts'); onNavigate('workspace'); };
  const chatsShown = !navigationVisible && !selectedMember && tab === 'chats' && activePage === 'workspace';
  // "Me" folds the list when it already shows the chats, and opens it otherwise.
  const toggleChats = () => { if (chatsShown && !listCollapsed) setListCollapsed(true); else showChats(); };
  const meLabel = listCollapsed
    ? (zh ? (locale === 'zh-TW' ? '展開對話列表' : '展开会话列表') : 'Show conversations')
    : chatsShown
      ? (zh ? (locale === 'zh-TW' ? '收起對話列表' : '收起会话列表') : 'Hide conversations')
      : (zh ? (locale === 'zh-TW' ? '聊天' : '聊天') : 'Chats');
  const latestMessage = !messagesAsync.loading && !messagesAsync.error ? messages.filter(message => !message.isThinking).at(-1) : undefined;

  return (
    <div className="paper-navigation" data-list-collapsed={listCollapsed || undefined}>
      <SessionActionsMenu anchor={sessionMenu} onClose={closeSessionMenu} />
      {editingMemberId && <AgentProfileSheet key={editingMemberId} memberId={editingMemberId} onClose={() => setEditingMemberId(null)} />}
      <nav className="paper-agent-rail" aria-label={zh ? (locale === 'zh-TW' ? '成員與工作台' : '成员与工作台') : 'Members and workspace'}>
        <button type="button" className="paper-rail-person" aria-pressed={!navigationVisible && !selectedMember} aria-expanded={!listCollapsed} title={meLabel} onClick={toggleChats}>
          <span className="paper-person-avatar paper-self-avatar">{zh ? '我' : 'Me'}</span>
          <span>{zh ? '我' : 'Me'}</span>
        </button>
        <span className="paper-rail-divider" />
        <div className="paper-rail-members">
          {visibleMembers.map(member => (
            <button type="button" key={member.id} className="paper-rail-person" data-status={member.status} aria-pressed={!navigationVisible && selectedMember?.id === member.id} onClick={() => showMember(member.id)} title={`${member.name} · ${status(member)}`}>
              <PaperMemberAvatar member={member} />
              <span className="paper-status" data-status={member.status}><i />{status(member)}</span>
              <span className="paper-rail-name">{member.name.replace(/^@/, '')}</span>
            </button>
          ))}
          {membersAsync.loading && <span className="paper-rail-hint">{zh ? (locale === 'zh-TW' ? '載入中' : '加载中') : 'Loading'}</span>}
        </div>
        <button type="button" className="paper-rail-person paper-connect" onClick={openGroupMemberPicker}>
          <span className="paper-connect-avatar"><Plus size={24} /></span><span>{zh ? (locale === 'zh-TW' ? '接入成員' : '接入成员') : 'Add agent'}</span>
        </button>
        <div className="paper-rail-footer">
          <button type="button" className="paper-rail-person" aria-pressed={activePage === 'brain'} onClick={() => onNavigate('brain')}>
            <span className="paper-rail-tool"><Brain size={21} /></span><span>{zh ? (locale === 'zh-TW' ? '大腦' : '大脑') : 'Brain'}</span>
          </button>
          <button type="button" className="paper-rail-person" aria-pressed={navigationVisible} onClick={() => { if (listCollapsed) { setListCollapsed(false); setShowWorkspace(true); } else setShowWorkspace(value => !value); }}>
            <span className="paper-rail-tool"><FolderKanban size={21} /></span><span>{zh ? (locale === 'zh-TW' ? '工作台' : '工作台') : 'Workspace'}</span>
          </button>
          <button type="button" className="paper-rail-person" onClick={() => onNavigate('providers')}>
            <span className="paper-rail-tool"><Settings size={21} /></span><span>{zh ? (locale === 'zh-TW' ? '設定' : '设置') : 'Settings'}</span>
          </button>
        </div>
      </nav>

      <section className="paper-conversation-panel" aria-label={zh ? (locale === 'zh-TW' ? '對話與通訊錄' : '会话与通讯录') : 'Conversations and contacts'}>
        {navigationVisible ? <>
          <button type="button" className="paper-back" onClick={showChats}><ArrowLeft size={17} />{zh ? '返回聊天' : 'Back to chats'}</button>
          <div className="paper-original-navigation">{workspaceNavigation}</div>
        </> : <>
          <div className="paper-profile">
            {selectedMember ? <PaperMemberAvatar member={selectedMember} /> : <img className="paper-person-avatar" src="/logos/onebrain-logo.png" alt="" />}
            <div><strong>{selectedMember?.name.replace(/^@/, '') ?? 'OneBrain'}</strong><span>{selectedMember ? (zh ? (locale === 'zh-TW' ? '目前群成員資料' : '当前群成员资料') : 'Current group member') : (zh ? (locale === 'zh-TW' ? '你的協作空間' : '你的协作空间') : 'Your team space')}</span></div>
            <button type="button" className="paper-icon-button" aria-label={selectedMember ? (zh ? (locale === 'zh-TW' ? '成員設定' : '成员设置') : 'Member settings') : (zh ? (locale === 'zh-TW' ? '新增成員' : '添加成员') : 'Add members')} onClick={() => selectedMember ? setEditingMemberId(selectedMember.id) : openGroupMemberPicker()}><Settings size={19} /></button>
            <button type="button" className="paper-icon-button paper-list-collapse" aria-label={zh ? (locale === 'zh-TW' ? '收起對話列表' : '收起会话列表') : 'Hide conversations'} title={zh ? (locale === 'zh-TW' ? '收起對話列表（點左側「我」展開）' : '收起会话列表（点左侧「我」展开）') : 'Hide conversations (click Me to show)'} onClick={() => setListCollapsed(true)}><ChevronsLeft size={19} /></button>
          </div>
          {projects.length > 1 && <label className="paper-project-picker"><FolderKanban size={15} /><select aria-label={zh ? (locale === 'zh-TW' ? '選擇專案' : '选择项目') : 'Choose project'} value={selectedProjectId} onChange={event => { setSelectedMemberId(null); setSelectedProjectId(event.target.value); }}>
            {projects.map(project => <option key={project.id} value={project.id}>{projectDisplayName(project)}</option>)}
          </select></label>}
          <div className="paper-conversation-tabs" role="tablist" aria-label={zh ? (locale === 'zh-TW' ? '聊天與通訊錄' : '聊天与通讯录') : 'Chats and contacts'}>
            <button type="button" role="tab" aria-selected={tab === 'chats'} aria-controls={`${panelId}-paper-chats-panel`} id={`${panelId}-paper-chats-tab`} onClick={() => { setTab('chats'); setSelectedMemberId(null); }}><MessageCircle size={17} />{zh ? '聊天' : 'Chats'}</button>
            <button type="button" role="tab" aria-selected={tab === 'contacts'} aria-controls={`${panelId}-paper-contacts-panel`} id={`${panelId}-paper-contacts-tab`} onClick={() => setTab('contacts')}><Users size={17} />{zh ? (locale === 'zh-TW' ? '通訊錄' : '通讯录') : 'Contacts'}</button>
          </div>
          <button type="button" className="paper-create-group" onClick={tab === 'chats' ? onCreateSession : openGroupMemberPicker}><Plus size={20} />{tab === 'chats' ? (zh ? '建群' : 'New group') : (zh ? (locale === 'zh-TW' ? '新增成員' : '添加成员') : 'Add member')}</button>
          <label className="paper-conversation-search"><Search size={16} /><input aria-label={zh ? (locale === 'zh-TW' ? '搜尋對話或成員' : '搜索会话或成员') : 'Search conversations or members'} placeholder={zh ? (locale === 'zh-TW' ? '搜尋' : '搜索') : 'Search'} value={query} onChange={event => setQuery(event.target.value)} />{query && <button type="button" aria-label={zh ? (locale === 'zh-TW' ? '清除搜尋' : '清除搜索') : 'Clear search'} onClick={() => setQuery('')}><X size={14} /></button>}</label>
          <div className="paper-conversation-scroll" role="tabpanel" id={`${panelId}-${tab === 'chats' ? 'paper-chats-panel' : 'paper-contacts-panel'}`} aria-labelledby={`${panelId}-${tab === 'chats' ? 'paper-chats-tab' : 'paper-contacts-tab'}`}>
            {tab === 'chats' ? <>
              {sessionsAsync.error && <div className="paper-list-notice" role="alert">{zh ? (locale === 'zh-TW' ? '對話載入失敗' : '会话加载失败') : 'Could not load conversations'}<button type="button" onClick={() => void refreshSessions()}>{zh ? (locale === 'zh-TW' ? '重試' : '重试') : 'Retry'}</button></div>}
              {sessionsAsync.loading && <p className="paper-list-notice" role="status">{zh ? (locale === 'zh-TW' ? '正在載入對話…' : '正在加载会话…') : 'Loading conversations…'}</p>}
              {sessions.filter(session => session.title.toLocaleLowerCase().includes(query.toLocaleLowerCase())).map(session => {
                const active = session.id === activeSessionId;
                const pending = session.hasPendingApproval || session.hasPendingWorkflowInput || session.hasPendingWorkflowReview;
                const preview = active && latestMessage ? `${latestMessage.isUser ? (zh ? '你' : 'You') : latestMessage.sender.replace(/^@/, '')}: ${plainPreview(latestMessage.text)}` : session.hasRunningAgent || session.hasRunningWorkflow ? (zh ? (locale === 'zh-TW' ? '成員正在工作' : '成员正在工作') : 'Agents are working') : pending ? (zh ? (locale === 'zh-TW' ? '需要你處理' : '需要你处理') : 'Needs your attention') : (zh ? (locale === 'zh-TW' ? '開啟對話，繼續協作' : '打开会话，继续协作') : 'Open conversation');
                const menuOpen = sessionMenu?.session.id === session.id;
                return <div key={session.id} className="paper-conversation-item" data-menu-open={menuOpen || undefined}>
                <button type="button" className="paper-conversation-row" aria-current={active ? 'page' : undefined} onClick={() => onSessionSelect(session.id)} onContextMenu={event => openSessionMenu(session, event)}>
                  <span className={`paper-group-avatar ${active && visibleMembers.length ? 'paper-group-avatar-grid' : ''}`}>
                    {active && visibleMembers.length ? visibleMembers.slice(0, 3).map(member => <PaperMemberAvatar key={member.id} member={member} />) : <Users size={25} />}
                    {active && visibleMembers.length > 0 && <span className="paper-mini-self">{zh ? '我' : 'Me'}</span>}
                  </span>
                  <span className="paper-conversation-copy"><span className="paper-conversation-title">{session.title}</span><span className="paper-conversation-preview">{preview}</span></span>
                  {(session.hasUnreadAgentCompletion || pending) && <span className="paper-unread-dot" aria-label={zh ? (locale === 'zh-TW' ? '有待處理訊息' : '有待处理消息') : 'Unread activity'} />}
                </button>
                <button type="button" className="paper-conversation-more" aria-haspopup="menu" aria-expanded={menuOpen} aria-label={zh ? (locale === 'zh-TW' ? `「${session.title}」的更多操作` : `「${session.title}」的更多操作`) : `More actions for ${session.title}`} onClick={event => openSessionMenu(session, event, true)}><MoreHorizontal size={18} /></button>
                </div>;
              })}
              {!sessionsAsync.loading && !sessionsAsync.error && sessions.length === 0 && <p className="paper-list-notice">{zh ? (locale === 'zh-TW' ? '還沒有群聊，點選「建群」開始。' : '还没有群聊，点击「建群」开始。') : 'Create your first group to start.'}</p>}
            </> : <>
              <p className="paper-contact-caption">{zh ? (locale === 'zh-TW' ? '目前群聊成員' : '当前群聊成员') : 'Members of this group'}</p>
              {membersAsync.error && <p className="paper-list-notice" role="alert">{zh ? (locale === 'zh-TW' ? '成員載入失敗，請到工作台重試。' : '成员加载失败，请到工作台重试。') : 'Could not load members. Retry in the workspace.'}</p>}
              {membersAsync.loading && <p className="paper-list-notice" role="status">{zh ? (locale === 'zh-TW' ? '正在載入成員…' : '正在加载成员…') : 'Loading members…'}</p>}
              {visibleMembers.filter(member => member.name.toLocaleLowerCase().includes(query.toLocaleLowerCase())).map(member => <div key={member.id} className="paper-contact">
                <button type="button" className="paper-contact-heading" aria-expanded={selectedMember?.id === member.id} onClick={() => setSelectedMemberId(selectedMember?.id === member.id ? null : member.id)}>
                  <PaperMemberAvatar member={member} /><span><strong>{member.name.replace(/^@/, '')}</strong><small>{modelLabel(member)}</small>{(() => { const quota = quotas.find(item => item.runner === member.runner && item.model_name === member.modelName) ?? quotas.find(item => item.runner === member.runner && !item.model_name) ?? quotas.find(item => item.runner === member.runner); return quota ? <QuotaBars quota={quota} zh={zh} locale={locale} /> : null; })()}</span><span className="paper-contact-expand">{selectedMember?.id === member.id ? '−' : '+'}</span>
                </button>
                {selectedMember?.id === member.id && <div className="paper-contact-detail"><span className="paper-status" data-status={member.status}><i />{status(member)}</span><p>{member.roleDetail}</p><button type="button" onClick={() => setEditingMemberId(member.id)}>{zh ? (locale === 'zh-TW' ? `換模型（現在：${modelLabel(member)}）` : `换模型（现在：${modelLabel(member)}）`) : `Change model (now: ${modelLabel(member)})`}</button><ResetContextButton sessionId={activeSessionId} member={member} zh={zh} locale={locale} onDone={showToast} /><ResumeCliSessionButton sessionId={activeSessionId} member={member} zh={zh} locale={locale} onDone={showToast} /><MemberActivityHeatmap sessionAgentId={member.id} label={total => (zh ? (locale === 'zh-TW' ? `近半年執行 ${total} 次` : `近半年运行 ${total} 次`) : `${total} runs in the last 6 months`)} /><button type="button" onClick={() => { void copyPlainText(`@${member.name.replace(/^@/, '')} `).then(ok => showToast(ok ? (zh ? (locale === 'zh-TW' ? '已複製成員稱呼，貼上到聊天輸入框即可。' : '已复制成员称呼，粘贴到聊天输入框即可。') : 'Mention copied. Paste it into the composer.') : (zh ? (locale === 'zh-TW' ? '複製失敗，請在輸入框中輸入 @ 選擇成員。' : '复制失败，请在输入框中输入 @ 选择成员。') : 'Could not copy. Type @ in the composer.'))); }}>{zh ? (locale === 'zh-TW' ? '複製 @稱呼' : '复制 @称呼') : 'Copy @mention'}</button></div>}
              </div>)}
              {!membersAsync.loading && !membersAsync.error && !visibleMembers.length && <p className="paper-list-notice">{zh ? (locale === 'zh-TW' ? '群聊還沒有成員，新增後即可分派任務。' : '群聊还没有成员，添加后即可分派任务。') : 'Add a member to this group to assign tasks.'}</p>}
              {activeSessionId && <button type="button" className="paper-manage-members" onClick={() => onNavigate('brain')}>{zh ? (locale === 'zh-TW' ? '共享大腦' : '共享大脑') : 'Shared brain'}</button>}
              {activeSessionId && <button type="button" className="paper-manage-members" onClick={() => openAppPanel('schedules')}>{zh ? (locale === 'zh-TW' ? '定時任務' : '定时任务') : 'Schedules'}</button>}
              {activeSessionId && <button type="button" className="paper-manage-members" onClick={() => openAppPanel('activity')}>{zh ? (locale === 'zh-TW' ? '活動記錄' : '活动记录') : 'Activity log'}</button>}
            </>}
          </div>
        </>}
      </section>
    </div>
  );
}

/**
 * "Reset context": the member's next run starts a fresh CLI session instead
 * of resuming its long one, so it is faster and lighter. The chat stays; the
 * member reads it again from the session context. Asks for a second click.
 */
const sameDir = (a: string | null, b: string | null) =>
  !!a && !!b && a.replace(/\/+$/, '') === b.replace(/\/+$/, '');

/**
 * Continue a conversation started in a terminal: lists the member's CLI's
 * recent conversations (Claude Code or Codex) and points the member at the
 * one picked, so its next run resumes it.
 */
function ResumeCliSessionButton({ sessionId, member, zh, locale, onDone }: {
  sessionId: string | null;
  member: Member;
  zh: boolean;
  locale: string;
  onDone: (message: string, tone?: 'error') => void;
}) {
  const [list, setList] = useState<MemberCliSessions | null>(null);
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const tw = locale === 'zh-TW';
  if (!sessionId) return null;
  const running = member.status === 'run';
  const name = member.name.replace(/^@/, '');
  const say = (zhTw: string, zhCn: string, en: string) => (zh ? (tw ? zhTw : zhCn) : en);
  const load = async () => {
    setOpen(true);
    setList(null);
    try {
      setList(await sessionAgentsApi.cliSessions(sessionId, member.id));
    } catch (err) {
      setOpen(false);
      onDone(err instanceof Error ? err.message : String(err), 'error');
    }
  };
  const resume = async (id: string) => {
    setBusy(true);
    try {
      await sessionAgentsApi.resumeCliSession(sessionId, member.id, id);
      setOpen(false);
      onDone(say(`${name} 下一輪會接著這段終端機對話。`, `${name} 下一轮会接着这段终端对话。`, `${name}'s next run continues that terminal conversation.`));
    } catch (err) {
      onDone(err instanceof Error ? err.message : String(err), 'error');
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <button
        type="button"
        className="paper-resume-cli"
        disabled={running}
        title={running
          ? say('成員執行中，結束後才能接續', '成员运行中，结束后才能接续', 'The member is running; try after it finishes')
          : say('從 Claude Code 或 Codex 在終端機的對話接著做', '从 Claude Code 或 Codex 在终端的对话接着做', 'Pick up a Claude Code or Codex conversation from the terminal')}
        onClick={() => (open ? setOpen(false) : void load())}
      >
        {say('接續終端機對話', '接续终端对话', 'Continue a terminal conversation')}
      </button>
      {open && (
        <div className="paper-resume-cli-list" role="listbox" aria-label={say('終端機對話', '终端对话', 'Terminal conversations')}>
          {list === null ? (
            <p>{say('讀取中…', '读取中…', 'Loading…')}</p>
          ) : list.source === null ? (
            <p>{say('這位成員使用的 CLI 不支援接續。', '这位成员使用的 CLI 不支持接续。', "This member's CLI cannot continue conversations.")}</p>
          ) : list.sessions.length === 0 ? (
            <p>{say('找不到最近的對話。', '找不到最近的对话。', 'No recent conversations.')}</p>
          ) : (
            list.sessions.map(item => {
              const elsewhere = item.source === 'claude_code' && item.cwd !== null && !sameDir(item.cwd, list.workspace_path);
              return (
                <button
                  key={item.id}
                  type="button"
                  role="option"
                  aria-selected={false}
                  disabled={busy}
                  title={item.cwd ?? undefined}
                  onClick={() => void resume(item.id)}
                >
                  <span>{item.title}</span>
                  <small>
                    {new Date(item.updated_at).toLocaleString()}
                    {item.cwd ? ` · ${item.cwd}` : ''}
                    {elsewhere ? say('（不同目錄）', '（不同目录）', ' (other folder)') : ''}
                  </small>
                </button>
              );
            })
          )}
        </div>
      )}
    </>
  );
}

function ResetContextButton({ sessionId, member, zh, locale, onDone }: {
  sessionId: string | null;
  member: Member;
  zh: boolean;
  locale: string;
  onDone: (message: string, tone?: 'error') => void;
}) {
  const [armed, setArmed] = useState(false);
  const [busy, setBusy] = useState(false);
  const tw = locale === 'zh-TW';
  if (!sessionId) return null;
  const running = member.status === 'run';
  const name = member.name.replace(/^@/, '');
  const label = busy
    ? (zh ? '重置中…' : 'Resetting…')
    : armed
      ? (zh ? (tw ? '再按一次確認重置' : '再按一次确认重置') : 'Click again to reset')
      : (zh ? '重置上下文' : 'Reset context');
  const title = running
    ? (zh ? (tw ? '成員執行中，結束後才能重置' : '成员运行中，结束后才能重置') : 'The member is running; reset after it finishes')
    : (zh ? (tw ? '下一輪改用全新的 CLI 工作階段，回覆更快、用量更少；聊天紀錄保留，成員仍會讀到。' : '下一轮改用全新的 CLI 会话，回复更快、用量更少；聊天记录保留，成员仍会读到。') : 'The next run starts a fresh CLI session: faster and lighter. The chat is kept and the member still reads it.');
  return (
    <button
      type="button"
      className="paper-reset-context"
      disabled={busy || running}
      title={title}
      onMouseLeave={() => setArmed(false)}
      onClick={async () => {
        if (!armed) { setArmed(true); return; }
        setArmed(false);
        setBusy(true);
        try {
          await sessionAgentsApi.resetContext(sessionId, member.id);
          onDone(zh ? (tw ? `已重置 ${name} 的上下文，下一輪會重新開始。` : `已重置 ${name} 的上下文，下一轮会重新开始。`) : `Reset ${name}'s context; the next run starts fresh.`);
        } catch (err) {
          onDone(err instanceof Error ? err.message : String(err), 'error');
        } finally {
          setBusy(false);
        }
      }}
    >
      {label}
    </button>
  );
}
