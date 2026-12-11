import React, { useCallback, useEffect, useMemo, useState } from "react";
import { FolderOpen, MessageSquarePlus, Send, Trash2 } from "lucide-react";
import { ScrollArea } from "@/components/ScrollArea";
import { useAppTranslation } from "@/hooks/useAppTranslation";
import { useWorkspace } from "@/context/WorkspaceContext";
import { projectSourceControlApi } from "@/lib/api";
import { notifyChatInputPrefill } from "@/lib/chatInputPrefill";
import {
  clampRangeToHunk,
  formatAnnotationLineLocation,
  formatAnnotationsPrompt,
  type DiffLineAnnotation,
} from "@/lib/diffAnnotations";
import { parseUnifiedDiff, alignSplitLines } from "@/lib/parseDiff";
import type { DiffLine, DiffHunk, SplitRow } from "@/lib/parseDiff";
import { openInSystemFileManager } from "@/lib/systemFileManager";
import type {
  SourceControlDiffArea,
  SourceControlDiffResponse,
} from "@/types";

interface DiffViewTabProps {
  sessionId?: string;
  filePath?: string;
  status?: string;
  unifiedDiff?: string;
  workspacePath?: string;
  sourceControlRef?: {
    projectId: string;
    sessionId: string;
    filePath: string;
    area: SourceControlDiffArea;
  };
}

const MAX_DIFF_SIZE = 300_000;

const countStats = (hunks: DiffHunk[]) => {
  let additions = 0;
  let deletions = 0;
  for (const hunk of hunks) {
    for (const line of hunk.lines) {
      if (line.type === "addition") additions++;
      if (line.type === "deletion") deletions++;
    }
  }
  return { additions, deletions };
};

const DIFF_VIEW_COLORS = {
  canvas: "var(--diff-view-canvas, #0b0b0c)",
  surface: "var(--diff-view-surface, #121316)",
  separator: "var(--diff-view-separator, rgba(255, 255, 255, 0.08))",
  separatorSolid: "var(--diff-view-separator-solid, #1c1c1f)",
  addedBg: "var(--diff-view-added-bg, rgba(46, 214, 137, 0.08))",
  addedBorder: "var(--diff-view-added-border, #2ed689)",
  addedSymbol: "var(--diff-view-added-symbol, rgba(74, 222, 128, 0.9))",
  removedBg: "var(--diff-view-removed-bg, rgba(242, 95, 114, 0.08))",
  removedBorder: "var(--diff-view-removed-border, #f25f72)",
  removedSymbol: "var(--diff-view-removed-symbol, rgba(248, 113, 113, 0.9))",
};

const getDiffLineStyle = (lineType: DiffLine["type"]) => {
  if (lineType === "addition") {
    return {
      backgroundColor: DIFF_VIEW_COLORS.addedBg,
      borderLeftColor: DIFF_VIEW_COLORS.addedBorder,
    };
  }

  if (lineType === "deletion") {
    return {
      backgroundColor: DIFF_VIEW_COLORS.removedBg,
      borderLeftColor: DIFF_VIEW_COLORS.removedBorder,
    };
  }

  return { borderLeftColor: "transparent" };
};

const getDiffSignColor = (lineType: DiffLine["type"]) => {
  if (lineType === "addition") return DIFF_VIEW_COLORS.addedSymbol;
  if (lineType === "deletion") return DIFF_VIEW_COLORS.removedSymbol;
  return "var(--ink-tertiary)";
};

interface DraftRange {
  hunkIndex: number;
  side: "old" | "new";
  anchorLine: number;
  startLine: number;
  endLine: number;
  snippet: string;
}

const lineTargetForUnified = (
  line: DiffLine,
): { side: "old" | "new"; lineNo: number } | null => {
  if (line.type === "deletion" && line.oldLineNo !== undefined) {
    return { side: "old", lineNo: line.oldLineNo };
  }
  if (line.newLineNo !== undefined) {
    return { side: "new", lineNo: line.newLineNo };
  }
  if (line.oldLineNo !== undefined) {
    return { side: "old", lineNo: line.oldLineNo };
  }
  return null;
};

