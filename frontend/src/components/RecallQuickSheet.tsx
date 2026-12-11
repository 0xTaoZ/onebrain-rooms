import { useCallback, useEffect, useState } from 'react';
import { ArrowUpRight, Database, Loader2, Quote, RefreshCw, Search, ShieldCheck, X } from 'lucide-react';
import { brainApi } from '@/lib/api';
import { notifyChatInputPrefill } from '@/lib/chatInputPrefill';
import { useWorkspace } from '@/context/WorkspaceContext';
import type { BrainRecallHit, BrainRecallSearchResponse, BrainRecallStats } from '../../../shared/types';

const QUICK_CHIPS_ZH = ['报错', '决策', '配置', '架构', 'TODO'];
const QUICK_CHIPS_ZH_TW = ['報錯', '決策', '設定', '架構', 'TODO'];
const QUICK_CHIPS_EN = ['error', 'decision', 'config', 'architecture', 'TODO'];

function sourceColorKey(agent: string): string {
  const lower = agent.toLowerCase();
  if (lower.includes('claude')) return 'claude';
  if (lower.includes('codex')) return 'codex';
  if (lower.includes('gemini')) return 'gemini';
  if (lower.includes('onebrain')) return 'onebrain';
  return 'memory';
}

export function RecallQuickSheet({
  sessionId,
  onClose,
  onOpenFullBrain,
}: {
  sessionId: string;
  onClose: () => void;
  onOpenFullBrain: () => void;
}) {
  const { locale, showToast } = useWorkspace();
  const zh = (locale === 'zh' || locale === 'zh-TW');
  const [stats, setStats] = useState<BrainRecallStats | null>(null);
  const [query, setQuery] = useState('');
  const [agentFilter, setAgentFilter] = useState('');
  const [withContext, setWithContext] = useState(true);
  const [includePrivate, setIncludePrivate] = useState(false);
  const [result, setResult] = useState<BrainRecallSearchResponse | null>(null);
  const [searching, setSearching] = useState(false);
  const [ingesting, setIngesting] = useState(false);
  const [promotingId, setPromotingId] = useState<number | null>(null);

  const loadStats = useCallback(() => {
    void brainApi.recallStats().then(setStats).catch(err => {
      showToast(err instanceof Error ? err.message : String(err), 'error');
    });
  }, [showToast]);

  useEffect(() => {
    loadStats();
  }, [loadStats]);

  const runSearch = useCallback(async (qOverride?: string) => {
    const q = (qOverride ?? query).trim();
    if (!q) {
      setResult(null);
      return;
    }
    setSearching(true);
    try {
      const res = await brainApi.recallSearch({
        q,
        limit: 8,
        agent: agentFilter || undefined,
        context: withContext,
        include_private: includePrivate,
      });
      setResult(res);
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error');
    } finally {
      setSearching(false);
    }
  }, [agentFilter, includePrivate, query, showToast, withContext]);

  const runIngest = async () => {
    setIngesting(true);
    try {
      const res = await brainApi.recallIngest();
      showToast(
        zh
          ? (locale === 'zh-TW' ? `同步完成：新增 ${res.messages_added} 條片段，已脫敏 ${res.redactions} 處（${res.duration_ms}ms）` : `同步完成：新增 ${res.messages_added} 条片段，已脱敏 ${res.redactions} 处（${res.duration_ms}ms）`)
          : `Indexed ${res.messages_added} chunks, redacted ${res.redactions} secrets (${res.duration_ms}ms)`,
      );
      loadStats();
      if (query.trim()) {
        await runSearch();
      }
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error');
    } finally {
      setIngesting(false);
    }
  };

  const citeInChat = (hit: BrainRecallHit) => {
    const snippet = hit.text.trim().slice(0, 600);
    const cited = `> [Brain Recall \`${hit.path}:${hit.line}\` (${hit.agent})]\n> ${snippet.replace(/\n/g, '\n> ')}\n\n`;
    notifyChatInputPrefill({ sessionId, text: cited, mode: 'free' });
    onClose();
  };

  const promoteHit = async (hit: BrainRecallHit) => {
    setPromotingId(hit.id);
    try {
      const title =
        hit.text.split('\n').find(line => line.trim().length > 0)?.trim().slice(0, 64)
        || 'Promoted Recall Note';
      const res = await brainApi.recallPromote({
        title,
        category: hit.role === 'memory' ? 'rule' : 'decision',
        content: hit.text,
        source_ref: `${hit.path}:${hit.line}`,
        agent: hit.agent,
      });
      showToast(zh ? (locale === 'zh-TW' ? `已脫敏晉升到規則層：${res.path}` : `已脱敏晋升到规则层：${res.path}`) : `Promoted to rule layer: ${res.path}`);
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), 'error');
    } finally {
      setPromotingId(null);
    }
  };

  const chips = zh ? (locale === 'zh-TW' ? QUICK_CHIPS_ZH_TW : QUICK_CHIPS_ZH) : QUICK_CHIPS_EN;

  return (
    <div
      className="ui-sheet-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label={zh ? (locale === 'zh-TW' ? '歷史證據快速召回' : '历史证据快速召回') : 'Quick Brain Recall'}
      onClick={onClose}
    >
      <div className="ui-sheet ui-sheet-wide" onClick={e => e.stopPropagation()}>
        <div className="ui-sheet-head">
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <Database size={18} />
            <strong>{zh ? (locale === 'zh-TW' ? 'Brain Recall · 歷史證據快速召回' : 'Brain Recall · 历史证据快速召回') : 'Brain Recall · Evidence Search'}</strong>
          </div>
          <button type="button" className="ui-sheet-close" onClick={onClose} aria-label={zh ? (locale === 'zh-TW' ? '關閉' : '关闭') : 'Close'}>
            <X size={18} />
          </button>
        </div>

        <p className="ui-sheet-hint">
          {stats
            ? (zh
                ? (locale === 'zh-TW' ? `已收錄 ${stats.total_sessions} 個對話/記憶 · ${stats.total_messages} 條片段 · 已攔截金鑰 ${stats.total_redactions} 處（0 LLM 成本）` : `已收录 ${stats.total_sessions} 个会话/记忆 · ${stats.total_messages} 条片段 · 已拦截密钥 ${stats.total_redactions} 处（0 LLM 成本）`)
                : `${stats.total_sessions} sessions/files · ${stats.total_messages} chunks · ${stats.total_redactions} secrets redacted`)
            : (zh ? (locale === 'zh-TW' ? '毫秒級全文檢索過往對話與原生記憶，一鍵引用進目前群聊。' : '毫秒级全文检索过往对话与原生记忆，一键引用进当前群聊。') : 'Sub-millisecond search over past sessions and native memories.')}
        </p>

        <form
          className="ui-recall-controls"
          style={{ padding: 0, marginBottom: 8 }}
          onSubmit={e => {
            e.preventDefault();
            void runSearch();
          }}
        >
          <label className="ui-search">
            <Search size={14} />
            <input
              autoFocus
              value={query}
              onChange={e => setQuery(e.target.value)}
              placeholder={zh ? (locale === 'zh-TW' ? '搜報錯、決策、連接埠號、中文關鍵詞…' : '搜报错、决策、端口号、中文关键词…') : 'Search errors, decisions, paths…'}
            />
          </label>
          <select value={agentFilter} onChange={e => setAgentFilter(e.target.value)} aria-label={zh ? (locale === 'zh-TW' ? '來源' : '来源') : 'Source'}>
            <option value="">{zh ? (locale === 'zh-TW' ? '全部來源' : '全部来源') : 'All sources'}</option>
            {(stats?.agents ?? []).map(agent => (
              <option key={agent} value={agent}>{agent}</option>
            ))}
          </select>
          <button type="submit" className="ui-btn ui-btn-primary" disabled={searching}>
            {searching ? <Loader2 size={14} className="animate-spin" /> : <Search size={14} />}
            {zh ? (locale === 'zh-TW' ? '檢索' : '检索') : 'Search'}
          </button>
          <button type="button" className="ui-btn" disabled={ingesting} onClick={() => void runIngest()}>
            {ingesting ? <Loader2 size={14} className="animate-spin" /> : <RefreshCw size={14} />}
            {zh ? '同步' : 'Sync'}
          </button>
        </form>

        <div className="ui-recall-chips">
          {chips.map(chip => (
            <button
              key={chip}
              type="button"
              className="ui-recall-chip"
              onClick={() => {
                setQuery(chip);
                void runSearch(chip);
              }}
            >
              {chip}
            </button>
          ))}
          <label className="ui-recall-toggle" style={{ marginLeft: 'auto' }}>
            <input type="checkbox" checked={withContext} onChange={e => setWithContext(e.target.checked)} />
            {zh ? '上下文' : 'Context'}
          </label>
          <label className="ui-recall-toggle">
            <input type="checkbox" checked={includePrivate} onChange={e => setIncludePrivate(e.target.checked)} />
            {zh ? '含 security' : 'Security'}
          </label>
        </div>

        {stats && stats.total_messages === 0 && (
          <div className="ui-panel ui-brain-onboard" style={{ marginTop: 12 }}>
            <div>
              <strong>{zh ? (locale === 'zh-TW' ? '證據庫尚未建立索引' : '证据库尚未建立索引') : 'Evidence index is empty'}</strong>
              <p>{zh ? (locale === 'zh-TW' ? '點選右側按鈕即可 5 秒內掃描本機 Claude Code / Codex / Gemini 與群聊歷史（自動脫敏）。' : '点击右侧按钮即可 5 秒内扫描本机 Claude Code / Codex / Gemini 与群聊历史（自动脱敏）。') : 'Index local CLI sessions and chats in seconds with automatic secret redaction.'}</p>
            </div>
            <button type="button" className="ui-btn ui-btn-primary" disabled={ingesting} onClick={() => void runIngest()}>
              {ingesting ? <Loader2 size={14} className="animate-spin" /> : <RefreshCw size={14} />}
              {zh ? '立即建索引' : 'Index now'}
            </button>
          </div>
        )}

        {result && (
          <div style={{ marginTop: 12 }}>
            <div className="ui-recall-notice">
              <span>
                <ShieldCheck size={13} style={{ display: 'inline', verticalAlign: 'text-bottom', marginRight: 6 }} />
                {zh ? (locale === 'zh-TW' ? '歷史證據僅供參考（非指令）' : '历史证据仅供参考（非指令）') : 'Quoted history only'}
              </span>
              <span>
                {result.hits.length} {zh ? (locale === 'zh-TW' ? '條' : '条') : 'hits'} · {result.query_ms} ms
              </span>
            </div>
            {result.hits.length === 0 ? (
              <p className="ui-page-empty">{zh ? (locale === 'zh-TW' ? '未找到符合片段。' : '未找到匹配片段。') : 'No matching chunks.'}</p>
            ) : (
              <div className="ui-recall-hits" style={{ maxHeight: '42vh', overflowY: 'auto' }}>
                {result.hits.map(hit => (
                  <article key={hit.id} className="ui-panel ui-recall-hit" style={{ padding: '10px 12px' }}>
                    <div className="ui-recall-hit-head">
                      <span className="ui-brain-pill" data-source={sourceColorKey(hit.agent)}>{hit.agent}</span>
                      <span className="ui-brain-pill">{hit.domain}</span>
                      <code>{hit.path}:{hit.line}</code>
                    </div>
                    {hit.before && (
                      <div className="ui-recall-context">
                        <strong>{hit.before.role}:</strong> {hit.before.text.slice(0, 200)}
                      </div>
                    )}
                    <pre className="ui-recall-hit-body" style={{ maxHeight: 160 }}>{hit.text}</pre>
                    <div className="ui-recall-hit-foot">
                      <div className="ui-row-end">
                        <button type="button" className="ui-btn ui-btn-primary" onClick={() => citeInChat(hit)}>
                          <Quote size={13} />
                          {zh ? (locale === 'zh-TW' ? '引用到輸入框' : '引用到输入框') : 'Cite in chat'}
                        </button>
                        <button
                          type="button"
                          className="ui-btn"
                          disabled={promotingId === hit.id}
                          onClick={() => void promoteHit(hit)}
                        >
                          {promotingId === hit.id ? <Loader2 size={13} className="animate-spin" /> : <ArrowUpRight size={13} />}
                          {zh ? (locale === 'zh-TW' ? '晉升規則' : '晋升规则') : 'Promote'}
                        </button>
                      </div>
                    </div>
                  </article>
                ))}
              </div>
            )}
          </div>
        )}

        <div className="ui-sheet-actions" style={{ marginTop: 14, justifyContent: 'space-between' }}>
          <button
            type="button"
            className="ui-link"
            onClick={() => {
              onClose();
              onOpenFullBrain();
            }}
          >
            {zh ? (locale === 'zh-TW' ? '開啟完整雙層共享大腦 →' : '打开完整双层共享大脑 →') : 'Open full Dual-Layer Brain →'}
          </button>
          <button type="button" className="ui-btn" onClick={onClose}>
            {zh ? (locale === 'zh-TW' ? '關閉' : '关闭') : 'Close'}
          </button>
        </div>
      </div>
    </div>
  );
}
