/**
 * When a member's reply is not valid protocol JSON, the runner posts an
 * "invalid reply, retrying" notice and runs the member again on the same
 * source message. Once that retry has replied, the notice only suggests
 * something is still wrong, so drop it from the list. A notice with no reply
 * after it (the retry still running, or failed) stays, and so does one whose
 * retries all failed and left only the raw text (`protocolRawFallback`).
 * A notice whose retry the user stopped (`protocolRetryWithdrawn`) announces
 * a retry that will not come, so it is dropped too.
 */
export interface RetryNoticeMessage {
  protocolRetryNotice?: boolean;
  protocolRetryWithdrawn?: boolean;
  protocolRawFallback?: boolean;
  sourceMessageId?: string;
  sessionAgentId?: string;
  sender?: string;
  isAgentRunning?: boolean;
  isThinking?: boolean;
}

const replier = (message: RetryNoticeMessage) =>
  message.sessionAgentId ?? message.sender ?? '';

export const hideRecoveredRetryNotices = <M extends RetryNoticeMessage>(
  messages: readonly M[],
): M[] => {
  const answered = new Set<string>();
  const kept: M[] = [];
  // Walk backwards so each notice knows whether a reply follows it.
  for (let index = messages.length - 1; index >= 0; index -= 1) {
    const message = messages[index];
    const key = message.sourceMessageId
      ? `${replier(message)}\u0000${message.sourceMessageId}`
      : null;
    if (message.protocolRetryNotice) {
      if (message.protocolRetryWithdrawn) continue;
      if (key && answered.has(key)) continue;
    } else if (
      key &&
      !message.isAgentRunning &&
      !message.isThinking &&
      !message.protocolRawFallback
    ) {
      answered.add(key);
    }
    kept.push(message);
  }
  return kept.reverse();
};
