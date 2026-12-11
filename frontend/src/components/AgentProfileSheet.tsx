import { useCallback, useEffect, useMemo, useState } from 'react';
import { ArrowDown, ArrowUp, Plus, Trash2, X } from 'lucide-react';
import { useWorkspace } from '@/context/WorkspaceContext';
import { agentRuntimeApi, chatAgentsApi, chatSessionsApi, projectApi, sessionAgentsApi } from '@/lib/api';
import type { AgentRuntimeStatus, BackendChatAgent, BackendChatSessionAgent } from '@/types';
import type {
  BaseCodingAgent,
  FailoverMode,
  FailoverTarget,
  MemberFailoverConfig,
  ModelCatalog,
  ModelPreset,
  ProjectMemberWithRuntime,
} from '../../../shared/types';

type Profile = {
  agent: BackendChatAgent;
  member: BackendChatSessionAgent;
  projectMember?: ProjectMemberWithRuntime;
};

const EFFORT_LABELS: Record<string, { zh: string; zhTW?: string; en: string }> = {
  low: { zh: '低', en: 'Low' },
  medium: { zh: '中', en: 'Medium' },
  high: { zh: '高', en: 'High' },
  xhigh: { zh: '很高', en: 'Extra high' },
  max: { zh: '最高', en: 'Max' },
  ultra: { zh: '极限', zhTW: '極限', en: 'Ultra' },
};

const MAX_FAILOVER_CHAIN = 5;

function normalizeFailoverConfig(
  config: MemberFailoverConfig | null | undefined,
): MemberFailoverConfig | null {
  if (!config) return null;
  return {
    mode: config.mode,
    preempt_threshold_percent: Math.min(99, Math.max(50, Math.round(config.preempt_threshold_percent || 90))),
    chain: config.chain.slice(0, MAX_FAILOVER_CHAIN).map(item => ({
      runner_type: item.runner_type,
      model_name: item.model_name?.trim() || null,
      thinking_effort: item.thinking_effort?.trim() || null,
    })),
  };
}

