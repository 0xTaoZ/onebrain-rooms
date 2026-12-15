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
/**
 * Runs whose stream this connection has seen from the start (their
 * `agent_run_started` arrived). Deltas of any other run are ignored: after a
 * reconnect or a session switch the stream resumes mid-reply with no replay,
 * and stitching the rest onto what came before drops words silently
 * ("正式回答" shown as "正答"). Those runs fall back to activity lines.
 */
const followedRuns = new Set<string>();
const listeners = new Set<() => void>();
const notify = () => listeners.forEach((listener) => listener());

export const isAgentDeltaEvent = (event: { type: string }): event is AgentDeltaEvent =>
  event.type === 'agent_delta';

/** A run started on this connection: its deltas can be stitched together. */
export const followLiveReply = (runId: string) => {
  followedRuns.add(runId);
  while (followedRuns.size > MAX_RUNS * 4) {
    const oldest = followedRuns.values().next().value;
    if (oldest === undefined) break;
    followedRuns.delete(oldest);
  }
};

/** The stream (re)connected: what was gathered may have gaps, so drop it. */
export const resetLiveReplies = () => {
  followedRuns.clear();
  if (texts.size === 0) return;
  texts.clear();
  notify();
};

export const applyAgentDelta = (event: AgentDeltaEvent) => {
  if (event.stream_type !== 'assistant' || !event.content) return;
  if (!followedRuns.has(event.run_id)) return;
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
  followedRuns.delete(runId);
  if (texts.delete(runId)) notify();
};

export const getLiveReplyText = (runId: string | undefined) =>
  (runId && texts.get(runId)) || '';

/**
 * Where the protocol array starts in streamed text: at the start, after a
 * newline, or else right after narration (`I'll check.[{"type"...`). A quoted
 * array inside a JSON string has escaped quotes (`[{\"`), so it never matches.
 */
const PROTOCOL_OPENING = /(?:^|\n)\s*(?:```(?:json)?\s*)?\[\s*(?:\{|$)|\[\s*\{\s*"/g;

/** Index just past the `]` that closes the array at `start`, or -1 while it is open. */
const arrayEnd = (text: string, start: number): number => {
  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let i = start; i < text.length; i += 1) {
    const ch = text[i];
    if (inString) {
      if (escaped) escaped = false;
      else if (ch === '\\') escaped = true;
      else if (ch === '"') inString = false;
      continue;
    }
    if (ch === '"') inString = true;
    else if (ch === '[' || ch === '{') depth += 1;
    else if (ch === ']' || ch === '}') {
      depth -= 1;
      if (depth === 0) return i + 1;
    }
  }
  return -1;
};

/**
 * The send text so far of a streamed protocol reply; null if it is not one.
 * Narration may quote an example array before the reply, so a later array
 * that starts after a complete one wins over it, and a candidate that shows
 * nothing gives way to a later one. Arrays inside an open candidate belong
 * to it and are not tried. The backend's parse follows the same rule
 * (`last_separate_protocol_array`), so the kept reply is the one that streamed.
 */
export const liveStructuredReplyText = (text: string): string | null => {
  let found: string | null = null;
  let best: string | null = null;
  let candidateEnd = 0;
  for (const match of text.matchAll(PROTOCOL_OPENING)) {
    const start = text.indexOf('[', match.index);
    if (start < candidateEnd) continue;
    const reply = streamingStructuredReplyText(text.slice(start));
    if (reply) best = reply;
    found ??= reply;
    const end = arrayEnd(text, start);
    if (end < 0) break;
    candidateEnd = end;
  }
  return best ?? found;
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
