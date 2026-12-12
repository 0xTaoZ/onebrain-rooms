import React, {
  memo,
  useCallback,
  useEffect,
  useRef,
  useState,
} from 'react';
import {
  ArrowUp,
  AtSign,
  ChevronDown,
  FileText,
  GitBranch,
  MessageCircle,
  Image as ImageIcon,
  Lock,
  Mic,
  Paperclip,
  Plus,
  Quote,
  X,
} from 'lucide-react';

import { ResourceStateNotice } from '@/components/ResourceState';
import {
  deleteSnippet,
  filterSnippets,
  loadSnippets,
  parseSaveCommand,
  saveSnippet,
  slashQueryOf,
  type PromptSnippet,
} from '@/lib/promptSnippets';
import { CommandTooltip } from '@/shortcuts/CommandTooltip';
import {
  useCommandHandler,
  useShortcutScope,
} from '@/shortcuts/ShortcutProvider';
import { preventTabFocusChange } from '@/shortcuts/textInputFocus';
import {
  CHAT_INPUT_PREFILL_EVENT,
  clearChatInputPrefill,
  readChatInputPrefill,
  type ChatInputPrefillDetail,
  type ChatInputPrefillMode,
} from '@/lib/chatInputPrefill';
import type { AsyncResourceState } from '@/lib/asyncResource';
import type { Member, QuotedMessageReference } from '@/types';
import {
  CHAT_ATTACHMENT_ACCEPT,
  attachmentIdentity,
  formatFileSize,
  getClipboardFiles,
  isAllowedAttachment,
  isImageAttachment,
} from './chatAttachmentUtils';

const CHAT_INPUT_SHELL_MIN_HEIGHT = 95;
const CHAT_INPUT_MIN_HEIGHT = 30;
const CHAT_INPUT_SHELL_MAX_HEIGHT = Math.round(
  CHAT_INPUT_SHELL_MIN_HEIGHT * 2.5,
);
const CHAT_INPUT_STATIC_CHROME_HEIGHT =
  CHAT_INPUT_SHELL_MIN_HEIGHT - CHAT_INPUT_MIN_HEIGHT;
const CHAT_INPUT_MAX_HEIGHT =
  CHAT_INPUT_SHELL_MAX_HEIGHT - CHAT_INPUT_STATIC_CHROME_HEIGHT;

const sessionDraftCache = new Map<string, string>();

/**
 * The handle being typed at the cursor, without its `@` ('' right after `@`),
 * or null when the cursor is not in an `@` word.
 */
export const mentionQueryAt = (value: string, cursor: number): string | null =>
  value.slice(0, cursor).match(/(?:^|\s)@([\p{L}\p{N}_-]*)$/u)?.[1] ?? null;

/**
 * Whether a key event belongs to an input method still composing (Zhuyin,
 * Pinyin, kana): its Enter picks a candidate and must not send or insert.
 * WebKit can deliver that Enter after compositionend with keyCode 229.
 */
export const isImeComposingKey = (event: {
  key: string;
  keyCode?: number;
  nativeEvent?: { isComposing?: boolean };
}): boolean =>
  Boolean(event.nativeEvent?.isComposing) ||
  event.key === 'Process' ||
  event.keyCode === 229;

/**
 * Replace the `@` word before the cursor (or the selection) with `handle`,
 * adding a space before it when glued to text and after it unless one is
 * already there.
 */
export const insertMentionText = (
  value: string,
  cursorStart: number,
  cursorEnd: number,
  handle: string,
): { value: string; cursor: number } => {
  const beforeCursor = value.slice(0, cursorStart);
  const tokenMatch = beforeCursor.match(/@[\p{L}\p{N}_-]*$/u);
  const replaceStart = tokenMatch
    ? cursorStart - tokenMatch[0].length
    : cursorStart;
  const prefix = value.slice(0, replaceStart);
  const suffix = value.slice(cursorEnd);
  const leadingSpace = replaceStart === 0 || /\s$/.test(prefix) ? '' : ' ';
  const trailingSpace = /^\s/.test(suffix) ? '' : ' ';
  const inserted = `${leadingSpace}${handle}${trailingSpace}`;
  const nextCursor =
    prefix.length + inserted.length + (trailingSpace ? 0 : 1);
  return { value: `${prefix}${inserted}${suffix}`, cursor: nextCursor };
};

