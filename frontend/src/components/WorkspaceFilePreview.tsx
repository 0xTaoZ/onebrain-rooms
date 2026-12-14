import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  Copy,
  Download,
  ExternalLink,
  FileText,
  FolderOpen,
  Maximize2,
  Minimize2,
  X,
} from "lucide-react";
import { EditorView } from "@codemirror/view";
import CodeMirror from "@uiw/react-codemirror";
import { AgentMarkdown } from "@/components/AgentMarkdown";
import { useWorkspace } from "@/context/WorkspaceContext";
import { isLocalDesktopOrigin } from "@/lib/lanApi";
import { findCodeLanguage, useCodeLanguage } from "@/lib/useCodeLanguage";
import { filesystemApi, type WorkspaceFileContent } from "@/lib/api";
import { copyPlainText } from "@/lib/clipboard";

const isMarkdownPath = (path: string) => /\.(md|markdown|mdx)$/i.test(path);

/** Image types the backend serves for preview; keep in step with filesystem.rs. */
export const isPreviewImagePath = (path: string) =>
  /\.(png|jpe?g|gif|webp|avif|bmp|ico|svg|heic|heif)$/i.test(path);

export const isPreviewPdfPath = (path: string) => /\.pdf$/i.test(path);

/** Read-only code view: highlighted, numbered, wrapped for narrow screens. */
function CodeView({ path, content }: { path: string; content: string }) {
  const { theme } = useWorkspace();
  const language = useCodeLanguage(path);
  return (
    <CodeMirror
      value={content}
      readOnly
      editable={false}
      theme={theme === "paper" ? "light" : theme}
      extensions={[...language, EditorView.lineWrapping]}
      basicSetup={{
        lineNumbers: true,
        foldGutter: false,
        highlightActiveLine: false,
        highlightActiveLineGutter: false,
      }}
      className="text-[12px]"
    />
  );
}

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
  // Kept apart from `error`, which hides the preview: a failed download
  // leaves the file shown.
  const [downloadError, setDownloadError] = useState<string | null>(null);
  // Bumped whenever the shown file changes (session, workspace or path) and
  // on unmount, so a download that finishes after that neither saves nor
  // reports anything, even when the same path comes back (A → B → A).
  const downloadGenerationRef = useRef(0);
  // Fill the whole window instead of the chat column (PDFs and long files).
  const [maximized, setMaximized] = useState(false);
  /** The server accepted the PDF; only then is it framed. */
  const [pdfReady, setPdfReady] = useState(false);
  const isImage = isPreviewImagePath(path);
  const isPdf = isPreviewPdfPath(path);
  // Images and PDFs load straight from the server; text is fetched here.
  const rawUrl =
    isImage || isPdf ? filesystemApi.workspaceImageUrl(sessionId, path, workspacePath) : null;
  const imageUrl = isImage ? rawUrl : null;

  useEffect(() => {
    let cancelled = false;
    setFile(null);
    setError(null);
    setDownloadError(null);
    downloadGenerationRef.current += 1;
    if (isPreviewImagePath(path)) return;
    if (isPreviewPdfPath(path)) {
      // Check first (the server reads only the file's start for this), and
      // show the frame only once that passed: a frame cannot report a
      // failed load, and would show the server's plain-text refusal on a
      // white page. The refusal is shown here instead.
      setPdfReady(false);
      const url = filesystemApi.workspaceImageUrl(sessionId, path, workspacePath);
      fetch(url, { method: "HEAD" })
        .then(async (res) => {
          if (cancelled) return;
          if (res.ok) {
            setPdfReady(true);
            return;
          }
          const message = await fetch(url).then((r) => r.text()).catch(() => "");
          if (!cancelled) setError(message || `HTTP ${res.status}`);
        })
        .catch((err: unknown) => {
          if (!cancelled) setError(err instanceof Error ? err.message : String(err));
        });
      return () => {
        cancelled = true;
      };
    }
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

  useEffect(
    () => () => {
      downloadGenerationRef.current += 1;
    },
    [],
  );

  // Escape first leaves the full-window view, then closes the preview:
  // caught before the chat's own Escape handlers (such as leaving the
  // single-round view) and stopped there.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      event.preventDefault();
      event.stopPropagation();
      if (maximized) setMaximized(false);
      else onClose();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [onClose, maximized]);

  const saveBlob = (blob: Blob) => {
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = fileName(path);
    link.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  };

  const download = () => {
    if (rawUrl) {
      // Through a blob: a link straight to an inline response may open it
      // in place of the app in the desktop web view instead of saving it.
      const generation = downloadGenerationRef.current;
      const current = () => downloadGenerationRef.current === generation;
      setDownloadError(null);
      fetch(rawUrl)
        .then(async (res) => {
          if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
          const blob = await res.blob();
          if (current()) saveBlob(blob);
        })
        .catch((err: unknown) => {
          if (!current()) return;
          setDownloadError(err instanceof Error ? err.message : String(err));
        });
      return;
    }
    // A truncated preview holds only the start of the file, and a file that
    // is not UTF-8 was changed by decoding; saving either under the file's
    // name would pass it off as the file itself.
    if (!file || file.truncated || file.lossy) return;
    saveBlob(new Blob([file.content], { type: "text/plain;charset=utf-8" }));
  };
  const downloadBlocked = !rawUrl && Boolean(file?.truncated || file?.lossy);

  const iconButton =
    "flex h-6 w-6 items-center justify-center rounded text-[var(--ink-tertiary)] hover:bg-[var(--surface-2)] disabled:opacity-40";

  const panel = (
    <aside
      className={`paper-file-preview flex flex-col bg-[var(--surface-1)] ${
        maximized
          ? "paper-file-preview-full fixed inset-0 z-[1000] pt-[env(safe-area-inset-top)] pb-[env(safe-area-inset-bottom)]"
          : "absolute inset-3 z-30 rounded-lg border border-[var(--hairline-strong)] shadow-lg"
      }`}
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
          disabled={(!file && !rawUrl) || downloadBlocked}
          onClick={download}
          title={
            downloadBlocked
              ? t(file?.truncated ? "filePreview.downloadTruncated" : "filePreview.downloadNotUtf8")
              : t("filePreview.download")
          }
          aria-label={t("filePreview.download")}
        >
          <Download className="h-3.5 w-3.5" />
        </button>
        {isPdf && rawUrl && !isLocalDesktopOrigin() && (
          // Phone browsers often show only the first page inside a frame.
          <a
            className={iconButton}
            href={rawUrl}
            target="_blank"
            rel="noreferrer"
            title={t("filePreview.openTab")}
            aria-label={t("filePreview.openTab")}
          >
            <ExternalLink className="h-3.5 w-3.5" />
          </a>
        )}
        <button
          type="button"
          className={iconButton}
          onClick={() => setMaximized((current) => !current)}
          title={t(maximized ? "filePreview.restore" : "filePreview.maximize")}
          aria-label={t(maximized ? "filePreview.restore" : "filePreview.maximize")}
          aria-pressed={maximized}
        >
          {maximized ? <Minimize2 className="h-3.5 w-3.5" /> : <Maximize2 className="h-3.5 w-3.5" />}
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
        {downloadError && (
          <p className="mb-2 text-[12px] text-[var(--danger,#c0392b)]">
            {t("filePreview.downloadError")}: {downloadError}
          </p>
        )}
        {error ? (
          <p className="text-[12px] text-[var(--danger,#c0392b)]">
            {t("filePreview.error")}: {error}
          </p>
        ) : isPdf && !pdfReady ? (
          <p className="text-[12px] text-[var(--ink-tertiary)]">{t("filePreview.loading")}</p>
        ) : isPdf && rawUrl ? (
          <iframe
            src={rawUrl}
            title={fileName(path)}
            className={`w-full rounded border border-[var(--hairline)] bg-white ${
              maximized ? "h-full" : "h-full min-h-[60vh]"
            }`}
          />
        ) : imageUrl ? (
          <div className="flex min-h-full items-center justify-center">
            <img
              src={imageUrl}
              alt={fileName(path)}
              className="max-h-full max-w-full object-contain"
              onError={() => setError(t("filePreview.imageError"))}
            />
          </div>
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
              <AgentMarkdown content={file.content} source />
            ) : findCodeLanguage(path) ? (
              <CodeView path={path} content={file.content} />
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
  // Full-window: rendered on the page itself, so no chat container clips it.
  return maximized ? createPortal(panel, document.body) : panel;
}
