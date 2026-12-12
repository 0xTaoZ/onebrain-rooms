import { useState } from 'react';
import { Github, KeyRound, Loader2 } from 'lucide-react';
import { useWorkspace } from '@/context/WorkspaceContext';
import { githubAuthApi } from '@/lib/api';
import type { GitHubAccount } from '@/types';

/**
 * Connect a GitHub account without any server in between: reuse the login of
 * the GitHub CLI (`gh auth login`), or paste a personal access token. Either
 * way the token is checked against GitHub once and kept on this Mac.
 */
export function GitHubConnectPanel({ onConnected }: { onConnected: (account: GitHubAccount) => void | Promise<void> }) {
  const { locale } = useWorkspace();
  const zh = (locale === 'zh' || locale === 'zh-TW');
  const [busy, setBusy] = useState<'cli' | 'token' | null>(null);
  const [token, setToken] = useState('');
  const [error, setError] = useState('');

  const run = async (kind: 'cli' | 'token', connect: () => Promise<GitHubAccount>) => {
    setBusy(kind);
    setError('');
    try {
      const account = await connect();
      setToken('');
      await onConnected(account);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="space-y-3 rounded-md border border-[var(--hairline)] bg-[var(--surface-2)] p-3">
      <div>
        <button
          type="button"
          disabled={busy !== null}
          onClick={() => void run('cli', githubAuthApi.connectFromGhCli)}
          className="inline-flex items-center gap-1.5 rounded-md bg-[var(--primary)] px-3 py-1.5 text-xs font-medium text-white disabled:opacity-50"
        >
          {busy === 'cli' ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Github className="h-3.5 w-3.5" />}
          {zh ? (locale === 'zh-TW' ? '使用 GitHub CLI 的登入' : '使用 GitHub CLI 的登录') : 'Use my GitHub CLI login'}
        </button>
        <p className="mt-1.5 text-[11px] text-[var(--ink-subtle)]">
          {zh
            ? (locale === 'zh-TW' ? '讀取本機 gh 已登入的帳號。還沒登入的話，先在終端機執行 gh auth login。' : '读取本机 gh 已登录的账号。还没登录的话，先在终端运行 gh auth login。')
            : 'Uses the account gh is signed in to on this Mac. Not signed in yet? Run gh auth login in Terminal first.'}
        </p>
      </div>
      <form
        className="flex flex-col gap-1.5"
        onSubmit={event => {
          event.preventDefault();
          if (token.trim()) void run('token', () => githubAuthApi.connectWithToken(token));
        }}
      >
        <label className="text-[11px] text-[var(--ink-subtle)]" htmlFor="github-token-input">
          {zh ? (locale === 'zh-TW' ? '或者貼上一個 Personal Access Token（需要 repo 權限）' : '或者粘贴一个 Personal Access Token（需要 repo 权限）') : 'Or paste a personal access token (needs repo access)'}
        </label>
        <div className="flex gap-2">
          <input
            id="github-token-input"
            type="password"
            autoComplete="off"
            spellCheck={false}
            value={token}
            disabled={busy !== null}
            onChange={event => setToken(event.target.value)}
            placeholder="ghp_… / github_pat_…"
            className="min-w-0 flex-1 rounded-md border border-[var(--hairline)] bg-[var(--surface-1)] px-2 py-1.5 font-mono text-xs text-[var(--ink)]"
          />
          <button
            type="submit"
            disabled={busy !== null || !token.trim()}
            className="inline-flex items-center gap-1.5 rounded-md border border-[var(--hairline)] px-3 py-1.5 text-xs font-medium text-[var(--ink-subtle)] hover:text-[var(--ink)] disabled:opacity-50"
          >
            {busy === 'token' ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <KeyRound className="h-3.5 w-3.5" />}
            {zh ? (locale === 'zh-TW' ? '連線' : '连接') : 'Connect'}
          </button>
        </div>
      </form>
      <p className="text-[11px] text-[var(--ink-tertiary)]">
        {zh
          ? (locale === 'zh-TW' ? '令牌只儲存在這台 Mac 上（加密），不會經過任何第三方伺服器。' : '令牌只保存在这台 Mac 上（加密），不会经过任何第三方服务器。')
          : 'The token stays on this Mac, encrypted, and never passes through a third-party server.'}
      </p>
      {error && <p role="alert" className="text-xs text-red-400">{error}</p>}
    </div>
  );
}