/** Members whose name starts with, then contains, the typed handle. */
export const filterMentionMembers = <M extends { name: string }>(
  members: M[],
  query: string | null,
): M[] => {
  if (!query) return members;
  const q = query.toLowerCase();
  const name = (member: M) => member.name.replace(/^@/, '').toLowerCase();
  return [
    ...members.filter((member) => name(member).startsWith(q)),
    ...members.filter(
      (member) => !name(member).startsWith(q) && name(member).includes(q),
    ),
  ];
};

const resizeChatTextarea = (textarea: HTMLTextAreaElement | null) => {
  if (!textarea) return;
  textarea.style.height = `${CHAT_INPUT_MIN_HEIGHT}px`;
  const target = Math.min(
    Math.max(textarea.scrollHeight, CHAT_INPUT_MIN_HEIGHT),
    CHAT_INPUT_MAX_HEIGHT,
  );
  textarea.style.height = `${target}px`;
};

export type ChatComposerSubmit = {
  sessionId: string;
  text: string;
  files: File[];
  quotedMessageId?: string;
  inputMode: ChatInputPrefillMode;
};

export type ChatComposerSubmitResult = 'accepted' | 'rejected';

interface ChatComposerProps {
  sessionId: string;
  members: Member[];
  membersAsync: AsyncResourceState<Member[]>;
  quotedMessage: QuotedMessageReference | null;
  inputMode: ChatInputPrefillMode;
  mainAgentName: string;
  apiAvailable: boolean;
  focusRequestKey: number;
  /** Text to put at the start of the draft, such as `@codex ` when a reply
   * is forwarded; applied each time `key` changes. */
  prefill?: { key: number; text: string } | null;
  t: (key: string, replacements?: Record<string, string | number>) => string;
  onRetryMembers: () => void;
  onInputModeChange: (mode: ChatInputPrefillMode) => void;
  onCancelQuote: () => void;
  onShowToast: (message: string) => void;
  onSubmit: (
    payload: ChatComposerSubmit,
  ) => Promise<ChatComposerSubmitResult>;
}

