/**
 * The overview of a chat: what each member concluded, newest first, and
 * which files the members reported changing. Built from the session's work
 * items, which the protocol records every round (`artifact`, `conclusion`).
 */
export interface OverviewWorkItem {
  id: string;
  session_agent_id: string;
  item_type: 'artifact' | 'conclusion' | string;
  content: string;
  created_at: string;
}

export interface OverviewConclusion {
  id: string;
  memberId: string;
  at: string;
  text: string;
}

export interface OverviewFile {
  path: string;
  /** How many rounds reported it. */
  count: number;
  lastAt: string;
  /** Members who reported it, most recent first. */
  memberIds: string[];
}

/** An artifact's paths: a JSON array of strings, or one path per line. */
export const artifactPaths = (content: string): string[] => {
  const trimmed = content.trim();
  if (!trimmed) return [];
  if (trimmed.startsWith('[')) {
    try {
      const parsed: unknown = JSON.parse(trimmed);
      if (Array.isArray(parsed)) {
        return parsed
          .filter((item): item is string => typeof item === 'string')
          .map((item) => item.trim())
          .filter(Boolean);
      }
    } catch {
      // Not JSON: read it as lines.
    }
  }
  return trimmed
    .split('\n')
    .map((line) => line.replace(/^[-*]\s+/, '').trim())
    .filter(Boolean);
};

export const summarizeWorkItems = (
  items: readonly OverviewWorkItem[],
  maxConclusions = 30,
): { conclusions: OverviewConclusion[]; files: OverviewFile[] } => {
  const newestFirst = [...items].sort((a, b) =>
    b.created_at.localeCompare(a.created_at),
  );
  const conclusions = newestFirst
    .filter((item) => item.item_type === 'conclusion' && item.content.trim())
    .slice(0, maxConclusions)
    .map((item) => ({
      id: item.id,
      memberId: item.session_agent_id,
      at: item.created_at,
      text: item.content.trim(),
    }));

  const files = new Map<string, OverviewFile>();
  for (const item of newestFirst) {
    if (item.item_type !== 'artifact') continue;
    for (const path of new Set(artifactPaths(item.content))) {
      const entry = files.get(path);
      if (entry) {
        entry.count += 1;
        if (!entry.memberIds.includes(item.session_agent_id)) {
          entry.memberIds.push(item.session_agent_id);
        }
      } else {
        files.set(path, {
          path,
          count: 1,
          lastAt: item.created_at,
          memberIds: [item.session_agent_id],
        });
      }
    }
  }
  return { conclusions, files: [...files.values()] };
};