const isLineSelectedInDraft = (
  draft: DraftRange | null,
  hunkIndex: number,
  side: "old" | "new" | undefined,
  lineNo: number | undefined,
): boolean => {
  if (!draft || !side || lineNo === undefined || draft.hunkIndex !== hunkIndex) {
    return false;
  }
  return (
    draft.side === side && lineNo >= draft.startLine && lineNo <= draft.endLine
  );
};

const DiffLineRow: React.FC<{
  line: DiffLine;
  hunkIndex: number;
  selected: boolean;
  onStartAnnotation: (
    hunkIndex: number,
    side: "old" | "new",
    lineNo: number,
    shiftKey: boolean,
  ) => void;
}> = ({ line, hunkIndex, selected, onStartAnnotation }) => {
  const prefix =
    line.type === "addition" ? "+" : line.type === "deletion" ? "-" : " ";
  const target = lineTargetForUnified(line);
  const style = selected
    ? {
        ...getDiffLineStyle(line.type),
        boxShadow: "inset 0 0 0 1px var(--primary)",
      }
    : getDiffLineStyle(line.type);

  return (
    <div
      className="group/diffline flex border-l-2 font-mono text-[13px] leading-[1.5]"
      style={style}
    >
      <span className="w-6 shrink-0 flex items-center justify-center">
        {target && (
          <button
            type="button"
            onClick={(e) =>
              onStartAnnotation(hunkIndex, target.side, target.lineNo, e.shiftKey)
            }
            title="Add line comment (Shift+click for range)"
            aria-label="Add line comment"
            className="opacity-0 group-hover/diffline:opacity-100 focus:opacity-100 h-4 w-4 rounded flex items-center justify-center bg-[var(--primary)] text-white text-[11px] leading-none transition-opacity"
          >
            +
          </button>
        )}
      </span>
      <span className="w-10 text-right pr-2 text-[12px] text-[var(--ink-tertiary)] select-none shrink-0">
        {line.oldLineNo ?? ""}
      </span>
      <span className="w-10 text-right pr-2 text-[12px] text-[var(--ink-tertiary)] select-none shrink-0">
        {line.newLineNo ?? ""}
      </span>
      <span
        className="w-4 shrink-0 text-center select-none"
        style={{ color: getDiffSignColor(line.type) }}
      >
        {prefix}
      </span>
      <span className="flex-1 px-2 whitespace-pre-wrap break-words text-[var(--ink)]">
        {line.content}
      </span>
    </div>
  );
};

const SplitLineRow: React.FC<{
  row: SplitRow;
  hunkIndex: number;
  draft: DraftRange | null;
  onStartAnnotation: (
    hunkIndex: number,
    side: "old" | "new",
    lineNo: number,
    shiftKey: boolean,
  ) => void;
}> = ({ row, hunkIndex, draft, onStartAnnotation }) => {
  const renderSide = (line: DiffLine | null, side: "left" | "right") => {
    if (!line) {
      return (
        <div className="flex-1 flex border-l-2 border-transparent font-mono text-[13px] leading-[1.5] min-w-0">
          <span className="w-6 shrink-0" />
          <span className="w-10 text-right pr-2 text-[12px] select-none shrink-0" />
          <span className="w-4 shrink-0 select-none" />
          <span className="flex-1 px-2 whitespace-pre-wrap break-words" />
        </div>
      );
    }

    const prefix =
      line.type === "addition" ? "+" : line.type === "deletion" ? "-" : " ";
    const targetSide: "old" | "new" = side === "left" ? "old" : "new";
    const lineNo = side === "left" ? line.oldLineNo : line.newLineNo;
    const selected = isLineSelectedInDraft(draft, hunkIndex, targetSide, lineNo);
    const style = selected
      ? {
          ...getDiffLineStyle(line.type),
          boxShadow: "inset 0 0 0 1px var(--primary)",
        }
      : getDiffLineStyle(line.type);

    return (
      <div
        className="group/diffline flex-1 flex border-l-2 font-mono text-[13px] leading-[1.5] min-w-0"
        style={style}
      >
        <span className="w-6 shrink-0 flex items-center justify-center">
          {lineNo !== undefined && (
            <button
              type="button"
              onClick={(e) =>
                onStartAnnotation(hunkIndex, targetSide, lineNo, e.shiftKey)
              }
              title="Add line comment (Shift+click for range)"
              aria-label="Add line comment"
              className="opacity-0 group-hover/diffline:opacity-100 focus:opacity-100 h-4 w-4 rounded flex items-center justify-center bg-[var(--primary)] text-white text-[11px] leading-none transition-opacity"
            >
              +
            </button>
          )}
        </span>
        <span className="w-10 text-right pr-2 text-[12px] text-[var(--ink-tertiary)] select-none shrink-0">
          {lineNo ?? ""}
        </span>
        <span
          className="w-4 shrink-0 text-center select-none"
          style={{ color: getDiffSignColor(line.type) }}
        >
          {prefix}
        </span>
        <span className="flex-1 px-2 whitespace-pre-wrap break-words text-[var(--ink)]">
          {line.content}
        </span>
      </div>
    );
  };

  return (
    <div className="flex font-mono text-[13px] leading-[1.5]">
      {renderSide(row.left, "left")}
      <div
        className="w-px shrink-0"
        style={{ backgroundColor: DIFF_VIEW_COLORS.separator }}
      />
      {renderSide(row.right, "right")}
    </div>
  );
};

