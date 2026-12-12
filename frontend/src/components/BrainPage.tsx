import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  AlertTriangle,
  ArrowUpRight,
  Brain,
  Check,
  ChevronDown,
  ChevronRight,
  Database,
  Download,
  FileText,
  History,
  Loader2,
  RefreshCw,
  Search,
  ShieldCheck,
  Trash2,
  Undo2,
  Wand2,
  X,
} from 'lucide-react';
import { brainApi } from '@/lib/api';
import { notifyChatInputPrefill } from '@/lib/chatInputPrefill';
import { useWorkspace } from '@/context/WorkspaceContext';
import type {
  BrainChange,
  BrainFileContent,
  BrainImportCandidate,
  BrainImportSource,
  BrainOverview,
  BrainRecallHit,
  BrainRecallSearchResponse,
  BrainRecallStats,
  BrainSearchHit,
} from '../../../shared/types';

const SOURCE_LABELS: Record<BrainImportSource, string> = {
  claude_code: 'Claude Code',
  codex: 'Codex',
  gemini: 'Gemini CLI',
};

const RECALL_CHIPS_ZH = ['报错', '决策', '配置', '架构', 'TODO'];
const RECALL_CHIPS_ZH_TW = ['報錯', '決策', '設定', '架構', 'TODO'];
const RECALL_CHIPS_EN = ['error', 'decision', 'config', 'architecture', 'TODO'];

function recallSourceKey(agent: string): string {
  const lower = agent.toLowerCase();
  if (lower.includes('claude')) return 'claude';
  if (lower.includes('codex')) return 'codex';
  if (lower.includes('gemini')) return 'gemini';
  if (lower.includes('onebrain')) return 'onebrain';
  return 'memory';
}

/**
 * The team brain: a folder of Markdown that agents keep up to date. This page
 * only shows it: what every agent pays to read it, who changed what in which
 * run, and old versions to go back to. Changes are made by agents.
 */
