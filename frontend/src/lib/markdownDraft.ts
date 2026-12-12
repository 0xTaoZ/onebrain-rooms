/**
 * Collect chosen replies into one Markdown draft: each under its member's
 * name and time, with the question it answered, in chat order.
 */
export interface DraftMessage {
  id: string;
  sender: string;
  createdAt?: string;
  text: string;
  replyText?: string;
  sourceMessageId?: string;
}

const formatTime = (value: string | undefined): string => {
  if (!value) return '';
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return '';
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(
    date.getHours(),
  )}:${pad(date.getMinutes())}`;
};

const firstLine = (text: string, max = 80): string => {
  const line = text.trim().split('\n')[0] ?? '';
  return line.length > max ? `${line.slice(0, max)}…` : line;
};

export const buildMarkdownDraft = <M extends DraftMessage>(
  messages: readonly M[],
  pickedIds: ReadonlySet<string>,
  labels: { title: string; question: string },
): string => {
  const byId = new Map(messages.map((message) => [message.id, message]));
  const sections = messages
    .filter((message) => pickedIds.has(message.id))
    .map((message) => {
      const sender = message.sender.replace(/^@/, '');
      const time = formatTime(message.createdAt);
      const question = message.sourceMessageId
        ? byId.get(message.sourceMessageId)?.text
        : undefined;
      const body = (message.replyText ?? message.text).trim();
      return [
        `## ${sender}${time ? ` · ${time}` : ''}`,
        question ? `\n> ${labels.question}${firstLine(question)}` : '',
        `\n${body}`,
      ].join('');
    });
  return `# ${labels.title}\n\n${sections.join('\n\n---\n\n')}\n`;
};