const ChatComposerComponent: React.FC<ChatComposerProps> = ({
  sessionId,
  members,
  membersAsync,
  quotedMessage,
  inputMode,
  mainAgentName,
  apiAvailable,
  focusRequestKey,
  prefill,
  t,
  onRetryMembers,
  onInputModeChange,
  onCancelQuote,
  onShowToast,
  onSubmit,
}) => {
  const [inputText, setInputText] = useState(
    () => sessionDraftCache.get(sessionId) ?? '',
  );
  const [files, setFiles] = useState<File[]>([]);
  const [isSubmitting, setIsSubmitting] = useState(false);
  const [isMemberPickerOpen, setIsMemberPickerOpen] = useState(false);
  const [activeMemberPickerIndex, setActiveMemberPickerIndex] = useState(0);
  // The handle typed after `@`; null when the picker was opened by its button.
  const [mentionQuery, setMentionQuery] = useState<string | null>(null);
  const pickerMembers = filterMentionMembers(members, mentionQuery);
  // Prompt templates: a draft that is just `/name` lists matching ones.
  const [snippets, setSnippets] = useState<PromptSnippet[]>(() =>
    loadSnippets(
      document.documentElement.lang === 'zh-Hans'
        ? 'zh'
        : document.documentElement.lang,
    ),
  );
  const [snippetIndex, setSnippetIndex] = useState(0);
  const [snippetMenuDismissed, setSnippetMenuDismissed] = useState(false);
  const slashQuery = slashQueryOf(inputText);
  const snippetMatches =
    slashQuery === null ? [] : filterSnippets(snippets, slashQuery);
  const isSnippetMenuOpen =
    slashQuery !== null && !snippetMenuDismissed && !isMemberPickerOpen;
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const memberPickerRef = useRef<HTMLDivElement>(null);
  const sessionIdRef = useRef(sessionId);
  const submissionIdRef = useRef(0);
  sessionIdRef.current = sessionId;

  const setDraft = useCallback(
    (nextText: string) => {
      setInputText(nextText);
      if (nextText.length > 0) {
        sessionDraftCache.set(sessionId, nextText);
      } else {
        sessionDraftCache.delete(sessionId);
      }
    },
    [sessionId],
  );

  useEffect(() => {
    submissionIdRef.current += 1;
    setInputText(sessionDraftCache.get(sessionId) ?? '');
    setFiles([]);
    setIsSubmitting(false);
    setIsMemberPickerOpen(false);
    setActiveMemberPickerIndex(0);
  }, [sessionId]);

  useEffect(() => {
    resizeChatTextarea(textareaRef.current);
  }, [inputText]);

  useEffect(() => {
    if (focusRequestKey <= 0) return;
    textareaRef.current?.focus();
  }, [focusRequestKey]);

  const prefillKey = prefill?.key;
  const prefillText = prefill?.text;
  useEffect(() => {
    if (!prefillKey || !prefillText) return;
    setInputText((current) => {
      const next = current.startsWith(prefillText)
        ? current
        : `${prefillText}${current.trimStart()}`;
      if (next) sessionDraftCache.set(sessionIdRef.current, next);
      return next;
    });
    const textarea = textareaRef.current;
    if (textarea) {
      textarea.focus();
      requestAnimationFrame(() => {
        textarea.setSelectionRange(textarea.value.length, textarea.value.length);
      });
    }
  }, [prefillKey, prefillText]);

  useEffect(() => {
    if (inputMode === 'workflow') setIsMemberPickerOpen(false);
  }, [inputMode]);

  useEffect(() => {
    if (!isMemberPickerOpen) return;

    const handlePointerDownOutside = (event: PointerEvent) => {
      const target = event.target;
      if (
        target instanceof Node &&
        !memberPickerRef.current?.contains(target)
      ) {
        setIsMemberPickerOpen(false);
      }
    };

    document.addEventListener('pointerdown', handlePointerDownOutside);
    return () =>
      document.removeEventListener('pointerdown', handlePointerDownOutside);
  }, [isMemberPickerOpen]);

  useEffect(() => {
    if (activeMemberPickerIndex >= pickerMembers.length) {
      setActiveMemberPickerIndex(Math.max(0, pickerMembers.length - 1));
    }
  }, [activeMemberPickerIndex, pickerMembers.length]);

  const applyChatInputPrefill = useCallback(
    (detail: ChatInputPrefillDetail) => {
      if (!detail || detail.sessionId !== sessionId) return false;

      setDraft(detail.text);
      setFiles([]);
      setIsMemberPickerOpen(false);
      setActiveMemberPickerIndex(0);
      onCancelQuote();

      const focusComposer = () => {
        if (detail.mode) onInputModeChange(detail.mode);
        textareaRef.current?.focus();
        textareaRef.current?.setSelectionRange(
          detail.text.length,
          detail.text.length,
        );
        resizeChatTextarea(textareaRef.current);
        clearChatInputPrefill(detail.sessionId);
      };

      if (typeof window.requestAnimationFrame === 'function') {
        window.requestAnimationFrame(focusComposer);
      } else {
        focusComposer();
      }
      return true;
    },
    [onCancelQuote, onInputModeChange, sessionId, setDraft],
  );

  useEffect(() => {
    const pending = readChatInputPrefill(sessionId);
    if (pending) applyChatInputPrefill(pending);
  }, [applyChatInputPrefill, sessionId]);

  useEffect(() => {
    const handleChatInputPrefill = (event: Event) => {
      applyChatInputPrefill(
        (event as CustomEvent<ChatInputPrefillDetail>).detail,
      );
    };
    window.addEventListener(CHAT_INPUT_PREFILL_EVENT, handleChatInputPrefill);
    return () =>
      window.removeEventListener(
        CHAT_INPUT_PREFILL_EVENT,
        handleChatInputPrefill,
      );
  }, [applyChatInputPrefill]);

  const toggleInputMode = useCallback(() => {
    onInputModeChange(inputMode === 'workflow' ? 'free' : 'workflow');
  }, [inputMode, onInputModeChange]);

  useShortcutScope('chat-composer', {
    active: Boolean(sessionId),
    rootRef: textareaRef,
  });
  useCommandHandler('session.plan-mode.toggle', {
    scope: 'focused-component',
    enabled: Boolean(sessionId),
    allowInEditable: true,
    ownsEventTarget: (target) => target === textareaRef.current,
    execute: toggleInputMode,
  });

  const addFiles = (incoming: FileList | File[]) => {
    if (!apiAvailable) {
      onShowToast(t('attachment.requiresApi'));
      return;
    }

    const list = Array.from(incoming);
    if (list.length === 0) return;
    const allowedFiles = list.filter((file) => isAllowedAttachment(file));
    const rejectedCount = list.length - allowedFiles.length;
    if (rejectedCount > 0) {
      onShowToast(t('attachment.unsupported', { count: rejectedCount }));
    }
    if (allowedFiles.length === 0) return;

    setFiles((current) => {
      const existing = new Set(current.map(attachmentIdentity));
      const next = [...current];
      for (const file of allowedFiles) {
        const identity = attachmentIdentity(file);
        if (!existing.has(identity)) {
          existing.add(identity);
          next.push(file);
        }
      }
      return next;
    });
  };

  const insertMemberMention = (member: Member) => {
    const handle = member.name.startsWith('@') ? member.name : `@${member.name}`;
    const input = textareaRef.current;
    const currentValue = input?.value ?? inputText;
    const cursorStart = input?.selectionStart ?? currentValue.length;
    const cursorEnd = input?.selectionEnd ?? cursorStart;
    const { value: nextValue, cursor: nextCursor } = insertMentionText(
      currentValue,
      cursorStart,
      cursorEnd,
      handle,
    );

    setDraft(nextValue);
    setIsMemberPickerOpen(false);
    setActiveMemberPickerIndex(0);

    const restoreCursor = () => {
      textareaRef.current?.focus();
      textareaRef.current?.setSelectionRange(nextCursor, nextCursor);
    };
    if (typeof window.requestAnimationFrame === 'function') {
      window.requestAnimationFrame(restoreCursor);
    } else {
      restoreCursor();
    }
  };

  const applySnippet = (snippet: PromptSnippet) => {
    setDraft(snippet.body);
    setSnippetIndex(0);
    requestAnimationFrame(() => {
      const textarea = textareaRef.current;
      if (!textarea) return;
      textarea.focus();
      textarea.setSelectionRange(textarea.value.length, textarea.value.length);
      resizeChatTextarea(textarea);
    });
  };

  const submit = async () => {
    if (isSubmitting || (!inputText.trim() && files.length === 0)) return;
    // `/save name text` keeps a template instead of sending anything.
    const saved = parseSaveCommand(inputText);
    if (saved) {
      setSnippets((current) => saveSnippet(current, saved.name, saved.body));
      setDraft('');
      onShowToast(t('snippet.saved', { name: saved.name }));
      return;
    }
    const submittedSessionId = sessionId;
    const submissionId = submissionIdRef.current + 1;
    submissionIdRef.current = submissionId;
    setIsSubmitting(true);
    try {
      const result = await onSubmit({
        sessionId,
        text: inputText,
        files: [...files],
        quotedMessageId: quotedMessage?.id,
        inputMode,
      });
      if (
        result !== 'accepted' ||
        submittedSessionId !== sessionIdRef.current
      ) {
        return;
      }
      setDraft('');
      setFiles([]);
      onCancelQuote();
    } finally {
      if (submissionId === submissionIdRef.current) setIsSubmitting(false);
    }
  };

  const handleKeyDown = (event: React.KeyboardEvent<HTMLTextAreaElement>) => {
    // Enter while choosing an IME candidate picks the word, nothing more.
    if (isImeComposingKey(event)) return;
    if (event.key === 'Tab' && event.shiftKey) return;
    if (preventTabFocusChange(event)) return;

    if (isSnippetMenuOpen && snippetMatches.length > 0) {
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        event.preventDefault();
        const step = event.key === 'ArrowDown' ? 1 : -1;
        setSnippetIndex(
          (current) =>
            (current + step + snippetMatches.length) % snippetMatches.length,
        );
        return;
      }
      if ((event.key === 'Enter' && !event.shiftKey) || event.key === 'Tab') {
        event.preventDefault();
        const snippet = snippetMatches[snippetIndex] ?? snippetMatches[0];
        if (snippet) applySnippet(snippet);
        return;
      }
    }
    if (isSnippetMenuOpen && event.key === 'Escape') {
      event.preventDefault();
      setSnippetMenuDismissed(true);
      return;
    }

    if (isMemberPickerOpen) {
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        setActiveMemberPickerIndex((current) =>
          pickerMembers.length === 0 ? 0 : (current + 1) % pickerMembers.length,
        );
        return;
      }
      if (event.key === 'ArrowUp') {
        event.preventDefault();
        setActiveMemberPickerIndex((current) =>
          pickerMembers.length === 0
            ? 0
            : (current - 1 + pickerMembers.length) % pickerMembers.length,
        );
        return;
      }
      if (event.key === 'Enter' && !event.shiftKey) {
        event.preventDefault();
        const member =
          pickerMembers[activeMemberPickerIndex] ?? pickerMembers[0];
        if (member) insertMemberMention(member);
        else setIsMemberPickerOpen(false);
        return;
      }
      if (event.key === 'Escape') {
        event.preventDefault();
        setIsMemberPickerOpen(false);
        return;
      }
    }

    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      void submit();
    }
  };

  const isPlanMode = inputMode === 'workflow';
  const canSend =
    (Boolean(inputText.trim()) || files.length > 0) && !isSubmitting;
  const freeModePlaceholder = t('discussPlaceholder', {
    agent: mainAgentName,
  });

  return (
    <div className="shrink-0 pt-4 pb-0">
      {quotedMessage && (
        <div className="mb-2 flex items-start gap-2 rounded-md border border-[var(--hairline)] bg-[var(--surface-1)] px-3 py-2 text-[11px] text-[var(--ink-muted)]">
          <Quote className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--ink-tertiary)]" />
          <div className="min-w-0 flex-1">
            <div className="truncate font-semibold text-[var(--ink)]">
              {t('message.quotePrefix', { sender: quotedMessage.sender })}
            </div>
            <div className="truncate font-mono text-[10px] text-[var(--ink-tertiary)]">
              {quotedMessage.summary}
            </div>
          </div>
          <button
            type="button"
            onClick={onCancelQuote}
            className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-[var(--ink-tertiary)] transition hover:bg-[var(--surface-3)] hover:text-[var(--ink)]"
            title={t('message.dismissQuote')}
            aria-label={t('message.dismissQuote')}
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      )}

      {files.length > 0 && (
        <div className="mb-2 flex flex-wrap gap-2">
          {files.map((file, index) => {
            const AttachmentIcon = isImageAttachment(file)
              ? ImageIcon
              : FileText;
            return (
              <div
                key={`${attachmentIdentity(file)}:${index}`}
                className="flex max-w-full items-center gap-2 rounded-md border border-[var(--hairline)] bg-[var(--surface-1)] px-3 py-2 text-[11px] text-[var(--ink-muted)]"
              >
                <AttachmentIcon className="h-3.5 w-3.5 shrink-0 text-[var(--ink-tertiary)]" />
                <span
                  className="max-w-[180px] truncate font-medium text-[var(--ink)]"
                  title={file.name}
                >
                  {file.name}
                </span>
                <span className="shrink-0 font-mono text-[10px] text-[var(--ink-tertiary)]">
                  {formatFileSize(file.size)}
                </span>
                <button
                  type="button"
                  onClick={() =>
                    setFiles((current) =>
                      current.filter((_, itemIndex) => itemIndex !== index),
                    )
                  }
                  className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-[var(--ink-tertiary)] transition hover:bg-[var(--surface-3)] hover:text-[var(--ink)]"
                  title={t('attachment.remove')}
                  aria-label={t('attachment.remove')}
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>
            );
          })}
        </div>
      )}

      <div
        onClick={() => textareaRef.current?.focus()}
        className={`relative rounded-md border border-[var(--hairline-strong)] bg-[var(--surface-1)] focus-within:border-[var(--primary)] p-3.5 transition-all flex flex-col gap-3 min-h-[95px] ${
          isPlanMode ? 'plan-mode-input-active' : ''
        }`}
      >
        {isSnippetMenuOpen && (
          <div
            role="listbox"
            className="paper-snippet-menu absolute bottom-full left-0 z-20 mb-2 w-72 rounded-lg border border-[var(--hairline-strong)] bg-[var(--surface-3)] p-1"
            onClick={(event) => event.stopPropagation()}
          >
            <div className="px-2 py-1.5 text-[9px] font-semibold uppercase tracking-wider text-[var(--ink-tertiary)]">
              {t('snippet.title')}
            </div>
            {snippetMatches.length === 0 ? (
              <div className="px-2 py-1.5 text-[10px] text-[var(--ink-tertiary)]">
                {t('snippet.none')}
              </div>
            ) : (
              snippetMatches.map((snippet, index) => (
                <div
                  key={snippet.name}
                  role="option"
                  aria-selected={index === snippetIndex}
                  onMouseEnter={() => setSnippetIndex(index)}
                  onClick={() => applySnippet(snippet)}
                  className={`group/snippet flex cursor-pointer items-start gap-2 rounded-md px-2 py-1.5 ${
                    index === snippetIndex
                      ? 'bg-[color-mix(in_srgb,var(--primary)_24%,var(--surface-3))]'
                      : 'hover:bg-[color-mix(in_srgb,var(--primary)_12%,var(--surface-3))]'
                  }`}
                >
                  <span className="shrink-0 font-mono text-[11px] font-semibold text-[var(--ink)]">
                    /{snippet.name}
                  </span>
                  <span className="min-w-0 flex-1 truncate text-[10px] text-[var(--ink-tertiary)]">
                    {snippet.body}
                  </span>
                  <button
                    type="button"
                    className="shrink-0 rounded px-1 text-[10px] text-[var(--ink-tertiary)] opacity-0 hover:text-[var(--ink)] group-hover/snippet:opacity-100"
                    title={t('snippet.delete')}
                    aria-label={t('snippet.delete')}
                    onClick={(event) => {
                      event.stopPropagation();
                      setSnippets((current) => deleteSnippet(current, snippet.name));
                    }}
                  >
                    <X className="h-3 w-3" />
                  </button>
                </div>
              ))
            )}
            <div className="border-t border-[var(--hairline)] px-2 pt-1.5 pb-1 text-[10px] text-[var(--ink-tertiary)]">
              {t('snippet.saveHint')}
            </div>
          </div>
        )}
        <input
          ref={fileInputRef}
          type="file"
          multiple
          className="hidden"
          accept={CHAT_ATTACHMENT_ACCEPT}
          onChange={(event) => {
            if (event.target.files) addFiles(event.target.files);
            event.target.value = '';
          }}
        />
        <textarea
          ref={textareaRef}
          tabIndex={-1}
          rows={1}
          className="w-full bg-transparent resize-none border-none text-[16px] leading-6 text-[var(--ink)] outline-none placeholder:text-[var(--ink-tertiary)] select-text overflow-y-auto md:text-[13px] md:leading-normal"
          style={{
            minHeight: CHAT_INPUT_MIN_HEIGHT,
            maxHeight: CHAT_INPUT_MAX_HEIGHT,
          }}
          value={inputText}
          onChange={(event) => {
            const nextValue = event.target.value;
            const cursor = event.target.selectionStart ?? nextValue.length;
            setDraft(nextValue);
            resizeChatTextarea(event.target);
            setSnippetMenuDismissed(false);
            setSnippetIndex(0);
            // Follow the `@` word at the cursor; close once it ends or names
            // no member (such as @all), so Enter sends instead of inserting
            // the first member.
            const query = mentionQueryAt(nextValue, cursor);
            if (
              query !== null &&
              (query === '' || filterMentionMembers(members, query).length > 0)
            ) {
              setMentionQuery(query);
              setIsMemberPickerOpen(true);
              setActiveMemberPickerIndex(0);
            } else if (isMemberPickerOpen && mentionQuery !== null) {
              setIsMemberPickerOpen(false);
              setMentionQuery(null);
            }
          }}
          onKeyDown={handleKeyDown}
          onPaste={(event) => {
            const pastedFiles = getClipboardFiles(event.clipboardData);
            if (pastedFiles.length === 0) return;
            event.preventDefault();
            addFiles(pastedFiles);
          }}
          onClick={(event) => event.stopPropagation()}
          placeholder={
            isPlanMode
              ? t('planModePlaceholder', { agent: mainAgentName })
              : freeModePlaceholder
          }
        />

        <div className="flex flex-wrap items-center justify-between pt-1 shrink-0 gap-2 select-none">
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={(event) => {
                event.stopPropagation();
                if (!apiAvailable) {
                  onShowToast(t('attachment.requiresApi'));
                  return;
                }
                fileInputRef.current?.click();
              }}
              disabled={isSubmitting}
              className="p-1 rounded-full hover:bg-[var(--surface-3)] text-[var(--ink-subtle)] hover:text-[var(--ink)] transition-colors cursor-pointer"
              title={t('uploadFile')}
              aria-label={t('uploadFile')}
            >
              {files.length > 0 ? (
                <Paperclip className="h-4 w-4" />
              ) : (
                <Plus className="h-4 w-4" />
              )}
            </button>

            <CommandTooltip commandId="session.plan-mode.toggle">
              <div
                className="flex items-center rounded-lg bg-[var(--surface-3)] p-0.5 text-[12px] font-medium"
                role="radiogroup"
                aria-label={t('planMode')}
                onClick={(event) => event.stopPropagation()}
              >
                {([
                  ['free', t('composerChatMode'), MessageCircle],
                  ['workflow', t('composerWorkMode'), GitBranch],
                ] as const).map(([mode, label, Icon]) => {
                  const active = mode === 'workflow' ? isPlanMode : !isPlanMode;
                  return (
                    <button
                      key={mode}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      onClick={() => {
                        if (!active) toggleInputMode();
                      }}
                      title={mode === 'workflow' ? t('switchToPlanMode') : t('switchToChatMode')}
                      className={`plan-mode-toggle flex h-7 items-center gap-1 rounded-md px-2.5 transition cursor-pointer ${
                        active
                          ? mode === 'workflow'
                            ? 'plan-mode-toggle-active bg-[var(--primary)] text-[var(--on-primary)]'
                            : 'bg-[var(--surface-1)] text-[var(--ink)] shadow-sm'
                          : 'text-[var(--ink-muted)] hover:text-[var(--ink)]'
                      }`}
                    >
                      <Icon className="h-3.5 w-3.5" />
                      <span>{label}</span>
                    </button>
                  );
                })}
              </div>
            </CommandTooltip>
          </div>

          <div className="flex items-center gap-2">
            {isPlanMode ? (
              <div
                className="flex max-w-[180px] items-center gap-1.5 rounded-md border border-[var(--hairline)] bg-[var(--surface-2)] px-2 py-1 font-mono text-[11px] font-medium text-[var(--ink-muted)]"
                title={t('fixedMainAgentMention', { agent: mainAgentName })}
                aria-label={t('fixedMainAgentMention', {
                  agent: mainAgentName,
                })}
              >
                <span className="truncate">{mainAgentName}</span>
                <Lock className="h-3 w-3 shrink-0 opacity-70" />
              </div>
            ) : (
              <div ref={memberPickerRef} className="relative">
                <button
                  type="button"
                  onClick={(event) => {
                    event.stopPropagation();
                    setMentionQuery(null);
                    setIsMemberPickerOpen((current) => !current);
                  }}
                  className="flex items-center gap-1.5 bg-[var(--surface-2)] border border-[var(--hairline)] px-2 py-1 rounded-md text-[11px] text-[var(--ink-muted)] font-mono hover:bg-[var(--surface-3)] cursor-pointer"
                  title={t('inThisSession')}
                >
                  <AtSign className="h-3.5 w-3.5 text-[var(--ink-tertiary)]" />
                  <ChevronDown className="h-3 w-3 text-[var(--ink-tertiary)]" />
                </button>

                {isMemberPickerOpen && (
                  <div className="absolute bottom-full right-0 mb-2 w-56 rounded-lg border border-[var(--hairline-strong)] bg-[var(--surface-3)] p-1 z-20">
                    <div className="px-2 py-1.5 text-[9px] font-semibold uppercase tracking-wider text-[var(--ink-tertiary)]">
                      {t('inThisSession')}
                    </div>
                    <ResourceStateNotice
                      resource={membersAsync}
                      labels={{
                        loading: t('resource.members.loading'),
                        empty: t('resource.members.empty'),
                        error: t('resource.members.error'),
                        fallback: t('resource.members.fallback'),
                      }}
                      onRetry={onRetryMembers}
                      compact
                      className="mb-1"
                    />
                    {pickerMembers.length === 0 ? (
                      <div className="px-2 py-2 text-[10px] text-[var(--ink-tertiary)]">
                        {t('noSessionMembers')}
                      </div>
                    ) : (
                      pickerMembers.map((member, index) => (
                        <button
                          key={member.id}
                          type="button"
                          aria-selected={index === activeMemberPickerIndex}
                          onMouseEnter={() => setActiveMemberPickerIndex(index)}
                          onClick={(event) => {
                            event.stopPropagation();
                            insertMemberMention(member);
                          }}
                          className={`w-full flex items-center gap-2 rounded-md px-2 py-1.5 text-left cursor-pointer ${
                            index === activeMemberPickerIndex
                              ? 'bg-[color-mix(in_srgb,var(--primary)_24%,var(--surface-3))] ring-1 ring-inset ring-[color-mix(in_srgb,var(--primary)_48%,transparent)]'
                              : 'hover:bg-[color-mix(in_srgb,var(--primary)_12%,var(--surface-3))]'
                          }`}
                        >
                          <span className="h-5 w-5 rounded-full bg-[var(--mono-bg)] border border-[var(--mono-border)] flex items-center justify-center text-[8px] font-mono font-semibold text-[var(--ink-muted)]">
                            {member.avatar}
                          </span>
                          <span className="min-w-0 flex-1">
                            <span className="block truncate text-[11px] font-semibold text-[var(--ink)]">
                              {member.name}
                            </span>
                            <span className="block truncate text-[9px] font-mono text-[var(--ink-tertiary)]">
                              {member.roleDetail}
                            </span>
                          </span>
                        </button>
                      ))
                    )}
                  </div>
                )}
              </div>
            )}

            <button
              type="button"
              onClick={() => onShowToast(t('toast.voiceReady'))}
              className="p-1 rounded-full hover:bg-[var(--surface-2)] text-[var(--ink-subtle)] hover:text-[var(--ink)] transition-colors cursor-pointer"
              title={t('voiceInput')}
            >
              <Mic className="h-4 w-4" />
            </button>

            <button
              type="button"
              onClick={() => void submit()}
              disabled={!canSend}
              className={`p-1.5 rounded-full transition-all flex items-center justify-center shrink-0 ${
                canSend
                  ? 'bg-[var(--primary)] text-white hover:opacity-95 cursor-pointer hover:scale-105'
                  : 'bg-[var(--surface-3)] text-[var(--ink-tertiary)] cursor-not-allowed'
              }`}
              title={isSubmitting ? t('attachment.uploading') : undefined}
            >
              <ArrowUp className="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};

export const ChatComposer = memo(ChatComposerComponent);
