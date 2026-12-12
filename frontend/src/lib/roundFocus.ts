/**
 * "Only this round": a question and everything that answers it. Replies name
 * the message that started them (`sourceMessageId`), and members who pass
 * work on reply to each other's messages, so the round is the question plus
 * every message that traces back to it.
 */
export interface RoundMessage {
  id: string;
  sourceMessageId?: string;
}

export const roundMessages = <M extends RoundMessage>(
  messages: readonly M[],
  rootId: string,
): M[] => {
  const inRound = new Set([rootId]);
  // Replies come after what they answer, so one pass in order finds most of
  // the round; repeat until nothing new joins, for any out of order.
  let grew = true;
  while (grew) {
    grew = false;
    for (const message of messages) {
      if (
        !inRound.has(message.id) &&
        message.sourceMessageId &&
        inRound.has(message.sourceMessageId)
      ) {
        inRound.add(message.id);
        grew = true;
      }
    }
  }
  return messages.filter((message) => inRound.has(message.id));
};

/** Ids of messages that have at least one reply, to offer the round view on. */
export const messagesWithReplies = (messages: readonly RoundMessage[]): Set<string> =>
  new Set(
    messages
      .map((message) => message.sourceMessageId)
      .filter((id): id is string => Boolean(id)),
  );
