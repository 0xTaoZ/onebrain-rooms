import { useCallback, useSyncExternalStore } from 'react';

/**
 * "Clear screen" for a chat: hide the messages so far without deleting
 * anything. Members keep their context and the messages stay searchable; this
 * only decides what the message list shows. Kept per session in localStorage.
 */
const STORAGE_KEY = 'onebrain-chat-cleared-at';

type ClearedAtMap = Record<string, string>;

const listeners = new Set<() => void>();

const readMap = (): ClearedAtMap => {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : {};
    return parsed && typeof parsed === 'object' ? (parsed as ClearedAtMap) : {};
  } catch {
    return {};
  }
};

export const getChatClearedAt = (sessionId: string): string | null =>
  readMap()[sessionId] ?? null;

export const setChatClearedAt = (sessionId: string, clearedAt: string | null) => {
  const map = readMap();
  if (clearedAt) map[sessionId] = clearedAt;
  else delete map[sessionId];
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(map));
  } catch {
    // Storage may be disabled; the screen just is not cleared.
  }
  listeners.forEach((listener) => listener());
};

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => listeners.delete(listener);
};

export interface ClearableMessage {
  createdAt?: string;
  isAgentRunning?: boolean;
  isThinking?: boolean;
}

const timeOf = (value: string | undefined): number | null => {
  if (!value) return null;
  const time = Date.parse(value);
  return Number.isNaN(time) ? null : time;
};

/**
 * The point to clear up to: the newest message that has finished. The
 * server's time is used rather than the clock here, so a skewed clock cannot
 * hide a reply that arrives next. Null when there is nothing to clear.
 */
export const chatClearPoint = (messages: readonly ClearableMessage[]): string | null => {
  let newest: { time: number; value: string } | null = null;
  for (const message of messages) {
    if (message.isAgentRunning || message.isThinking) continue;
    const time = timeOf(message.createdAt);
    if (time !== null && message.createdAt && (!newest || time > newest.time)) {
      newest = { time, value: message.createdAt };
    }
  }
  return newest?.value ?? null;
};

/**
 * Split messages into those still shown and the number hidden by a clear.
 * Messages after the clear point, messages without a time (just sent here)
 * and replies still running always stay visible.
 */
export const applyChatClear = <M extends ClearableMessage>(
  messages: readonly M[],
  clearedAt: string | null,
): { visible: M[]; hiddenCount: number } => {
  const cutoff = timeOf(clearedAt ?? undefined);
  if (cutoff === null) return { visible: [...messages], hiddenCount: 0 };
  const visible = messages.filter((message) => {
    if (message.isAgentRunning || message.isThinking) return true;
    const time = timeOf(message.createdAt);
    return time === null || time > cutoff;
  });
  return { visible, hiddenCount: messages.length - visible.length };
};

/** The clear point for a session, kept in step across components. */
export const useChatClearedAt = (sessionId: string | null | undefined) => {
  const clearedAt = useSyncExternalStore(
    subscribe,
    () => (sessionId ? getChatClearedAt(sessionId) : null),
    () => null,
  );
  const setClearedAt = useCallback(
    (value: string | null) => {
      if (sessionId) setChatClearedAt(sessionId, value);
    },
    [sessionId],
  );
  return [clearedAt, setClearedAt] as const;
};