const DiffInlineAnnotationsBlock: React.FC<{
  zh: boolean;
  locale: string;
  effectiveFilePath: string;
  saved: DiffLineAnnotation[];
  draftRange: DraftRange | null;
  draftComment: string;
  showComposer: boolean;
  onRemoveAnnotation: (id: string) => void;
  onChangeComment: (value: string) => void;
  onCancelDraft: () => void;
  onSaveDraft: () => void;
}> = ({
  zh,
  locale,
  effectiveFilePath,
  saved,
  draftRange,
  draftComment,
  showComposer,
  onRemoveAnnotation,
  onChangeComment,
  onCancelDraft,
  onSaveDraft,
}) => (
  <>
    {saved.map((ann) => (
      <div
        key={ann.id}
        className="mx-3 my-1.5 flex items-start justify-between gap-2 rounded-md border border-[var(--hairline)] bg-[var(--surface-1)] px-3 py-2 text-[12px]"
      >
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex items-center gap-1.5 font-mono text-[11px] text-[var(--primary)]">
            <MessageSquarePlus className="h-3.5 w-3.5 shrink-0" />
            <span>{formatAnnotationLineLocation(ann)}</span>
          </div>
          <div className="whitespace-pre-wrap break-words text-[var(--ink)]">
            {ann.comment}
          </div>
        </div>
        <button
          type="button"
          onClick={() => onRemoveAnnotation(ann.id)}
          aria-label="Remove comment"
          className="shrink-0 rounded p-1 text-[var(--ink-tertiary)] hover:bg-[var(--surface-2)] hover:text-rose-500"
        >
          <Trash2 className="h-3.5 w-3.5" />
        </button>
      </div>
    ))}
    {showComposer && draftRange && (
      <div className="mx-3 my-2 rounded-md border border-[var(--primary)] bg-[var(--surface-1)] p-3 space-y-2">
        <div className="flex items-center justify-between text-[11px] font-mono text-[var(--ink-muted)]">
          <span>
            {formatAnnotationLineLocation({
              filePath: effectiveFilePath || "diff",
              side: draftRange.side,
              startLine: draftRange.startLine,
              endLine: draftRange.endLine,
            })}
          </span>
          <span>
            {zh
              ? (locale === "zh-TW" ? "Shift+點選其他行可擴充套件區間" : "Shift+点击其他行可扩展区间")
              : "Shift+click another line to extend range"}
          </span>
        </div>
        <textarea
          autoFocus
          rows={2}
          value={draftComment}
          onChange={(e) => onChangeComment(e.target.value)}
          onKeyDown={(e) => {
            if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
              e.preventDefault();
              onSaveDraft();
            } else if (e.key === "Escape") {
              e.preventDefault();
              onCancelDraft();
            }
          }}
          placeholder={
            zh
              ? (locale === "zh-TW" ? "輸入批註內容（Cmd/Ctrl+Enter 儲存）…" : "输入批注内容（Cmd/Ctrl+Enter 保存）…")
              : "Add review note (Cmd/Ctrl+Enter to save)…"
          }
          className="w-full rounded border border-[var(--hairline)] bg-[var(--surface-2)] px-2.5 py-1.5 text-[12px] text-[var(--ink)] focus:border-[var(--primary)] focus:outline-none"
        />
        <div className="flex items-center justify-end gap-2">
          <button
            type="button"
            onClick={onCancelDraft}
            className="rounded px-2.5 py-1 text-[12px] text-[var(--ink-muted)] hover:bg-[var(--surface-2)]"
          >
            {zh ? "取消" : "Cancel"}
          </button>
          <button
            type="button"
            disabled={!draftComment.trim()}
            onClick={onSaveDraft}
            className="rounded bg-[var(--primary)] px-2.5 py-1 text-[12px] font-medium text-white disabled:opacity-50"
          >
            {zh ? (locale === "zh-TW" ? "新增批註" : "添加批注") : "Add note"}
          </button>
        </div>
      </div>
    )}
  </>
);