export function AgentProfileSheet({ memberId, onClose }: { memberId: string; onClose: () => void }) {
  const { activeSessionId, locale, refreshMembers } = useWorkspace();
  const zh = (locale === 'zh' || locale === 'zh-TW');
  const [profile, setProfile] = useState<Profile>();
  const [primaryRunner, setPrimaryRunner] = useState<string>('');
  const [runtimes, setRuntimes] = useState<AgentRuntimeStatus[]>([]);
  const [catalogsByRunner, setCatalogsByRunner] = useState<Record<string, ModelCatalog>>({});
  const [model, setModel] = useState('');
  const [effort, setEffort] = useState('');
  const [role, setRole] = useState('');
  const [failoverMode, setFailoverMode] = useState<FailoverMode>('on_limit');
  const [preemptThreshold, setPreemptThreshold] = useState<number>(90);
  const [failoverChain, setFailoverChain] = useState<FailoverTarget[]>([]);
  const [hadInitialFailover, setHadInitialFailover] = useState(false);
  const [error, setError] = useState('');
  const [saving, setSaving] = useState(false);

  const loadCatalogForRunner = useCallback((runner: string) => {
    if (!runner) return;
    setCatalogsByRunner(prev => {
      if (prev[runner]) return prev;
      void agentRuntimeApi.modelCatalog(runner).then(result => {
        setCatalogsByRunner(curr => ({ ...curr, [runner]: result }));
      }).catch(() => undefined);
      return prev;
    });
  }, []);

  useEffect(() => {
    let active = true;
    void (async () => {
      try {
        const [session, members, runtimeList] = await Promise.all([
          chatSessionsApi.get(activeSessionId),
          sessionAgentsApi.list(activeSessionId),
          agentRuntimeApi.list().catch(() => null),
        ]);
        const member = members.find(item => item.id === memberId);
        if (!member) throw new Error(zh ? (locale === 'zh-TW' ? '找不到群成員' : '找不到群成员') : 'Group member not found');
        const [agent, projectMembers] = await Promise.all([
          chatAgentsApi.get(member.agent_id),
          session.project_id ? projectApi.listMembers(session.project_id) : [],
        ]);
        const projectMember = projectMembers.find(item => item.id === member.project_member_id)
          ?? projectMembers.find(item => item.agent_id === agent.id);
        if (!active) return;
        setProfile({ agent, member, projectMember });
        if (runtimeList) setRuntimes(runtimeList.runners);
        setRole(agent.system_prompt);
        const config = projectMember?.execution_config ?? member.execution_config;
        setModel(config?.model_name ?? (projectMember ? '' : agent.model_name ?? ''));
        setEffort(config?.thinking_effort ?? '');
        const existingFailover = normalizeFailoverConfig(config?.failover);
        setHadInitialFailover(Boolean(existingFailover));
        setFailoverMode(existingFailover?.mode ?? 'on_limit');
        setPreemptThreshold(existingFailover?.preempt_threshold_percent ?? 90);
        setFailoverChain(existingFailover?.chain ?? []);

        const runner = projectMember?.execution_config.runner_type ?? member.execution_config?.runner_type ?? agent.runner_type;
        setPrimaryRunner(runner);
        loadCatalogForRunner(runner);
        for (const step of existingFailover?.chain ?? []) {
          loadCatalogForRunner(step.runner_type);
        }
      } catch (err) {
        if (active) setError(err instanceof Error ? err.message : String(err));
      }
    })();
    return () => { active = false; };
  }, [activeSessionId, loadCatalogForRunner, memberId, zh]);

  const catalog = catalogsByRunner[primaryRunner] ?? null;
  const models = catalog?.models ?? [];
  const selected = models.find(item => item.id === model);
  // With "CLI default" selected, offer every level any listed model accepts,
  // falling back to runner-level supported_efforts when no models were discovered yet.
  const efforts = useMemo(() => {
    if (selected) return selected.efforts;
    const fromModels = [...new Set(models.flatMap(item => item.efforts))];
    return fromModels.length > 0 ? fromModels : (catalog?.supported_efforts ?? []);
  }, [catalog, models, selected]);
  const effortLabel = (value: string) => {
    const label = EFFORT_LABELS[value];
    const zhLabel = locale === 'zh-TW' ? (label?.zhTW ?? label?.zh) : label?.zh;
    const text = label ? (zh ? `${zhLabel}（${value}）` : label.en) : value;
    return selected?.default_effort === value ? (locale === 'zh-TW' ? `${text} · ${zh ? 'CLI 預設' : 'CLI default'}` : `${text} · ${zh ? 'CLI 默认' : 'CLI default'}`) : text;
  };

  const runnerOptions = useMemo(() => {
    const ordered = new Set<string>();
    for (const r of runtimes) {
      if (r.installed || r.executable) ordered.add(r.runner_type);
    }
    if (primaryRunner) ordered.add(primaryRunner);
    for (const step of failoverChain) ordered.add(step.runner_type);
    return [...ordered] as BaseCodingAgent[];
  }, [failoverChain, primaryRunner, runtimes]);

  const applyPreset = (preset: ModelPreset | null | undefined) => {
    if (!preset) return;
    setModel(preset.model);
    setEffort(preset.effort ?? '');
  };

  const pickModel = (next: string) => {
    setModel(next);
    const nextEfforts = models.find(item => item.id === next)?.efforts;
    if (effort && nextEfforts && !nextEfforts.includes(effort)) setEffort('');
  };

  const addFallbackStep = () => {
    if (failoverChain.length >= MAX_FAILOVER_CHAIN) return;
    const candidateRunner = (runnerOptions.find(r => r !== primaryRunner)
      ?? (primaryRunner as BaseCodingAgent)) || 'CODEX';
    loadCatalogForRunner(candidateRunner);
    setFailoverChain(prev => [
      ...prev,
      { runner_type: candidateRunner, model_name: null, thinking_effort: null },
    ]);
  };

  const updateFallbackStep = (index: number, patch: Partial<FailoverTarget>) => {
    setFailoverChain(prev => prev.map((step, i) => {
      if (i !== index) return step;
      const next = { ...step, ...patch };
      if (patch.runner_type && patch.runner_type !== step.runner_type) {
        loadCatalogForRunner(patch.runner_type);
        next.model_name = null;
        next.thinking_effort = null;
      }
      return next;
    }));
  };

  const moveFallbackStep = (index: number, delta: -1 | 1) => {
    const nextIndex = index + delta;
    setFailoverChain(prev => {
      if (nextIndex < 0 || nextIndex >= prev.length) return prev;
      const copy = [...prev];
      const [item] = copy.splice(index, 1);
      copy.splice(nextIndex, 0, item);
      return copy;
    });
  };

  const removeFallbackStep = (index: number) => {
    setFailoverChain(prev => prev.filter((_, i) => i !== index));
  };

  const save = async () => {
    if (!profile || saving) return;
    const { agent, member, projectMember } = profile;
    setError('');
    setSaving(true);
    try {
      const chosenModel = model.trim();
      const chosenEffort = effort.trim();
      const clampedThreshold = Math.min(99, Math.max(50, Math.round(preemptThreshold || 90)));
      const normalizedChain: FailoverTarget[] = failoverChain.slice(0, MAX_FAILOVER_CHAIN).map(step => ({
        runner_type: step.runner_type,
        model_name: step.model_name?.trim() || null,
        thinking_effort: step.thinking_effort?.trim() || null,
      }));
      const nextFailover: MemberFailoverConfig | null =
        !hadInitialFailover && normalizedChain.length === 0 && failoverMode === 'on_limit' && clampedThreshold === 90
          ? null
          : {
              mode: failoverMode,
              preempt_threshold_percent: clampedThreshold,
              chain: normalizedChain,
            };

      if (projectMember) {
        const current = projectMember.execution_config;
        const currentFailover = normalizeFailoverConfig(current.failover);
        const failoverChanged = JSON.stringify(nextFailover) !== JSON.stringify(currentFailover);
        if (
          chosenModel !== (current.model_name ?? '')
          || chosenEffort !== (current.thinking_effort ?? '')
          || failoverChanged
        ) {
          await projectApi.updateMember(projectMember.project_id, projectMember.id, {
            role: null,
            display_order: null,
            default_workspace_path: null,
            is_default: null,
            allowed_skill_ids: null,
            execution_config: {
              ...current,
              model_name: chosenModel || null,
              thinking_effort: chosenEffort || null,
              failover: nextFailover,
            },
          });
        }
      } else {
        const current = member.execution_config ?? {};
        const currentModel = current.model_name ?? agent.model_name ?? '';
        const currentFailover = normalizeFailoverConfig(current.failover);
        const modelChanged = chosenModel !== currentModel || chosenEffort !== (current.thinking_effort ?? '');
        const failoverChanged = JSON.stringify(nextFailover) !== JSON.stringify(currentFailover);
        if (modelChanged || failoverChanged) {
          await sessionAgentsApi.update(activeSessionId, member.id, {
            workspace_path: null,
            allowed_skill_ids: null,
            model: modelChanged ? { model_name: chosenModel || null, thinking_effort: chosenEffort || null } : undefined,
            ...(failoverChanged ? { failover: nextFailover } : {}),
          });
        }
      }
      if (role !== agent.system_prompt) {
        await chatAgentsApi.update(agent.id, {
          name: null, runner_type: null, tools_enabled: null, model_name: null,
          system_prompt: role,
        });
      }
      await refreshMembers();
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const customModel = model && !selected ? model : '';

  return (
    <div className="ui-sheet-backdrop" onClick={saving ? undefined : onClose}>
      <form className="ui-sheet ui-agent-profile" role="dialog" aria-modal="true"
        aria-label={zh ? (locale === 'zh-TW' ? '成員設定' : '成员设置') : 'Member settings'}
        onClick={event => event.stopPropagation()}
        onKeyDown={event => { if (event.key === 'Escape' && !saving) onClose(); }}
        onSubmit={event => { event.preventDefault(); void save(); }}>
        <div className="ui-sheet-head">
          <strong>{profile ? profile.agent.name : zh ? (locale === 'zh-TW' ? '成員設定' : '成员设置') : 'Member settings'}</strong>
          <button type="button" className="ui-sheet-close" disabled={saving} onClick={onClose}
            aria-label={zh ? (locale === 'zh-TW' ? '關閉' : '关闭') : 'Close'}><X size={18} /></button>
        </div>
        {profile && <>
          {catalog && (catalog.value || catalog.strongest) && (
            <div className="ui-agent-role-options" aria-label={zh ? (locale === 'zh-TW' ? '快速選擇' : '快速选择') : 'Quick picks'}>
              <button type="button" disabled={saving || !catalog.value} onClick={() => applyPreset(catalog.value)}>
                {zh ? (locale === 'zh-TW' ? '省額度' : '省额度') : 'Save quota'}
              </button>
              <button type="button" disabled={saving || !catalog.strongest} onClick={() => applyPreset(catalog.strongest)}>
                {zh ? (locale === 'zh-TW' ? '最強' : '最强') : 'Strongest'}
              </button>
            </div>
          )}
          <label>{zh ? '模型' : 'Model'}
            <select value={model} disabled={saving} onChange={event => pickModel(event.target.value)}>
              <option value="">{zh ? (locale === 'zh-TW' ? 'CLI 預設' : 'CLI 默认') : 'CLI default'}</option>
              {models.map(item => (
                <option key={item.id} value={item.id}>
                  {item.label === item.id ? item.id : `${item.label} (${item.id})`}
                </option>
              ))}
              {customModel && <option value={customModel}>{customModel}</option>}
            </select>
            <input
              type="text"
              value={model}
              disabled={saving}
              onChange={event => pickModel(event.target.value)}
              placeholder={zh ? (locale === 'zh-TW' ? '或直接輸入精確模型 ID（如 claude-opus-4-6）' : '或直接输入精确模型 ID（如 claude-opus-4-6）') : 'Or type exact model ID (e.g. claude-opus-4-6)'}
            />
          </label>
          {efforts.length > 0 ? (
            <label>{zh ? (locale === 'zh-TW' ? '思考強度' : '思考强度') : 'Thinking effort'}
              <select value={effort} disabled={saving} onChange={event => setEffort(event.target.value)}>
                <option value="">{zh ? (locale === 'zh-TW' ? 'CLI 預設' : 'CLI 默认') : 'CLI default'}</option>
                {efforts.map(value => <option key={value} value={value}>{effortLabel(value)}</option>)}
              </select>
            </label>
          ) : catalog && (
            <p className="ui-sheet-hint">{zh ? (locale === 'zh-TW' ? '這個 Agent 沒有思考強度設定，由模型自己決定。' : '这个 Agent 没有思考强度设置，由模型自己决定。') : 'This agent has no thinking-effort setting; the model decides.'}</p>
          )}
          <section className="ui-failover-box" aria-label={zh ? (locale === 'zh-TW' ? '額度用盡自動接力' : '额度用尽自动接力') : 'Quota auto-failover'}>
            <div className="ui-failover-head">
              <span>{zh ? (locale === 'zh-TW' ? '額度用盡自動接力' : '额度用尽自动接力') : 'Auto-failover'}</span>
              <select
                aria-label={zh ? '接力策略' : 'Failover strategy'}
                value={failoverMode}
                disabled={saving}
                onChange={event => setFailoverMode(event.target.value as FailoverMode)}
              >
                <option value="on_limit">{zh ? (locale === 'zh-TW' ? '撞限流自動換家' : '撞限流自动换家') : 'Auto on limit'}</option>
                <option value="preemptive">{zh ? (locale === 'zh-TW' ? '達閾值提前切換' : '达阈值提前切换') : 'Preemptive'}</option>
                <option value="manual">{zh ? (locale === 'zh-TW' ? '僅提醒不切換' : '仅提醒不切换') : 'Manual only'}</option>
              </select>
            </div>
            {failoverMode === 'preemptive' && (
              <label>
                {zh ? (locale === 'zh-TW' ? '提前切換閾值 (%)' : '提前切换阈值 (%)') : 'Preempt threshold (%)'}
                <input
                  type="number"
                  min={50}
                  max={99}
                  value={preemptThreshold}
                  disabled={saving}
                  onChange={event => setPreemptThreshold(Number(event.target.value))}
                />
              </label>
            )}
            {failoverChain.map((step, index) => {
              const stepCatalog = catalogsByRunner[step.runner_type];
              const stepModels = stepCatalog?.models ?? [];
              const stepSelectedModel = stepModels.find(m => m.id === (step.model_name ?? ''));
              const stepEffortsFromModels = [...new Set(stepModels.flatMap(m => m.efforts))];
              const stepEfforts = stepSelectedModel
                ? stepSelectedModel.efforts
                : (stepEffortsFromModels.length > 0
                  ? stepEffortsFromModels
                  : (stepCatalog?.supported_efforts ?? []));
              return (
                <div key={`${step.runner_type}-${index}`} className="ui-failover-row">
                  <select
                    aria-label={zh ? (locale === 'zh-TW' ? `接力廠商 ${index + 1}` : `接力厂商 ${index + 1}`) : `Fallback runner ${index + 1}`}
                    value={step.runner_type}
                    disabled={saving}
                    onChange={event => updateFallbackStep(index, { runner_type: event.target.value as BaseCodingAgent })}
                  >
                    {runnerOptions.map(runner => (
                      <option key={runner} value={runner}>{runner}</option>
                    ))}
                  </select>
                  <select
                    aria-label={zh ? `接力模型 ${index + 1}` : `Fallback model ${index + 1}`}
                    value={step.model_name ?? ''}
                    disabled={saving}
                    onChange={event => updateFallbackStep(index, { model_name: event.target.value || null })}
                  >
                    <option value="">{zh ? (locale === 'zh-TW' ? 'CLI 預設' : 'CLI 默认') : 'CLI default'}</option>
                    {stepModels.map(m => (
                      <option key={m.id} value={m.id}>{m.label === m.id ? m.id : `${m.label} (${m.id})`}</option>
                    ))}
                    {step.model_name && !stepSelectedModel && (
                      <option value={step.model_name}>{step.model_name}</option>
                    )}
                  </select>
                  <select
                    aria-label={zh ? (locale === 'zh-TW' ? `接力強度 ${index + 1}` : `接力强度 ${index + 1}`) : `Fallback effort ${index + 1}`}
                    value={step.thinking_effort ?? ''}
                    disabled={saving || stepEfforts.length === 0}
                    onChange={event => updateFallbackStep(index, { thinking_effort: event.target.value || null })}
                  >
                    <option value="">{zh ? (locale === 'zh-TW' ? '預設' : '默认') : 'Default'}</option>
                    {stepEfforts.map(val => (
                      <option key={val} value={val}>{val}</option>
                    ))}
                  </select>
                  <span className="ui-failover-actions">
                    <button type="button" disabled={saving || index === 0} onClick={() => moveFallbackStep(index, -1)} aria-label={zh ? '上移' : 'Move up'}><ArrowUp size={13} /></button>
                    <button type="button" disabled={saving || index === failoverChain.length - 1} onClick={() => moveFallbackStep(index, 1)} aria-label={zh ? '下移' : 'Move down'}><ArrowDown size={13} /></button>
                    <button type="button" disabled={saving} onClick={() => removeFallbackStep(index)} aria-label={zh ? (locale === 'zh-TW' ? '刪除' : '删除') : 'Remove'}><Trash2 size={13} /></button>
                  </span>
                </div>
              );
            })}
            <button
              type="button"
              className="ui-failover-add"
              disabled={saving || failoverChain.length >= MAX_FAILOVER_CHAIN}
              onClick={addFallbackStep}
            >
              <Plus size={13} /> {zh ? (locale === 'zh-TW' ? '新增接力檔位' : '添加接力档位') : 'Add fallback'}
            </button>
          </section>
          <label>{zh ? (locale === 'zh-TW' ? '角色說明' : '角色说明') : 'Role instructions'}
            <textarea value={role} disabled={saving} onChange={event => setRole(event.target.value)} rows={4} />
          </label>
          <div className="ui-agent-role-options">
            {(zh
              ? [[(locale === 'zh-TW' ? '開發者' : '开发者'), (locale === 'zh-TW' ? '實作任務並提供測試結果。' : '实现任务并提供测试结果。')], [(locale === 'zh-TW' ? '審核員' : '审核员'), (locale === 'zh-TW' ? '審查實際變更和測試，報告發現。' : '审查实际变更和测试，报告发现。')], [(locale === 'zh-TW' ? '研究員' : '研究员'), (locale === 'zh-TW' ? '查證資料並提供來源。' : '查证资料并提供来源。')]]
              : [['Developer', 'Implement the task and report test results.'], ['Reviewer', 'Review actual changes and tests. Report findings.'], ['Researcher', 'Verify information and cite sources.']]
            ).map(([name, instructions]) => (
              <button key={name} type="button" disabled={saving} onClick={() => setRole(instructions)}>{name}</button>
            ))}
          </div>
          <p className="ui-sheet-hint">{zh
            ? (locale === 'zh-TW' ? `模型、思考強度與接力鏈只用於${profile.projectMember ? '這個專案裡的' : '這個群裡的'}這個成員，下一次執行起生效。角色說明用於這個 Agent 的所有對話。` : `模型、思考强度与接力链只用于${profile.projectMember ? '这个项目里的' : '这个群里的'}这个成员，下一次运行起生效。角色说明用于这个 Agent 的所有会话。`)
            : `Model, thinking effort, and failover apply to this member in ${profile.projectMember ? 'this project' : 'this group'}, from its next run. Role instructions apply to this agent across chats.`}
            {catalog && <>{' '}{zh ? (locale === 'zh-TW' ? `模型清單來自：${catalog.source}。` : `模型列表来自：${catalog.source}。`) : `Models from: ${catalog.source}.`}</>}
          </p>
          <button className="ui-sheet-primary" type="submit" disabled={saving}>{zh ? (locale === 'zh-TW' ? '儲存' : '保存') : 'Save'}</button>
        </>}
        {error && <p role="alert">{error}</p>}
        {!profile && !error && <p role="status">{zh ? (locale === 'zh-TW' ? '載入中…' : '加载中…') : 'Loading…'}</p>}
      </form>
    </div>
  );
}
