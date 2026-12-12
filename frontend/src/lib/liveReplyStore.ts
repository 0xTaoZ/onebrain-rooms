import { useSyncExternalStore } from 'react';
import { streamingStructuredReplyText } from './streamingReply';

/**
 * The assistant text of each running run, as the server streams it word by
 * word (`agent_delta` events). Activity lines only arrive a whole line at a
 * time, and a protocol reply keeps its send text on one line, so without
 * this a reply appeared in one go when its line ended. Kept apart from the
 * messages, which hold only the run id; dropped when the run ends.
 */
export interface AgentDeltaEvent {
  type: 'agent_delta';
  session_id: string;
  run_id: string;
  stream_type: 'assistant' | 'thinking' | 'error';
  content: string;
  /** False when `content` replaces the entry instead of extending it. */
  delta: boolean;
}

const MAX_RUNS = 16;
const texts = new Map<string, string>();
const listeners = new Set<() => void>();
const notify = () => listeners.forEach((listener) => listener());

export const isAgentDeltaEvent = (event: { type: string }): event is AgentDeltaEvent =>
  event.type === 'agent_delta';

export const applyAgentDelta = (event: AgentDeltaEvent) => {
  if (event.stream_type !== 'assistant' || !event.content) return;
  const previous = texts.get(event.run_id) ?? '';
  texts.delete(event.run_id);
  texts.set(event.run_id, event.delta ? previous + event.content : event.content);
  while (texts.size > MAX_RUNS) {
    const oldest = texts.keys().next().value;
    if (oldest === undefined) break;
    texts.delete(oldest);
  }
  notify();
};

export const clearLiveReply = (runId: string) => {
  if (texts.delete(runId)) notify();
};

export const getLiveReplyText = (runId: string | undefined) =>
  (runId && texts.get(runId)) || '';

/**
 * Where the protocol array starts in streamed text: at the start, after a
 * newline, or else right after narration (`I'll check.[{"type"...`). A quoted
 * array inside a JSON string has escaped quotes (`[{\"`), so it never matches.
 */
const PROTOCOL_OPENING = /(?:^|\n)\s*(?:```(?:json)?\s*)?\[\s*(?:\{|$)|\[\s*\{\s*"/;

/** The send text so far of a streamed protocol reply; null if it is not one. */
export const liveStructuredReplyText = (text: string): string | null => {
  const match = PROTOCOL_OPENING.exec(text);
  if (!match) return null;
  const start = text.indexOf('[', match.index);
  return streamingStructuredReplyText(text.slice(start));
};

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => listeners.delete(listener);
};

/** The live send text of a run, or null when there is none to show. */
export const useLiveReplyText = (runId: string | undefined, enabled: boolean) =>
  useSyncExternalStore(
    subscribe,
    () => (enabled && runId ? liveStructuredReplyText(getLiveReplyText(runId)) : null),
    () => null,
  );