export const DiffViewTab: React.FC<DiffViewTabProps> = ({
  sessionId,
  filePath,
  status,
  unifiedDiff,
  workspacePath,
  sourceControlRef,
}) => {
  const { t } = useAppTranslation();
  const { locale, members, activeSessionId, showToast } = useWorkspace();
  const zh = (locale === "zh" || locale === "zh-TW");
  const [diffMode, setDiffMode] = useState<"unified" | "split">("unified");
  const [sourceDiff, setSourceDiff] = useState<SourceControlDiffResponse | null>(
    null,
  );
  const [sourceDiffLoading, setSourceDiffLoading] = useState(false);
  const [sourceDiffError, setSourceDiffError] = useState<string | null>(null);
  const [openExplorerError, setOpenExplorerError] = useState<string | null>(
    null,
  );
  const [annotations, setAnnotations] = useState<DiffLineAnnotation[]>([]);
  const [draftRange, setDraftRange] = useState<DraftRange | null>(null);
  const [draftComment, setDraftComment] = useState("");
  const [selectedAgentHandle, setSelectedAgentHandle] = useState("");
  const sourceProjectId = sourceControlRef?.projectId;
  const sourceSessionId = sourceControlRef?.sessionId;
  const sourceFilePath = sourceControlRef?.filePath;
  const sourceArea = sourceControlRef?.area;

  useEffect(() => {
    if (!sourceProjectId || !sourceSessionId || !sourceFilePath || !sourceArea) {
      setSourceDiff(null);
      setSourceDiffLoading(false);
      setSourceDiffError(null);
      return;
    }

    let cancelled = false;
    setSourceDiff(null);
    setSourceDiffLoading(true);
    setSourceDiffError(null);
    projectSourceControlApi
      .getDiff(sourceProjectId, {
        session_id: sourceSessionId,
        path: sourceFilePath,
        area: sourceArea,
      })
      .then((response) => {
        if (!cancelled) {
          setSourceDiff(response);
          setSourceDiffLoading(false);
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setSourceDiffError(err instanceof Error ? err.message : String(err));
          setSourceDiffLoading(false);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [sourceArea, sourceFilePath, sourceProjectId, sourceSessionId]);

  const effectiveFilePath =
    sourceDiff?.path ?? sourceFilePath ?? filePath ?? "";
  const effectiveStatus = status ?? sourceArea ?? "";
  const effectiveUnifiedDiff = sourceControlRef
    ? (sourceDiff?.unified_diff ?? "")
    : (unifiedDiff ?? "");

  useEffect(() => {
    setOpenExplorerError(null);
    setAnnotations([]);
    setDraftRange(null);
    setDraftComment("");
  }, [effectiveFilePath]);

  const hunks = useMemo(
    () => parseUnifiedDiff(effectiveUnifiedDiff),
    [effectiveUnifiedDiff],
  );

  const handleStartAnnotation = useCallback(
    (
      hunkIndex: number,
      side: "old" | "new",
      lineNo: number,
      shiftKey: boolean,
    ) => {
      const hunk = hunks[hunkIndex];
      if (!hunk) return;
      if (
        shiftKey &&
        draftRange &&
        draftRange.hunkIndex === hunkIndex &&
        draftRange.side === side
      ) {
        const clamped = clampRangeToHunk(
          hunk,
          side,
          draftRange.anchorLine,
          lineNo,
        );
        setDraftRange({
          hunkIndex,
          side,
          anchorLine: draftRange.anchorLine,
          ...clamped,
        });
        return;
      }
      const single = clampRangeToHunk(hunk, side, lineNo, lineNo);
      setDraftRange({
        hunkIndex,
        side,
        anchorLine: lineNo,
        ...single,
      });
    },
    [draftRange, hunks],
  );

  const handleSaveDraft = useCallback(() => {
    if (!draftRange || !draftComment.trim()) return;
    const nextAnnotation: DiffLineAnnotation = {
      id: `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
      filePath: effectiveFilePath || "diff",
      side: draftRange.side,
      startLine: draftRange.startLine,
      endLine: draftRange.endLine,
      snippet: draftRange.snippet,
      comment: draftComment.trim(),
    };
    setAnnotations((prev) => [...prev, nextAnnotation]);
    setDraftRange(null);
    setDraftComment("");
  }, [draftComment, draftRange, effectiveFilePath]);

  const handleSendAnnotationsToAgent = useCallback(() => {
    if (annotations.length === 0) return;
    const targetSessionId = sessionId ?? sourceSessionId ?? activeSessionId;
    if (!targetSessionId) {
      showToast(zh ? (locale === "zh-TW" ? "請先選擇一個群聊對話" : "请先选择一个群聊会话") : "Open a chat session first");
      return;
    }
    const prompt = formatAnnotationsPrompt(annotations, selectedAgentHandle);
    window.dispatchEvent(
      new CustomEvent("openteams:navigate-session", {
        detail: targetSessionId,
      }),
    );
    window.setTimeout(() => {
      notifyChatInputPrefill({
        sessionId: targetSessionId,
        text: prompt,
        mode: "free",
      });
    }, 120);
    setAnnotations([]);
  }, [
    activeSessionId,
    annotations,
    selectedAgentHandle,
    sessionId,
    showToast,
    sourceSessionId,
    zh,
  ]);

  const stats = useMemo(
    () =>
      sourceDiff
        ? { additions: sourceDiff.additions, deletions: sourceDiff.deletions }
        : countStats(hunks),
    [hunks, sourceDiff],
  );

  const handleOpenInExplorer = useCallback(() => {
    if (!effectiveFilePath) return;
    setOpenExplorerError(null);
    void openInSystemFileManager(
      effectiveFilePath,
      workspacePath,
      sourceSessionId ?? sessionId,
    )
      .then((response) => {
        if (!response.ok) {
          setOpenExplorerError(response.error ?? "Failed to open in Explorer");
        }
      })
      .catch((error) => {
        setOpenExplorerError(
          error instanceof Error ? error.message : "Failed to open in Explorer",
        );
      });
  }, [effectiveFilePath, sessionId, sourceSessionId, workspacePath]);

  const openInFileExplorerLabel = t("sourceControl.openInFileExplorer", {
    defaultValue: "Open in file explorer",
  });
  const openExplorerButton = effectiveFilePath ? (
    <button
      type="button"
      onClick={handleOpenInExplorer}
      title={openInFileExplorerLabel}
      aria-label={openInFileExplorerLabel}
      className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded border border-[var(--hairline)] text-[var(--ink-subtle)] transition hover:bg-[var(--surface-1)] hover:text-[var(--ink)] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--primary)]"
    >
      <FolderOpen className="h-3.5 w-3.5" />
    </button>
  ) : null;

  if (sourceDiffLoading && !sourceDiff) {
    return (
      <div
        className="diff-view-tab flex h-full w-full items-center justify-center"
        style={{ backgroundColor: DIFF_VIEW_COLORS.canvas }}
      >
        <div className="text-[13px] text-[var(--ink-tertiary)]">
          Loading diff...
        </div>
      </div>
    );
  }

  if (sourceDiffError && !sourceDiff) {
    return (
      <div
        className="diff-view-tab flex h-full w-full items-center justify-center"
        style={{ backgroundColor: DIFF_VIEW_COLORS.canvas }}
      >
        <div className="max-w-md rounded-md bg-[var(--surface-1)] px-4 py-3 text-[13px] text-rose-500">
          {sourceDiffError}
        </div>
      </div>
    );
  }

  if (!effectiveUnifiedDiff) {
    return (
      <div
        className="diff-view-tab flex h-full w-full items-center justify-center"
        style={{ backgroundColor: DIFF_VIEW_COLORS.canvas }}
      >
        <div className="text-center space-y-2">
          <span className="block text-[13px] text-[var(--ink-tertiary)]">
            {sourceDiff?.message ??
              (effectiveStatus === "D"
                ? "File deleted - no diff content available"
                : "No diff content available")}
          </span>
          <div className="flex items-center justify-center gap-2">
            <span className="block font-mono text-[12px] text-[var(--ink-subtle)]">
              {effectiveFilePath}
            </span>
            {openExplorerButton}
          </div>
          {openExplorerError && (
            <span className="block text-[12px] text-rose-500">
              {openExplorerError}
            </span>
          )}
        </div>
      </div>
    );
  }

  if (effectiveUnifiedDiff.length > MAX_DIFF_SIZE) {
    return (
      <div
        className="diff-view-tab flex h-full w-full items-center justify-center"
        style={{ backgroundColor: DIFF_VIEW_COLORS.canvas }}
      >
        <div className="space-y-2 text-center">
          <div className="text-[13px] text-[var(--ink-tertiary)]">
            Diff too large to render (
            {(effectiveUnifiedDiff.length / 1024).toFixed(0)} KB)
          </div>
          <div className="flex items-center justify-center gap-2">
            <span className="block font-mono text-[12px] text-[var(--ink-subtle)]">
              {effectiveFilePath}
            </span>
            {openExplorerButton}
          </div>
          {openExplorerError && (
            <span className="block text-[12px] text-rose-500">
              {openExplorerError}
            </span>
          )}
        </div>
      </div>
    );
  }

  return (
    <div
      className="diff-view-tab flex h-full w-full flex-col"
      style={{ backgroundColor: DIFF_VIEW_COLORS.canvas }}
    >
      <div
        className="h-10 shrink-0 flex items-center justify-between px-3 border-b"
        style={{
          backgroundColor: DIFF_VIEW_COLORS.surface,
          borderColor: DIFF_VIEW_COLORS.separator,
        }}
      >
        <div className="flex items-center gap-2 min-w-0">
          <span className="font-mono text-[13px] text-[var(--ink)] truncate">
            {effectiveFilePath}
          </span>
          {sourceDiff && (
            <span className="hidden shrink-0 font-mono text-[11px] text-[var(--ink-tertiary)] sm:inline">
              {sourceDiff.base_label} -&gt; {sourceDiff.compare_label}
            </span>
          )}
          {stats.additions > 0 && (
            <span
              className="font-mono text-[13px]"
              style={{ color: DIFF_VIEW_COLORS.addedSymbol }}
            >
              +{stats.additions}
            </span>
          )}
          {stats.deletions > 0 && (
            <span
              className="font-mono text-[13px]"
              style={{ color: DIFF_VIEW_COLORS.removedSymbol }}
            >
              -{stats.deletions}
            </span>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-2">
          {openExplorerButton}
          <div
            className="flex items-center gap-0.5 rounded-md p-0.5"
            style={{ backgroundColor: DIFF_VIEW_COLORS.separatorSolid }}
          >
            <button
              type="button"
              onClick={() => setDiffMode("unified")}
              className={`px-2.5 py-1 rounded text-[12px] ${
                diffMode === "unified"
                  ? "bg-[var(--surface-1)] text-[var(--ink)] font-medium"
                  : "bg-transparent text-[var(--ink-subtle)]"
              }`}
            >
              Unified
            </button>
            <button
              type="button"
              onClick={() => setDiffMode("split")}
              className={`px-2.5 py-1 rounded text-[12px] ${
                diffMode === "split"
                  ? "bg-[var(--surface-1)] text-[var(--ink)] font-medium"
                  : "bg-transparent text-[var(--ink-subtle)]"
              }`}
            >
              Split
            </button>
          </div>
        </div>
      </div>
      {openExplorerError && (
        <div className="shrink-0 border-b border-[var(--hairline)] px-3 py-1 text-[12px] text-rose-500">
          {openExplorerError}
        </div>
      )}

      <ScrollArea className="flex-1 min-h-0">
        {hunks.map((hunk, hunkIndex) => (
          <React.Fragment key={hunkIndex}>
            <div
              className="flex font-mono text-[12px] leading-[1.5] text-[var(--ink-subtle)]"
              style={{ backgroundColor: DIFF_VIEW_COLORS.separatorSolid }}
            >
              {diffMode === "unified" ? (
                <>
                  <span className="w-6 shrink-0" />
                  <span className="w-10 shrink-0" />
                  <span className="w-10 shrink-0" />
                  <span className="w-4 shrink-0" />
                  <span className="flex-1 px-2 whitespace-pre-wrap break-words">
                    {hunk.header}
                  </span>
                </>
              ) : (
                <>
                  <span className="w-6 shrink-0" />
                  <span className="w-10 shrink-0" />
                  <span className="w-4 shrink-0" />
                  <span className="flex-1 px-2 whitespace-pre-wrap break-words">
                    {hunk.header}
                  </span>
                  <div
                    className="w-px shrink-0"
                    style={{ backgroundColor: DIFF_VIEW_COLORS.separator }}
                  />
                  <span className="w-6 shrink-0" />
                  <span className="w-10 shrink-0" />
                  <span className="w-4 shrink-0" />
                  <span className="flex-1 px-2 whitespace-pre-wrap break-words">
                    {hunk.header}
                  </span>
                </>
              )}
            </div>
            {diffMode === "unified"
              ? hunk.lines.map((line, lineIndex) => {
                  const target = lineTargetForUnified(line);
                  const selected = isLineSelectedInDraft(
                    draftRange,
                    hunkIndex,
                    target?.side,
                    target?.lineNo,
                  );
                  const showComposerHere =
                    Boolean(draftRange) &&
                    draftRange?.hunkIndex === hunkIndex &&
                    target?.side === draftRange?.side &&
                    target?.lineNo === draftRange?.endLine;
                  const matchingSaved = annotations.filter(
                    (ann) =>
                      target &&
                      ann.side === target.side &&
                      ann.endLine === target.lineNo,
                  );
                  return (
                    <React.Fragment key={`${hunkIndex}-${lineIndex}`}>
                      <DiffLineRow
                        line={line}
                        hunkIndex={hunkIndex}
                        selected={selected}
                        onStartAnnotation={handleStartAnnotation}
                      />
                      <DiffInlineAnnotationsBlock
                        zh={zh}
                        locale={locale}
                        effectiveFilePath={effectiveFilePath}
                        saved={matchingSaved}
                        draftRange={draftRange}
                        draftComment={draftComment}
                        showComposer={showComposerHere}
                        onRemoveAnnotation={(id) =>
                          setAnnotations((prev) =>
                            prev.filter((item) => item.id !== id),
                          )
                        }
                        onChangeComment={setDraftComment}
                        onCancelDraft={() => {
                          setDraftRange(null);
                          setDraftComment("");
                        }}
                        onSaveDraft={handleSaveDraft}
                      />
                    </React.Fragment>
                  );
                })
              : alignSplitLines(hunk.lines).map((row, rowIndex) => {
                  const leftLineNo = row.left?.oldLineNo;
                  const rightLineNo = row.right?.newLineNo;
                  const showComposerHere =
                    Boolean(draftRange) &&
                    draftRange?.hunkIndex === hunkIndex &&
                    ((draftRange?.side === "old" &&
                      leftLineNo === draftRange.endLine) ||
                      (draftRange?.side === "new" &&
                        rightLineNo === draftRange.endLine));
                  const matchingSaved = annotations.filter(
                    (ann) =>
                      (ann.side === "old" &&
                        leftLineNo !== undefined &&
                        ann.endLine === leftLineNo) ||
                      (ann.side === "new" &&
                        rightLineNo !== undefined &&
                        ann.endLine === rightLineNo),
                  );
                  return (
                    <React.Fragment key={`${hunkIndex}-${rowIndex}`}>
                      <SplitLineRow
                        row={row}
                        hunkIndex={hunkIndex}
                        draft={draftRange}
                        onStartAnnotation={handleStartAnnotation}
                      />
                      <DiffInlineAnnotationsBlock
                        zh={zh}
                        locale={locale}
                        effectiveFilePath={effectiveFilePath}
                        saved={matchingSaved}
                        draftRange={draftRange}
                        draftComment={draftComment}
                        showComposer={showComposerHere}
                        onRemoveAnnotation={(id) =>
                          setAnnotations((prev) =>
                            prev.filter((item) => item.id !== id),
                          )
                        }
                        onChangeComment={setDraftComment}
                        onCancelDraft={() => {
                          setDraftRange(null);
                          setDraftComment("");
                        }}
                        onSaveDraft={handleSaveDraft}
                      />
                    </React.Fragment>
                  );
                })}
          </React.Fragment>
        ))}
      </ScrollArea>

      {annotations.length > 0 && (
        <div
          className="diff-annotation-bar shrink-0 flex flex-wrap items-center justify-between gap-2 border-t px-3 py-2"
          style={{
            backgroundColor: DIFF_VIEW_COLORS.surface,
            borderColor: DIFF_VIEW_COLORS.separator,
          }}
        >
          <span className="text-[12px] font-medium text-[var(--ink)]">
            {zh
              ? (locale === "zh-TW" ? `已記錄 ${annotations.length} 條行級批註` : `已记录 ${annotations.length} 条行级批注`)
              : `${annotations.length} line annotation${annotations.length > 1 ? "s" : ""}`}
          </span>
          <div className="flex flex-wrap items-center gap-2">
            {members.length > 0 && (
              <select
                value={selectedAgentHandle}
                onChange={(e) => setSelectedAgentHandle(e.target.value)}
                aria-label={zh ? (locale === "zh-TW" ? "指定接收批註的 Agent" : "指定接收批注的 Agent") : "Target agent"}
                className="h-8 rounded border border-[var(--hairline)] bg-[var(--surface-1)] px-2 text-[12px] text-[var(--ink)]"
              >
                <option value="">
                  {zh ? (locale === "zh-TW" ? "預設路由 (@不指定)" : "默认路由 (@不指定)") : "Auto-route (@any)"}
                </option>
                {members.map((member) => {
                  const handle = member.name.replace(/^@/, "");
                  return (
                    <option key={member.id} value={handle}>
                      @{handle}
                    </option>
                  );
                })}
              </select>
            )}
            <button
              type="button"
              onClick={() => setAnnotations([])}
              className="rounded border border-[var(--hairline)] px-2.5 py-1 text-[12px] text-[var(--ink-muted)] hover:bg-[var(--surface-1)]"
            >
              {zh ? "清空" : "Clear"}
            </button>
            <button
              type="button"
              onClick={handleSendAnnotationsToAgent}
              className="inline-flex items-center gap-1.5 rounded bg-[var(--primary)] px-3 py-1 text-[12px] font-medium text-white hover:opacity-95"
            >
              <Send className="h-3.5 w-3.5" />
              {zh ? (locale === "zh-TW" ? "發給 Agent 修改" : "发给 Agent 修改") : "Send to agent"}
            </button>
          </div>
        </div>
      )}
    </div>
  );
};
