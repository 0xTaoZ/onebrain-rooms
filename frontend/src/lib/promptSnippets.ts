/**
 * Prompt templates for the composer: type `/` and a name to put a saved
 * prompt in the draft. `/save name text` stores one; the menu deletes them.
 * Kept per user in localStorage, so they follow every chat.
 */
export interface PromptSnippet {
  name: string;
  body: string;
}

const STORAGE_KEY = 'onebrain-prompt-snippets';

const DEFAULTS: Record<'zh-TW' | 'zh' | 'en', PromptSnippet[]> = {
  'zh-TW': [
    { name: 'review', body: '@all 請審查最近的修改與測試，回報問題和建議。' },
    { name: 'md', body: '把上面的建議整理記錄到 md 中。' },
    { name: 'package', body: '測試通過後打包，並保留舊版備份。' },
  ],
  zh: [
    { name: 'review', body: '@all 请审查最近的修改与测试，报告问题和建议。' },
    { name: 'md', body: '把上面的建议整理记录到 md 中。' },
    { name: 'package', body: '测试通过后打包，并保留旧版备份。' },
  ],
  en: [
    { name: 'review', body: '@all Please review the recent changes and tests, and report issues and suggestions.' },
    { name: 'md', body: 'Record the suggestions above in the md file.' },
    { name: 'package', body: 'Package once the tests pass, and keep a backup of the previous build.' },
  ],
};

const defaultsFor = (locale: string): PromptSnippet[] =>
  DEFAULTS[locale === 'zh-TW' ? 'zh-TW' : locale === 'zh' ? 'zh' : 'en'];

const isSnippetList = (value: unknown): value is PromptSnippet[] =>
  Array.isArray(value) &&
  value.every(
    (item) =>
      item &&
      typeof item === 'object' &&
      typeof (item as PromptSnippet).name === 'string' &&
      typeof (item as PromptSnippet).body === 'string',
  );

/** The saved templates; the defaults until the user changes any. */
export const loadSnippets = (locale: string): PromptSnippet[] => {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (raw) {
      const parsed: unknown = JSON.parse(raw);
      if (isSnippetList(parsed)) return parsed;
    }
  } catch {
    // Unreadable storage: fall back to the defaults.
  }
  return defaultsFor(locale);
};

const store = (snippets: PromptSnippet[]) => {
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(snippets));
  } catch {
    // Storage may be disabled; the change lasts until reload.
  }
};

/** Add or replace a template; returns the new list. */
export const saveSnippet = (
  snippets: readonly PromptSnippet[],
  name: string,
  body: string,
): PromptSnippet[] => {
  const next = [
    ...snippets.filter((snippet) => snippet.name !== name),
    { name, body },
  ].sort((a, b) => a.name.localeCompare(b.name));
  store(next);
  return next;
};

export const deleteSnippet = (
  snippets: readonly PromptSnippet[],
  name: string,
): PromptSnippet[] => {
  const next = snippets.filter((snippet) => snippet.name !== name);
  store(next);
  return next;
};

const NAME = '[\\p{L}\\p{N}_-]+';

/** The name typed after a leading `/`, while the draft is only that. */
export const slashQueryOf = (text: string): string | null => {
  const match = new RegExp(`^/(${NAME})?$`, 'u').exec(text);
  return match ? (match[1] ?? '') : null;
};

/** `/save name text...`: the template to store instead of sending. */
export const parseSaveCommand = (
  text: string,
): PromptSnippet | null => {
  const match = new RegExp(`^/save\\s+(${NAME})\\s+([\\s\\S]*\\S[\\s\\S]*)$`, 'u').exec(
    text.trim(),
  );
  return match ? { name: match[1], body: match[2].trim() } : null;
};

export const filterSnippets = (
  snippets: readonly PromptSnippet[],
  query: string,
): PromptSnippet[] => {
  const q = query.toLowerCase();
  return snippets.filter((snippet) => snippet.name.toLowerCase().startsWith(q));
};
