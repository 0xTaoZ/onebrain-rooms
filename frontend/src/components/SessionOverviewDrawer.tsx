import { useEffect, useMemo, useState } from "react";
import { ClipboardList, RefreshCw, X } from "lucide-react";
import { chatSessionsApi } from "@/lib/api";
import {
  summarizeWorkItems,
  type OverviewWorkItem,
} from "@/lib/sessionOverview";
import type { Member } from "@/types";

/**
 * The chat at a glance: each member's conclusions, newest first, and the
 * files the members reported changing, from the session's work items.
 */
export function SessionOverviewDrawer({
  sessionId,
  members,
  t,
  onClose,
  onOpenFile,
}: {
  sessionId: string;
  members: Member[];
  onOpenFile?: (path: string) => void;
  t: (key: string, params?: Record<string, string | number>) => string;
  onClose: () => void;
}) {
  const [items, setItems] = useState<OverviewWorkItem[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [reloadKey, setReloadKey] = useState(0);

  useEffect(() => {
    let cancelled = false;
    setError(null);
    chatSessionsApi
      .workItems(sessionId)
      .then((result) => {
        if (!cancelled) setItems(result);
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(err instanceof Error ? err.message : String(err));
      });
    return () => {
      cancelled = true;
    };
  }, [sessionId, reloadKey]);

  const { conclusions, files } = useMemo(
    () => summarizeWorkItems(items ?? []),
    [items],
  );
  const memberName = (id: string) =>
    members.find((member) => member.id === id)?.name.replace(/^@/, "") ?? "?";
  const time = (value: string) => {
    const date = new Date(value);
    return Number.isNaN(date.getTime())
      ? ""
      : date.toLocaleString(undefined, {
          month: "2-digit",
          day: "2-digit",
          hour: "2-digit",
          minute: "2-digit",
        });
  };

  return (
    <aside
      className="paper-session-overview absolute bottom-3 right-3 top-3 z-20 flex w-[min(420px,calc(100%-1.5rem))] flex-col rounded-lg border border-[var(--hairline-strong)] bg-[var(--surface,var(--paper))] shadow-lg"
      aria-label={t("overview.title")}
    >
      <header className="flex items-center gap-2 border-b border-[var(--hairline)] px-3 py-2 text-[13px] font-semibold text-[var(--ink)]">
        <ClipboardList className="h-4 w-4" />
        <span className="flex-1">{t("overview.title")}</span>
        <button
          type="button"
          className="flex h-6 w-6 items-center justify-center rounded text-[var(--ink-tertiary)] hover:bg-[var(--surface-2)]"
          onClick={() => setReloadKey((key) => key + 1)}
          title={t("overview.reload")}
          aria-label={t("overview.reload")}
        >
          <RefreshCw className="h-3.5 w-3.5" />
        </button>
        <button
          type="button"
          className="flex h-6 w-6 items-center justify-center rounded text-[var(--ink-tertiary)] hover:bg-[var(--surface-2)]"
          onClick={onClose}
          title={t("overview.close")}
          aria-label={t("overview.close")}
        >
          <X className="h-3.5 w-3.5" />
        </button>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto px-3 py-2 text-[12px] text-[var(--ink)]">
        {error ? (
          <p className="text-[var(--danger,#c0392b)]">{t("overview.error")}: {error}</p>
        ) : items === null ? (
          <p className="text-[var(--ink-tertiary)]">{t("overview.loading")}</p>
        ) : (
          <>
            <h3 className="mb-1 mt-1 text-[11px] font-semibold uppercase tracking-wider text-[var(--ink-tertiary)]">
              {t("overview.conclusions")}
            </h3>
            {conclusions.length === 0 ? (
              <p className="mb-3 text-[var(--ink-tertiary)]">{t("overview.empty")}</p>
            ) : (
              <ol className="mb-3 space-y-2">
                {conclusions.map((item) => (
                  <li key={item.id} className="rounded-md border border-[var(--hairline)] px-2 py-1.5">
                    <div className="mb-0.5 flex gap-2 text-[10px] text-[var(--ink-tertiary)]">
                      <span className="font-semibold text-[var(--ink-muted)]">{memberName(item.memberId)}</span>
                      <span className="ml-auto font-mono">{time(item.at)}</span>
                    </div>
                    <p className="whitespace-pre-wrap break-words leading-relaxed">{item.text}</p>
                  </li>
                ))}
              </ol>
            )}
            <h3 className="mb-1 text-[11px] font-semibold uppercase tracking-wider text-[var(--ink-tertiary)]">
              {t("overview.files", { count: files.length })}
            </h3>
            {files.length === 0 ? (
              <p className="text-[var(--ink-tertiary)]">{t("overview.empty")}</p>
            ) : (
              <ul className="space-y-1">
                {files.map((file) => (
                  <li key={file.path} className="flex items-baseline gap-2">
                    {onOpenFile ? (
                      <button
                        type="button"
                        className="min-w-0 flex-1 truncate text-left font-mono text-[11px] hover:text-[var(--primary)] hover:underline"
                        title={file.path}
                        onClick={() => onOpenFile(file.path)}
                      >
                        {file.path}
                      </button>
                    ) : (
                      <code className="min-w-0 flex-1 truncate font-mono text-[11px]" title={file.path}>
                        {file.path}
                      </code>
                    )}
                    <span className="shrink-0 text-[10px] text-[var(--ink-tertiary)]">
                      {file.memberIds.map(memberName).join("、")} · {t("overview.rounds", { count: file.count })}
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </>
        )}
      </div>
    </aside>
  );
}
