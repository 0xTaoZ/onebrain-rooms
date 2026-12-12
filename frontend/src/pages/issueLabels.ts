/**
 * Issue label helpers shared by the Issue detail page and the create dialog.
 * Kept in their own module so IssueCreateDialog does not import IssueDetailPage
 * (which renders IssueCreateDialog) and the two files stay out of an import cycle.
 */

export type IssueDetailTranslator = (
  key: string,
  fallback: string,
  replacements?: Record<string, string | number>,
) => string;

export const COMMON_GITHUB_LABELS = [
  'bug',
  'feature',
  'enhancement',
  'documentation',
  'question',
  'help wanted',
  'good first issue',
] as const;

const labelColorByName: Record<string, string> = {
  bug: '#f25f67',
  feature: '#b987ff',
  enhancement: '#5aaef7',
  improvement: '#5aaef7',
  documentation: '#8ddfcb',
  question: '#f3c86b',
  'help wanted': '#f59fb7',
  'good first issue': '#7edc8f',
};

const labelDisplayKeysByName: Record<
  string,
  { key: string; fallback: string }
> = {
  bug: { key: 'issue.detail.labelBug', fallback: 'Bug' },
  feature: { key: 'issue.detail.labelFeature', fallback: 'Feature' },
  task: { key: 'issue.detail.labelTask', fallback: 'Task' },
  deploy: { key: 'issue.detail.labelDeploy', fallback: 'Deploy' },
  test: { key: 'issue.detail.labelTest', fallback: 'Test' },
  doc: { key: 'issue.detail.labelDocumentation', fallback: 'Documentation' },
  refactor: { key: 'issue.detail.labelRefactor', fallback: 'Refactor' },
  enhancement: {
    key: 'issue.detail.labelImprovement',
    fallback: 'Improvement',
  },
  improvement: {
    key: 'issue.detail.labelImprovement',
    fallback: 'Improvement',
  },
  documentation: {
    key: 'issue.detail.labelDocumentation',
    fallback: 'Documentation',
  },
  question: { key: 'issue.detail.labelQuestion', fallback: 'Question' },
  'help wanted': {
    key: 'issue.detail.labelHelpWanted',
    fallback: 'Help Wanted',
  },
  'good first issue': {
    key: 'issue.detail.labelGoodFirstIssue',
    fallback: 'Good First Issue',
  },
};

export function labelKey(label: string) {
  return label.trim().toLowerCase();
}

export function labelDisplayName(label: string, tr?: IssueDetailTranslator) {
  const normalized = labelKey(label);
  const displayConfig = labelDisplayKeysByName[normalized];
  if (displayConfig) {
    return tr
      ? tr(displayConfig.key, displayConfig.fallback)
      : displayConfig.fallback;
  }
  return label
    .trim()
    .split(/[\s_-]+/)
    .filter(Boolean)
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join(' ');
}

export function labelColor(label: string) {
  const normalized = labelKey(label);
  if (labelColorByName[normalized]) return labelColorByName[normalized];

  const palette = [
    '#f25f67',
    '#b987ff',
    '#5aaef7',
    '#8ddfcb',
    '#f3c86b',
    '#f59fb7',
    '#7edc8f',
  ];
  const hash = Array.from(normalized).reduce(
    (total, char) => total + char.charCodeAt(0),
    0,
  );
  return palette[hash % palette.length];
}