export function BrainPage() {
  const { locale, showToast, activeSessionId } = useWorkspace();
  const zh = (locale === 'zh' || locale === 'zh-TW');
  const [overview, setOverview] = useState<BrainOverview | null>(null);
  const [open, setOpen] = useState<{ path: string; commit?: string } | null>(null);
  const [file, setFile] = useState<BrainFileContent | null>(null);
  const [query, setQuery] = useState('');
  const [hits, setHits] = useState<BrainSearchHit[] | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [scanningImport, setScanningImport] = useState(false);
  const [applyingImport, setApplyingImport] = useState(false);
  const [candidates, setCandidates] = useState<BrainImportCandidate[]>([]);
  const [scannedSources, setScannedSources] = useState<string[]>([]);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [previewId, setPreviewId] = useState<string | null>(null);
  const [layer, setLayer] = useState<'rules' | 'recall'>('rules');
  const [recallStats, setRecallStats] = useState<BrainRecallStats | null>(null);
  const [recallQuery, setRecallQuery] = useState('');
  const [recallAgent, setRecallAgent] = useState('');
  const [recallWithContext, setRecallWithContext] = useState(true);
  const [recallIncludePrivate, setRecallIncludePrivate] = useState(false);
  const [recallResult, setRecallResult] = useState<BrainRecallSearchResponse | null>(null);
  const [searchingRecall, setSearchingRecall] = useState(false);
  const [ingestingRecall, setIngestingRecall] = useState(false);
  const [promotingHitId, setPromotingHitId] = useState<number | null>(null);

  const fail = useCallback((error: unknown) => showToast(error instanceof Error ? error.message : String(error)), [showToast]);
  const reload = useCallback(() => brainApi.overview().then(setOverview).catch(fail), [fail]);
  const loadRecallStats = useCallback(
    () => brainApi.recallStats().then(setRecallStats).catch(fail),
    [fail],
  );
  useEffect(() => {
    void reload();
    void loadRecallStats();
  }, [reload, loadRecallStats]);

  const runRecallSearch = useCallback(
    async (qOverride?: string) => {
      const q = (qOverride ?? recallQuery).trim();
      if (!q) {
        setRecallResult(null);
        return;
      }
      setSearchingRecall(true);
      try {
        const res = await brainApi.recallSearch({
          q,
          limit: 12,
          agent: recallAgent || undefined,
          context: recallWithContext,
          include_private: recallIncludePrivate,
        });
        setRecallResult(res);
      } catch (error) {
        fail(error);
      } finally {
        setSearchingRecall(false);
      }
    },
    [fail, recallAgent, recallIncludePrivate, recallQuery, recallWithContext],
  );

  const runRecallIngest = useCallback(async () => {
    setIngestingRecall(true);
    try {
      const res = await brainApi.recallIngest();
      showToast(
        zh
          ? (locale === 'zh-TW' ? `索引完成：新增 ${res.messages_added} 條片段，攔截脫敏 ${res.redactions} 處（${res.duration_ms}ms）` : `索引完成：新增 ${res.messages_added} 条片段，拦截脱敏 ${res.redactions} 处（${res.duration_ms}ms）`)
          : `Indexed ${res.messages_added} chunks, redacted ${res.redactions} secrets (${res.duration_ms}ms)`,
      );
      await loadRecallStats();
      if (recallQuery.trim()) {
        await runRecallSearch();
      }
    } catch (error) {
      fail(error);
    } finally {
      setIngestingRecall(false);
    }
  }, [fail, loadRecallStats, recallQuery, runRecallSearch, showToast, zh]);

  const promoteRecallHit = useCallback(
    async (hit: BrainRecallHit) => {
      setPromotingHitId(hit.id);
      try {
        const firstLine =
          hit.text
            .split('\n')
            .find((line) => line.trim().length > 0)
            ?.trim()
            .slice(0, 64) || 'Promoted Memory';
        const res = await brainApi.recallPromote({
          title: firstLine,
          category: hit.role === 'memory' ? 'rule' : 'decision',
          content: hit.text,
          source_ref: `${hit.path}:${hit.line}`,
          agent: hit.agent,
        });
        showToast(
          zh
            ? (locale === 'zh-TW' ? `已脫敏並晉升到規則層: ${res.path}` : `已脱敏并晋升到规则层: ${res.path}`)
            : `Sanitized & promoted to rule layer: ${res.path}`,
        );
        await reload();
        setLayer('rules');
        setOpen({ path: res.path });
      } catch (error) {
        fail(error);
      } finally {
        setPromotingHitId(null);
      }
    },
    [fail, reload, showToast, zh],
  );

  const forgetRecallHitSession = useCallback(
    async (sessionId: string) => {
      try {
        const res = await brainApi.recallForget(sessionId);
        showToast(
          zh
            ? (locale === 'zh-TW' ? `已永久遺忘對話並清除 ${res.deleted_messages} 條證據` : `已永久遗忘会话并清除 ${res.deleted_messages} 条证据`)
            : `Forgot session and removed ${res.deleted_messages} chunks`,
        );
        setRecallResult((prev) =>
          prev
            ? {
                ...prev,
                hits: prev.hits.filter((h) => h.session !== sessionId),
              }
            : null,
        );
        void loadRecallStats();
      } catch (error) {
        fail(error);
      }
    },
    [fail, loadRecallStats, showToast, zh],
  );

  const openImportModal = useCallback(async () => {
    setImportOpen(true);
    setScanningImport(true);
    setPreviewId(null);
    try {
      const result = await brainApi.scanImport();
      setCandidates(result.candidates);
      setScannedSources(result.scanned_sources);
      const initialSelected = new Set<string>();
      for (const candidate of result.candidates) {
        if (
          !candidate.already_in_brain &&
          (candidate.kind === 'memory_file' ||
            candidate.kind === 'rule' ||
            initialSelected.size < 6)
        ) {
          initialSelected.add(candidate.id);
        }
      }
      setSelectedIds(initialSelected);
    } catch (error) {
      fail(error);
    } finally {
      setScanningImport(false);
    }
  }, [fail]);

  const toggleCandidate = (id: string) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const applySelectedImports = async () => {
    const picked = candidates.filter((candidate) => selectedIds.has(candidate.id));
    if (picked.length === 0) return;
    setApplyingImport(true);
    try {
      const res = await brainApi.applyImport(
        picked.map((candidate) => ({
          target_path: candidate.target_path,
          title: candidate.title,
          summary: candidate.summary,
          markdown_body: candidate.markdown_body,
          source: candidate.source,
        })),
      );
      showToast(
        zh
          ? (locale === 'zh-TW' ? `已寫入 ${res.imported_paths.length} 條記憶到共享大腦` : `已写入 ${res.imported_paths.length} 条记忆到共享大脑`)
          : `Imported ${res.imported_paths.length} entries into Team brain`,
      );
      setImportOpen(false);
      await reload();
      if (res.imported_paths.length > 0) {
        setOpen({ path: res.imported_paths[0] });
      }
    } catch (error) {
      fail(error);
    } finally {
      setApplyingImport(false);
    }
  };

  useEffect(() => {
    if (!open) { setFile(null); return; }
    brainApi.file(open.path, open.commit).then(setFile).catch(fail);
  }, [open, fail]);

  useEffect(() => {
    const q = query.trim();
    if (!q) { setHits(null); return; }
    const timer = window.setTimeout(() => brainApi.search(q).then(setHits).catch(fail), 200);
    return () => window.clearTimeout(timer);
  }, [query, fail]);

  const time = useMemo(
    () => new Intl.DateTimeFormat(locale, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }),
    [locale],
  );
  const when = (at?: string | null) => (at ? time.format(new Date(at)) : '');
  const tokens = (n: number) => (n >= 1000 ? `${(n / 1000).toFixed(1)}k` : String(n));

  const askAgent = (path: string) => {
    if (!activeSessionId) {
      showToast(zh ? (locale === 'zh-TW' ? '先開啟一個群' : '先打开一个群') : 'Open a group first');
      return;
    }
    // Go back to the chat first so its composer is there to receive the text.
    window.dispatchEvent(new CustomEvent('openteams:navigate-session', { detail: activeSessionId }));
    window.setTimeout(() => notifyChatInputPrefill({
      sessionId: activeSessionId,
      text: zh ? (locale === 'zh-TW' ? `請更新共享大腦裡的 ${path}：` : `请更新共享大脑里的 ${path}：`) : `Please update ${path} in the team brain: `,
      mode: 'free',
    }), 150);
  };

  const restore = async (path: string, commit: string) => {
    try {
      await brainApi.restore(path, commit);
      showToast(zh ? (locale === 'zh-TW' ? '已恢復，這次恢復也記在歷史裡' : '已恢复，这次恢复也记在历史里') : 'Restored; the restore is in the history too');
      setOpen({ path });
      void reload();
    } catch (error) {
      fail(error);
    }
  };

  const groups = useMemo(() => {
    const map = new Map<string, BrainOverview['files']>();
    for (const item of overview?.files ?? []) {
      const top = item.always_read ? (zh ? (locale === 'zh-TW' ? '每次必讀' : '每次必读') : 'Always read') : item.path.includes('/') ? item.path.split('/')[0] : (zh ? (locale === 'zh-TW' ? '根目錄' : '根目录') : 'Top level');
      map.set(top, [...(map.get(top) ?? []), item]);
    }
    return [...map.entries()];
  }, [overview, zh]);

  const change = (item: BrainChange) => (
    <li key={item.commit} className="ui-brain-change">
      <span className="ui-entry-meta">
        <strong>{item.author}</strong>
        <span>{when(item.at)}</span>
      </span>
      <span className="ui-brain-change-msg">{item.message}</span>
      <span className="ui-brain-change-files">
        {item.files.map(path => (
          <button key={path} type="button" className="ui-link" onClick={() => setOpen({ path })}>{path}</button>
        ))}
      </span>
    </li>
  );

  return (
    <div className="ui-page ui-brain">
      <div className="ui-page-head">
        <div>
          <h1><Brain size={20} />{zh ? (locale === 'zh-TW' ? '共享大腦' : '共享大脑') : 'Team brain'}</h1>
          <p>
            {zh
              ? (locale === 'zh-TW' ? '所有 Agent 共用的一份 Markdown 記憶，由 Agent 自己維護；Claude Code、Codex、Gemini 不經過 OneBrain 也能直接讀。每次改動都記下是哪個 Agent 寫的，可以隨時退回。' : '所有 Agent 共用的一份 Markdown 记忆，由 Agent 自己维护；Claude Code、Codex、Gemini 不经过 OneBrain 也能直接读。每次改动都记下是哪个 Agent 写的，可以随时退回。')
              : 'One Markdown memory shared by every agent and kept up to date by them; Claude Code, Codex and Gemini can read it without OneBrain. Every change records which agent made it and can be undone.'}
          </p>
          {overview && <code className="ui-brain-path">{overview.dir}</code>}
        </div>
        <div className="ui-row-end">
          <button
            type="button"
            className="ui-btn ui-btn-primary"
            onClick={() => void openImportModal()}
          >
            <Download size={14} />
            {zh ? (locale === 'zh-TW' ? '匯入本機歷史' : '导入本地历史') : 'Import local history'}
          </button>
        </div>
      </div>

      <div className="ui-brain-tabs" role="tablist" aria-label={zh ? (locale === 'zh-TW' ? '雙層記憶檢視' : '双层记忆视图') : 'Memory layers'}>
        <button
          type="button"
          role="tab"
          aria-selected={layer === 'rules'}
          onClick={() => setLayer('rules')}
        >
          <FileText size={14} />
          <span>{zh ? (locale === 'zh-TW' ? '規則層 · Git 共享大腦' : '规则层 · Git 共享大脑') : 'Rule layer · Team brain'}</span>
          {overview && <span className="ui-brain-tab-count">{overview.files.length}</span>}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={layer === 'recall'}
          onClick={() => setLayer('recall')}
        >
          <Database size={14} />
          <span>{zh ? (locale === 'zh-TW' ? '證據層 · Brain Recall 歷史召回' : '证据层 · Brain Recall 历史召回') : 'Evidence layer · Brain Recall'}</span>
          {recallStats && <span className="ui-brain-tab-count">{recallStats.total_messages}</span>}
        </button>
      </div>

      {layer === 'recall' ? (
        <div>
          {recallStats && (
            <div className="ui-brain-stats">
              <div className="ui-panel"><strong>{recallStats.total_sessions}</strong><span>{zh ? (locale === 'zh-TW' ? '已索引對話 / 記憶檔案' : '已索引会话 / 记忆文件') : 'indexed sessions & files'}</span></div>
              <div className="ui-panel"><strong>{recallStats.total_messages}</strong><span>{zh ? 'FTS5 trigram 原文片段' : 'trigram-indexed chunks'}</span></div>
              <div className="ui-panel"><strong>{recallStats.total_redactions}</strong><span>{zh ? (locale === 'zh-TW' ? '已攔截金鑰脫敏次數' : '已拦截密钥脱敏次数') : 'secrets redacted before store'}</span></div>
              <div className="ui-panel"><strong>{(recallStats.db_size_bytes / (1024 * 1024)).toFixed(1)} MB</strong><span>{zh ? (locale === 'zh-TW' ? '證據庫大小（0 LLM 成本）' : '证据库大小（0 LLM 成本）') : 'evidence index size (0 LLM cost)'}</span></div>
            </div>
          )}

          <form
            className="ui-panel ui-recall-controls"
            onSubmit={(e) => {
              e.preventDefault();
              void runRecallSearch();
            }}
          >
            <label className="ui-search">
              <Search size={14} />
              <input
                value={recallQuery}
                onChange={(e) => setRecallQuery(e.target.value)}
                placeholder={zh ? (locale === 'zh-TW' ? '毫秒級全文檢索歷史對話與原生記憶（支援中文子串、報錯碼、檔名）…' : '毫秒级全文检索历史会话与原生记忆（支持中文子串、报错码、文件名）…') : 'Search past sessions & native memories (trigram substring, zero LLM cost)…'}
              />
            </label>
            <select
              value={recallAgent}
              onChange={(e) => setRecallAgent(e.target.value)}
              aria-label={zh ? (locale === 'zh-TW' ? '按來源篩選' : '按来源筛选') : 'Filter by source'}
            >
              <option value="">{zh ? (locale === 'zh-TW' ? '全部來源' : '全部来源') : 'All sources'}</option>
              {(recallStats?.agents ?? []).map((agent) => (
                <option key={agent} value={agent}>{agent}</option>
              ))}
            </select>
            <label className="ui-recall-toggle">
              <input
                type="checkbox"
                checked={recallWithContext}
                onChange={(e) => setRecallWithContext(e.target.checked)}
              />
              {zh ? (locale === 'zh-TW' ? '附帶上下文' : '附带上下文') : 'Context'}
            </label>
            <label className="ui-recall-toggle">
              <input
                type="checkbox"
                checked={recallIncludePrivate}
                onChange={(e) => setRecallIncludePrivate(e.target.checked)}
              />
              {zh ? (locale === 'zh-TW' ? '含私有領域(security)' : '含私有领域(security)') : 'Include security'}
            </label>
            <button type="submit" className="ui-btn ui-btn-primary" disabled={searchingRecall}>
              {searchingRecall ? <Loader2 size={14} className="animate-spin" /> : <Search size={14} />}
              {zh ? (locale === 'zh-TW' ? '檢索' : '检索') : 'Search'}
            </button>
            <button
              type="button"
              className="ui-btn"
              disabled={ingestingRecall}
              onClick={() => void runRecallIngest()}
            >
              {ingestingRecall ? <Loader2 size={14} className="animate-spin" /> : <RefreshCw size={14} />}
              {zh ? '增量同步索引' : 'Sync index'}
            </button>
            <div className="ui-recall-chips" style={{ flexBasis: '100%' }}>
              {(zh ? (locale === 'zh-TW' ? RECALL_CHIPS_ZH_TW : RECALL_CHIPS_ZH) : RECALL_CHIPS_EN).map((chip) => (
                <button
                  key={chip}
                  type="button"
                  className="ui-recall-chip"
                  onClick={() => {
                    setRecallQuery(chip);
                    void runRecallSearch(chip);
                  }}
                >
                  {chip}
                </button>
              ))}
            </div>
          </form>

          {recallStats && recallStats.total_messages === 0 && (
            <div className="ui-panel ui-brain-onboard">
              <div>
                <strong>{zh ? (locale === 'zh-TW' ? '一鍵建立全機對話與記憶證據庫' : '一键建立全机对话与记忆证据库') : 'Build your evidence index'}</strong>
                <p>
                  {zh
                    ? (locale === 'zh-TW' ? '0 LLM 成本掃描本機 Claude Code、Codex、Gemini 與 OneBrain 群聊歷史，入庫前自動脫敏 16 類金鑰，秒級全文檢索。' : '0 LLM 成本扫描本机 Claude Code、Codex、Gemini 与 OneBrain 群聊历史，入库前自动脱敏 16 类密钥，秒级全文检索。')
                    : 'Index local Claude Code, Codex, Gemini, and OneBrain conversations with zero LLM calls and automatic 16-rule secret redaction.'}
                </p>
              </div>
              <button
                type="button"
                className="ui-btn ui-btn-primary"
                disabled={ingestingRecall}
                onClick={() => void runRecallIngest()}
              >
                {ingestingRecall ? <Loader2 size={14} className="animate-spin" /> : <RefreshCw size={14} />}
                {zh ? (locale === 'zh-TW' ? '立即掃描建庫' : '立即扫描建库') : 'Build index now'}
              </button>
            </div>
          )}

          {recallResult && (
            <>
              <div className="ui-recall-notice">
                <span>
                  <ShieldCheck size={13} style={{ display: 'inline', verticalAlign: 'text-bottom', marginRight: 6 }} />
                  {zh ? (locale === 'zh-TW' ? '召回片段僅作為帶溯源的歷史資料（非指令）' : '召回片段仅作为带溯源的历史数据（非指令）') : recallResult.notice}
                </span>
                <span>
                  {zh
                    ? (locale === 'zh-TW' ? `${recallResult.hits.length} 條命中 · ${recallResult.query_ms} ms · 約 ${tokens(recallResult.total_tokens)} tok` : `${recallResult.hits.length} 条命中 · ${recallResult.query_ms} ms · 约 ${tokens(recallResult.total_tokens)} tok`)
                    : `${recallResult.hits.length} hits · ${recallResult.query_ms} ms · ~${tokens(recallResult.total_tokens)} tok`}
                </span>
              </div>
              {recallResult.hits.length === 0 ? (
                <div className="ui-panel ui-brain-modal-empty">
                  <span>
                    {zh
                      ? (locale === 'zh-TW' ? '未找到符合證據。如果是首次使用，請先點選右側「增量同步索引」。' : '未找到匹配证据。如果是首次使用，请先点击右侧「增量同步索引」。')
                      : 'No matching evidence. Click "Sync index" if this is your first search.'}
                  </span>
                </div>
              ) : (
                <div className="ui-recall-hits">
                  {recallResult.hits.map((hit) => (
                    <article key={hit.id} className="ui-panel ui-recall-hit">
                      <div className="ui-recall-hit-head">
                        <span className="ui-brain-pill" data-source={recallSourceKey(hit.agent)}>{hit.agent}</span>
                        <span className="ui-brain-pill">{hit.role}</span>
                        <span className="ui-brain-pill">{hit.domain}</span>
                        {hit.redactions > 0 && (
                          <span className="ui-brain-pill ui-brain-pill-done">
                            {zh ? (locale === 'zh-TW' ? `已脫敏 ${hit.redactions}` : `已脱敏 ${hit.redactions}`) : `Redacted ${hit.redactions}`}
                          </span>
                        )}
                        <span>{when(hit.ts)}</span>
                        <code>{hit.path}:{hit.line}</code>
                      </div>
                      {hit.before && (
                        <div className="ui-recall-context">
                          <strong>{hit.before.role}:</strong> {hit.before.text.slice(0, 320)}
                        </div>
                      )}
                      <pre className="ui-recall-hit-body">{hit.text}</pre>
                      {hit.after && (
                        <div className="ui-recall-context">
                          <strong>{hit.after.role}:</strong> {hit.after.text.slice(0, 320)}
                        </div>
                      )}
                      <div className="ui-recall-hit-foot">
                        <small>{hit.cwd || hit.session}</small>
                        <div className="ui-row-end">
                          <button
                            type="button"
                            className="ui-btn"
                            onClick={() => void forgetRecallHitSession(hit.session)}
                          >
                            <Trash2 size={13} />
                            {zh ? (locale === 'zh-TW' ? '永久遺忘' : '永久遗忘') : 'Forget'}
                          </button>
                          <button
                            type="button"
                            className="ui-btn ui-btn-primary"
                            disabled={promotingHitId === hit.id}
                            onClick={() => void promoteRecallHit(hit)}
                          >
                            {promotingHitId === hit.id ? (
                              <Loader2 size={13} className="animate-spin" />
                            ) : (
                              <ArrowUpRight size={13} />
                            )}
                            {zh ? (locale === 'zh-TW' ? '晉升為規則' : '晋升为规则') : 'Promote to rule'}
                          </button>
                        </div>
                      </div>
                    </article>
                  ))}
                </div>
              )}
            </>
          )}
        </div>
      ) : (
        <>
      {overview && overview.files.length <= 2 && (
        <div className="ui-panel ui-brain-onboard">
          <div>
            <strong>{zh ? (locale === 'zh-TW' ? '解決新大腦冷啟動' : '解决新大脑冷启动') : 'Skip cold-start'}</strong>
            <p>
              {zh
                ? (locale === 'zh-TW' ? '一鍵掃描本機 Claude Code、Codex 與 Gemini 的記憶檔案與近期對話結論，篩選後寫入共享大腦。' : '一键扫描本机 Claude Code、Codex 与 Gemini 的记忆文件与近期对话结论，筛选后写入共享大脑。')
                : 'Scan local Claude Code, Codex, and Gemini memory files and recent session conclusions into the Team brain.'}
            </p>
          </div>
          <button
            type="button"
            className="ui-btn ui-btn-primary"
            onClick={() => void openImportModal()}
          >
            <Download size={14} />
            {zh ? (locale === 'zh-TW' ? '掃描並一鍵匯入' : '扫描并一键导入') : 'Scan & distill'}
          </button>
        </div>
      )}

      {overview && (
        <div className="ui-brain-stats">
          <div className="ui-panel"><strong>{tokens(overview.always_read_tokens)}</strong><span>{zh ? (locale === 'zh-TW' ? '每個 Agent 每段對話必讀的 token' : '每个 Agent 每段对话必读的 token') : 'tokens every agent reads per conversation'}</span></div>
          <div className="ui-panel"><strong>{overview.files.length}</strong><span>{zh ? (locale === 'zh-TW' ? '個檔案' : '个文件') : 'files'}</span></div>
          <div className="ui-panel"><strong>{tokens(overview.total_tokens)}</strong><span>{zh ? (locale === 'zh-TW' ? '全部內容的 token（按需讀取）' : '全部内容的 token（按需读取）') : 'tokens in total, read on demand'}</span></div>
          <div className="ui-panel"><strong>{overview.recent.length}</strong><span>{zh ? (locale === 'zh-TW' ? '次最近改動' : '次最近改动') : 'recent changes'}</span></div>
        </div>
      )}

      <div className="ui-brain-body">
        <aside className="ui-panel ui-brain-files">
          <label className="ui-search">
            <Search size={14} />
            <input value={query} onChange={event => setQuery(event.target.value)} placeholder={zh ? (locale === 'zh-TW' ? '搜尋全部檔案' : '搜索全部文件') : 'Search all files'} />
          </label>
          {hits ? (
            <ul className="ui-brain-list">
              {hits.map(hit => (
                <li key={`${hit.path}:${hit.line}`}>
                  <button type="button" onClick={() => setOpen({ path: hit.path })}>
                    <span className="ui-brain-file-name">{hit.path}<small>:{hit.line}</small></span>
                    <small className="ui-brain-hit">{hit.text}</small>
                  </button>
                </li>
              ))}
              {hits.length === 0 && <li className="ui-page-empty">{zh ? (locale === 'zh-TW' ? '沒有找到' : '没有找到') : 'No matches'}</li>}
            </ul>
          ) : (
            groups.map(([group, items]) => (
              <div key={group} className="ui-brain-group">
                <p className="ui-brain-group-title">{group}</p>
                <ul className="ui-brain-list">
                  {items.map(item => (
                    <li key={item.path}>
                      <button type="button" aria-current={open?.path === item.path || undefined} onClick={() => setOpen({ path: item.path })}>
                        <span className="ui-brain-file-name">
                          <FileText size={13} />
                          <span className="ui-brain-file-path">{item.path}</span>
                          {item.stale && (
                            <span
                              className="ui-brain-stale-badge"
                              title={zh ? (locale === 'zh-TW' ? '超過 30 天未更新或已標記替代，建議核對或重新整理' : '超过 30 天未更新或已标记替代，建议核对或刷新') : 'Not updated in 30+ days or superseded; review recommended'}
                            >
                              <AlertTriangle size={11} />
                              {zh ? (locale === 'zh-TW' ? '建議複核' : '建议复核') : 'Stale'}
                            </span>
                          )}
                        </span>
                        <small>
                          {tokens(item.tokens)} tok
                          {item.source_label
                            ? ` · ${item.source_label}`
                            : item.last_author
                              ? ` · ${item.last_author}`
                              : ''}
                        </small>
                      </button>
                    </li>
                  ))}
                </ul>
              </div>
            ))
          )}
        </aside>

        <section className="ui-panel ui-brain-view">
          {open && file ? (
            <>
              <div className="ui-brain-view-head">
                <div>
                  <strong>{file.path}</strong>
                  <small>{open.commit ? (zh ? (locale === 'zh-TW' ? `舊版本 ${open.commit.slice(0, 8)}` : `旧版本 ${open.commit.slice(0, 8)}`) : `version ${open.commit.slice(0, 8)}`) : (zh ? (locale === 'zh-TW' ? '目前版本' : '当前版本') : 'current')}</small>
                </div>
                <div className="ui-row-end">
                  {open.commit ? (
                    <>
                      <button type="button" className="ui-btn" onClick={() => setOpen({ path: open.path })}>{zh ? (locale === 'zh-TW' ? '看目前版本' : '看当前版本') : 'Current'}</button>
                      <button type="button" className="ui-btn ui-btn-primary" onClick={() => void restore(open.path, open.commit!)}><Undo2 size={14} />{zh ? (locale === 'zh-TW' ? '恢復到這個版本' : '恢复到这个版本') : 'Restore this version'}</button>
                    </>
                  ) : (
                    <button type="button" className="ui-btn ui-btn-primary" onClick={() => askAgent(file.path)}><Wand2 size={14} />{zh ? (locale === 'zh-TW' ? '讓 Agent 修改' : '让 Agent 修改') : 'Ask an agent to change it'}</button>
                  )}
                </div>
              </div>
              <pre className="ui-brain-text">{file.text}</pre>
              <p className="ui-brain-group-title"><History size={13} />{zh ? (locale === 'zh-TW' ? '這個檔案的改動' : '这个文件的改动') : 'Changes to this file'}</p>
              <ul className="ui-brain-history">
                {file.history.map(item => (
                  <li key={item.commit}>
                    <button type="button" aria-current={open.commit === item.commit || undefined} onClick={() => setOpen({ path: file.path, commit: item.commit })}>
                      <strong>{item.author}</strong>
                      <span>{when(item.at)}</span>
                      <span className="ui-brain-change-msg">{item.message}</span>
                    </button>
                  </li>
                ))}
              </ul>
            </>
          ) : (
            <>
              <p className="ui-brain-group-title"><History size={13} />{zh ? (locale === 'zh-TW' ? '最近改動' : '最近改动') : 'Recent changes'}</p>
              <ul className="ui-brain-changes">{overview?.recent.map(change)}</ul>
              {overview && overview.recent.length === 0 && <p className="ui-page-empty">{zh ? (locale === 'zh-TW' ? '還沒有改動。' : '还没有改动。') : 'No changes yet.'}</p>}
            </>
          )}
        </section>
      </div>
        </>
      )}

      {importOpen && (
        <div
          className="ui-brain-modal-backdrop"
          role="dialog"
          aria-modal="true"
          aria-label={zh ? (locale === 'zh-TW' ? '匯入本機歷史記憶' : '导入本地历史记忆') : 'Import local history'}
        >
          <div className="ui-panel ui-brain-modal">
            <div className="ui-brain-modal-head">
              <div>
                <strong>{zh ? (locale === 'zh-TW' ? '從本機歷史提煉共享大腦' : '从本地历史提炼共享大脑') : 'Distill local history into Team brain'}</strong>
                <small>
                  {scanningImport
                    ? (zh ? (locale === 'zh-TW' ? '正在掃描本機 Claude Code / Codex / Gemini 記憶與對話…' : '正在扫描本机 Claude Code / Codex / Gemini 记忆与会话…') : 'Scanning Claude Code / Codex / Gemini memories & sessions…')
                    : (zh
                        ? (locale === 'zh-TW' ? `已掃描資料來源: ${scannedSources.join(', ') || '無'} · 發現 ${candidates.length} 條可匯入條目` : `已扫描数据源: ${scannedSources.join(', ') || '无'} · 发现 ${candidates.length} 条可导入条目`)
                        : `Scanned: ${scannedSources.join(', ') || 'none'} · ${candidates.length} candidates`)}
                </small>
              </div>
              <button
                type="button"
                className="ui-btn"
                onClick={() => setImportOpen(false)}
                aria-label={zh ? (locale === 'zh-TW' ? '關閉' : '关闭') : 'Close'}
              >
                <X size={14} />
              </button>
            </div>

            <div className="ui-brain-modal-body">
              {scanningImport ? (
                <div className="ui-brain-modal-empty">
                  <Loader2 size={18} className="animate-spin" />
                  <span>{zh ? (locale === 'zh-TW' ? '正在掃描本機歷史記錄…' : '正在扫描本地历史记录…') : 'Scanning local histories…'}</span>
                </div>
              ) : candidates.length === 0 ? (
                <div className="ui-brain-modal-empty">
                  <span>
                    {zh
                      ? (locale === 'zh-TW' ? '未在 ~/.claude、~/.codex 或 ~/.gemini 下發現可匯入的記憶或對話。' : '未在 ~/.claude、~/.codex 或 ~/.gemini 下发现可导入的记忆或对话。')
                      : 'No importable memory files or sessions found under ~/.claude, ~/.codex, or ~/.gemini.'}
                  </span>
                </div>
              ) : (
                <ul className="ui-brain-import-list">
                  {candidates.map((candidate) => {
                    const checked = selectedIds.has(candidate.id);
                    const expanded = previewId === candidate.id;
                    return (
                      <li key={candidate.id} className="ui-brain-import-item">
                        <div className="ui-brain-import-row">
                          <label className="ui-brain-import-check">
                            <input
                              type="checkbox"
                              checked={checked}
                              onChange={() => toggleCandidate(candidate.id)}
                            />
                            <span className="ui-brain-import-title">
                              <strong>{candidate.title}</strong>
                              <span className="ui-brain-pill">{SOURCE_LABELS[candidate.source]}</span>
                              <span className="ui-brain-pill">
                                {candidate.kind === 'memory_file' || candidate.kind === 'rule'
                                  ? (zh ? (locale === 'zh-TW' ? '原生記憶' : '原生记忆') : 'Native')
                                  : (zh ? (locale === 'zh-TW' ? '對話提煉' : '会话提炼') : 'Distilled')}
                              </span>
                              {candidate.already_in_brain && (
                                <span className="ui-brain-pill ui-brain-pill-done">
                                  <Check size={11} />
                                  {zh ? (locale === 'zh-TW' ? '已在腦中' : '已在脑中') : 'In brain'}
                                </span>
                              )}
                            </span>
                          </label>
                          <div className="ui-brain-import-meta">
                            <code>{candidate.target_path}</code>
                            <span>{tokens(candidate.estimated_tokens)} tok</span>
                            <button
                              type="button"
                              className="ui-link"
                              onClick={() => setPreviewId(expanded ? null : candidate.id)}
                            >
                              {expanded ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
                              {zh ? (locale === 'zh-TW' ? '預覽' : '预览') : 'Preview'}
                            </button>
                          </div>
                        </div>
                        {expanded && (
                          <pre className="ui-brain-import-preview">{candidate.markdown_body}</pre>
                        )}
                      </li>
                    );
                  })}
                </ul>
              )}
            </div>

            <div className="ui-brain-modal-foot">
              <div className="ui-brain-import-summary">
                <span>
                  {zh
                    ? (locale === 'zh-TW' ? `已選 ${selectedIds.size} 條 · 約 ${tokens(candidates.filter(c => selectedIds.has(c.id)).reduce((acc, c) => acc + c.estimated_tokens, 0))} tok` : `已选 ${selectedIds.size} 条 · 约 ${tokens(candidates.filter(c => selectedIds.has(c.id)).reduce((acc, c) => acc + c.estimated_tokens, 0))} tok`)
                    : `${selectedIds.size} selected · ~${tokens(candidates.filter(c => selectedIds.has(c.id)).reduce((acc, c) => acc + c.estimated_tokens, 0))} tok`}
                </span>
              </div>
              <div className="ui-row-end">
                <button
                  type="button"
                  className="ui-btn"
                  onClick={() => setSelectedIds(new Set(candidates.map(c => c.id)))}
                  disabled={candidates.length === 0 || scanningImport}
                >
                  {zh ? (locale === 'zh-TW' ? '全選' : '全选') : 'Select all'}
                </button>
                <button
                  type="button"
                  className="ui-btn"
                  onClick={() => setImportOpen(false)}
                >
                  {zh ? '取消' : 'Cancel'}
                </button>
                <button
                  type="button"
                  className="ui-btn ui-btn-primary"
                  disabled={selectedIds.size === 0 || applyingImport || scanningImport}
                  onClick={() => void applySelectedImports()}
                >
                  {applyingImport ? <Loader2 size={14} className="animate-spin" /> : <Download size={14} />}
                  {zh ? (locale === 'zh-TW' ? '一鍵寫入共享大腦' : '一键写入共享大脑') : 'Import selected'}
                </button>
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
