// =============================================================================
// Reply text from a structured reply that is still streaming
// -----------------------------------------------------------------------------
// Members answer in the OpenTeams JSON-array protocol
// ([{"type":"send","to":"you","content":"..."}, ...]). Once the array is
// complete, parseStructuredAgentReply turns it into the reply body. While it
// streams the JSON is incomplete, so the raw text, with its brackets, keys and
// \n escapes, used to show until the run ended and then snap into place.
//
// This reads the incomplete array as far as it goes and returns what the
// finished reply will show: the `send` contents so far, unescaped, the last
// one possibly cut mid-sentence. Pure; safe to call on every render.
// =============================================================================

import { CONTENT_ALIASES } from './parseStructuredReply';

type PartialValue = { value: string; complete: boolean };
type PartialItem = Record<string, PartialValue>;

const ESCAPES: Record<string, string> = {
  '"': '"',
  '\\': '\\',
  '/': '/',
  b: '\b',
  f: '\f',
  n: '\n',
  r: '\r',
  t: '\t',
};

/** Read a JSON string starting after its opening quote. */
const readString = (text: string, start: number) => {
  let value = '';
  let i = start;
  while (i < text.length) {
    const char = text[i];
    if (char === '"') return { value, end: i + 1, complete: true };
    if (char === '\\') {
      const next = text[i + 1];
      if (next === undefined) break;
      if (next === 'u') {
        const hex = text.slice(i + 2, i + 6);
        if (hex.length < 4 || !/^[0-9a-fA-F]{4}$/.test(hex)) break;
        value += String.fromCharCode(parseInt(hex, 16));
        i += 6;
        continue;
      }
      value += ESCAPES[next] ?? next;
      i += 2;
      continue;
    }
    value += char;
    i += 1;
  }
  return { value, end: text.length, complete: false };
};

/** Skip a non-string value (number, literal, array, object); -1 if cut off. */
const skipValue = (text: string, start: number): number => {
  let depth = 0;
  let i = start;
  while (i < text.length) {
    const char = text[i];
    if (char === '"') {
      const string = readString(text, i + 1);
      if (!string.complete) return -1;
      i = string.end;
      continue;
    }
    if (char === '[' || char === '{') depth += 1;
    else if (char === ']' || char === '}') {
      if (depth === 0) return i;
      depth -= 1;
    } else if (char === ',' && depth === 0) return i;
    i += 1;
  }
  return -1;
};

const skipSpace = (text: string, start: number) => {
  let i = start;
  while (i < text.length && /\s/.test(text[i])) i += 1;
  return i;
};

/** Parse as many items of a JSON array as have arrived. */
const readPartialItems = (text: string, start: number): PartialItem[] => {
  const items: PartialItem[] = [];
  let i = start;
  for (;;) {
    i = skipSpace(text, i);
    if (text[i] === ',') i = skipSpace(text, i + 1);
    if (text[i] !== '{') return items;
    const item: PartialItem = {};
    items.push(item);
    i += 1;
    for (;;) {
      i = skipSpace(text, i);
      if (text[i] === ',') i = skipSpace(text, i + 1);
      if (text[i] === '}') {
        i += 1;
        break;
      }
      if (text[i] !== '"') return items;
      const key = readString(text, i + 1);
      if (!key.complete) return items;
      i = skipSpace(text, key.end);
      if (text[i] !== ':') return items;
      i = skipSpace(text, i + 1);
      if (i >= text.length) return items;
      if (text[i] === '"') {
        const value = readString(text, i + 1);
        item[key.value] = { value: value.value, complete: value.complete };
        if (!value.complete) return items;
        i = value.end;
      } else {
        const end = skipValue(text, i);
        if (end < 0) return items;
        i = end;
      }
    }
  }
};

/** An item's content: `content` when present, else the first alias the final parser takes. */
const contentOf = (item: PartialItem): PartialValue | undefined =>
  item.content ??
  CONTENT_ALIASES.map((key) => item[key]).find((value) => value !== undefined);

/**
 * Whether the text opens like a protocol reply: `[` then `{` or nothing yet,
 * optionally inside a ```json fence (or a fence still arriving).
 */
const PROTOCOL_START = /^\s*(?:`{1,3}(?:json)?\s*)?\[\s*(?:\{|$)/i;
/** A fence still arriving, before its `[`: show nothing rather than the raw text. */
const FENCE_ONLY = /^\s*`{1,3}(?:j(?:s(?:o(?:n)?)?)?)?\s*$/i;

/**
 * The visible reply of a structured reply still streaming: the `send`
 * contents so far, joined as the finished reply joins them. Null when the
 * text does not open like a protocol reply, so plain Markdown streams as is.
 * An empty string means it is a protocol reply with nothing to show yet.
 */
export const streamingStructuredReplyText = (text: string): string | null => {
  if (FENCE_ONLY.test(text) && text.trim().length > 0) return '';
  if (!PROTOCOL_START.test(text)) return null;
  const items = readPartialItems(text, text.indexOf('[') + 1);
  return items
    .filter((item) => item.type?.complete && item.type.value === 'send')
    .map((item) => contentOf(item)?.value ?? '')
    .filter((content) => content.trim().length > 0)
    .join('\n\n');
};

/** A line that can open a protocol reply: `[`, `[{...`, or a ```json fence. */
const PROTOCOL_OPENING_LINE = /^(?:`{3}(?:json)?\s*$|`{0,3}(?:json)?\s*\[\s*(?:\{|$))/i;

/**
 * The visible reply of a structured reply streaming as assistant activity
 * lines (split on newlines, trimmed). An agent may narrate before it writes
 * the reply, so read from the first line that opens a protocol array; a later
 * opening (a pretty-printed nested `[`) is tried only if that shows nothing.
 */
export const streamingStructuredReplyFromLines = (
  lines: readonly string[],
): string | null => {
  let found: string | null = null;
  for (let start = 0; start < lines.length; start += 1) {
    if (!PROTOCOL_OPENING_LINE.test(lines[start])) continue;
    const text = streamingStructuredReplyText(lines.slice(start).join('\n'));
    if (text) return text;
    found ??= text;
  }
  return found;
};
