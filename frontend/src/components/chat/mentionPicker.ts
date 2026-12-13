/**
 * Pure helpers for the composer's `@` member picker. Kept free of React and
 * stylesheet imports so plain Node can test them.
 */

/**
 * The handle being typed at the cursor, without its `@` ('' right after `@`),
 * or null when the cursor is not in an `@` word.
 */
export const mentionQueryAt = (value: string, cursor: number): string | null =>
  value.slice(0, cursor).match(/(?:^|\s)@([\p{L}\p{N}_-]*)$/u)?.[1] ?? null;

/**
 * Handles that address every member (`@all`, `@全體` …), as the server reads
 * them in `chat_runner/routing.rs`. Typing one exactly must not open the
 * picker, so Enter sends the broadcast instead of completing a member such
 * as `@allison`.
 */
const BROADCAST_HANDLES = new Set(['all', 'everyone', '所有人', '大家', '全体', '全體']);

export const isBroadcastHandle = (query: string): boolean =>
  BROADCAST_HANDLES.has(query.toLowerCase());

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
