import { useEffect, useState } from "react";
import { Copy, Download, FileText, FolderOpen, X } from "lucide-react";
import { AgentMarkdown } from "@/components/AgentMarkdown";
import { filesystemApi, type WorkspaceFileContent } from "@/lib/api";
import { copyPlainText } from "@/lib/clipboard";

const isMarkdownPath = (path: string) => /\.(md|markdown|mdx)$/i.test(path);

const fileName = (path: string) => path.split(/[\\/]/).pop() || path;

/**
 * Read a file a reply mentioned, from the chat's workspace, without leaving
 * the chat: Markdown is rendered, anything else is shown as text. Works over
 * remote access too, where revealing the file in Finder would not help.
 */
export function WorkspaceFilePreview({
  sessionId,
  path,
  workspacePath,
  t,
  onClose,
  onReveal,
  onCopied,
}: {
  sessionId: string;
  path: string;
  workspacePath?: string | null;
  t: (key: string, params?: Record<string, string | number>) => string;
  onClose: () => void;
  onReveal?: () => void;
  onCopied?: (ok: boolean) => void;
}) {
  const [file, setFile] = useState<WorkspaceFileContent | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setFile(null);
    setError(null);
    filesystemApi
      .readWorkspaceFile(sessionId, path, workspacePath)
      .then((result) => {
        if (!cancelled) setFile(result);
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(err instanceof Error ? err.message : String(err));
      });
    return () => {
      cancelled = true;
    };
  }, [sessionId, path, workspacePath]);

  // Escape closes only the preview: caught before the chat's own Escape
  // handlers (such as leaving the single-round view) and stopped there.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      event.preventDefault();
      event.stopPropagation();
      onClose();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [onClose]);

  const download = () => {
    if (!file) return;
    const url = URL.createObjectURL(
      new Blob([file.content], { type: "text/plain;charset=utf-8" }),
    );
    const link = document.createElement("a");
    link.href = url;
    link.download = fileName(path);
    link.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  };

  const iconButton =
    "flex h-6 w-6 items-center justify-center rounded text-[var(--ink-tertiary)] hover:bg-[var(--surface-2)] disabled:opacity-40";

  return (
    <aside
      className="paper-file-preview absolute inset-3 z-30 flex flex-col rounded-lg border border-[var(--hairline-strong)] bg-[var(--surface,var(--paper))] shadow-lg"
      aria-label={t("filePreview.title", { name: fileName(path) })}
    >
      <header className="flex items-center gap-2 border-b border-[var(--hairline)] px-3 py-2 text-[13px] text-[var(--ink)]">
        <FileText className="h-4 w-4 shrink-0" />
        <span className="min-w-0 flex-1 truncate font-mono text-[12px]" title={file?.path ?? path}>
          {path}
        </span>
        <button
          type="button"
          className={iconButton}
          disabled={!file}
          onClick={() => {
            if (file) void copyPlainText(file.content).then((ok) => onCopied?.(ok));
          }}
          title={t("filePreview.copy")}
          aria-label={t("filePreview.copy")}
        >
          <Copy className="h-3.5 w-3.5" />
        </button>
        <button
          type="button"
          className={iconButton}
          disabled={!file}
          onClick={download}
          title={t("filePreview.download")}
          aria-label={t("filePreview.download")}
        >
          <Download className="h-3.5 w-3.5" />
        </button>
        {onReveal && (
          <button
            type="button"
            className={iconButton}
            onClick={onReveal}
            title={t("filePreview.reveal")}
            aria-label={t("filePreview.reveal")}
          >
            <FolderOpen className="h-3.5 w-3.5" />
          </button>
        )}
        <button
          type="button"
          className={iconButton}
          onClick={onClose}
          title={t("filePreview.close")}
          aria-label={t("filePreview.close")}
        >
          <X className="h-3.5 w-3.5" />
        </button>
      </header>
      <div className="min-h-0 flex-1 overflow-auto px-4 py-3 text-[var(--ink)]">
        {error ? (
          <p className="text-[12px] text-[var(--danger,#c0392b)]">
            {t("filePreview.error")}: {error}
          </p>
        ) : file === null ? (
          <p className="text-[12px] text-[var(--ink-tertiary)]">{t("filePreview.loading")}</p>
        ) : (
          <>
            {file.truncated && (
              <p className="mb-2 text-[11px] text-[var(--ink-tertiary)]">
                {t("filePreview.truncated")}
              </p>
            )}
            {isMarkdownPath(path) ? (
              <AgentMarkdown content={file.content} />
            ) : (
              <pre className="whitespace-pre-wrap break-words font-mono text-[12px] leading-relaxed">
                {file.content}
              </pre>
            )}
          </>
        )}
      </div>
    </aside>
  );
}
