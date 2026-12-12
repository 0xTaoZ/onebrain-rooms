//! Independent ("blind") rounds: when the user sends a message with
//! `meta.independent = true`, each member answers it without seeing what
//! the other members produced in that round, so later answers do not just
//! echo earlier ones. Everything from before the round stays visible.
//!
//! The round runs from the independent message until the user's next
//! message. Within it, anything another member wrote (replies, shared
//! records, work records, work items) is hidden, whichever run wrote it:
//! the first attempt, a protocol retry or a quota failover. Deciding by
//! member and time, rather than by run ids collected from finished replies,
//! also covers what a member records before its reply is saved.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use db::models::{
    chat_message::{ChatMessage, ChatSenderType},
    chat_work_item::ChatWorkItem,
};
use uuid::Uuid;

/// What one member must not see while answering in an independent round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BlindReviewScope {
    own_session_agent_id: Uuid,
    start: DateTime<Utc>,
    end: Option<DateTime<Utc>>,
    /// The user's message and the retry/failover stand-ins for it.
    round_message_ids: HashSet<Uuid>,
}

fn meta_uuid(meta: &serde_json::Value, path: &[&str]) -> Option<Uuid> {
    let mut value = meta;
    for key in path {
        value = value.get(key)?;
    }
    value.as_str().and_then(|id| Uuid::parse_str(id).ok())
}

fn is_independent_user_message(message: &ChatMessage) -> bool {
    message.sender_type == ChatSenderType::User
        && message
            .meta
            .0
            .get("independent")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
}

/// Follow a run's input back to the user's message it stands for. A protocol
/// retry reuses the id of the message it retries; a quota failover input is
/// a system notice naming the original in `quota_failover.original_message_id`.
fn round_root<'a>(
    messages: &'a [ChatMessage],
    source: &'a ChatMessage,
) -> Option<(&'a ChatMessage, HashSet<Uuid>)> {
    let mut ids = HashSet::from([source.id]);
    let mut current = messages
        .iter()
        .find(|message| message.id == source.id)
        .unwrap_or(source);
    for _ in 0..8 {
        if current.sender_type == ChatSenderType::User {
            return Some((current, ids));
        }
        let original = meta_uuid(&current.meta.0, &["quota_failover", "original_message_id"])?;
        ids.insert(original);
        current = messages.iter().find(|message| message.id == original)?;
    }
    None
}

/// Whether `source` could belong to an independent round: an independent
/// user message, or a system stand-in (retry or failover) for one. Lets
/// callers skip loading the whole history for ordinary messages.
pub(crate) fn may_be_independent(source: &ChatMessage) -> bool {
    is_independent_user_message(source) || source.sender_type == ChatSenderType::System
}

/// The scope for `own_session_agent_id` answering `source`, or `None` when
/// `source` does not belong to an independent round.
pub(crate) fn blind_review_scope(
    messages: &[ChatMessage],
    source: &ChatMessage,
    own_session_agent_id: Uuid,
) -> Option<BlindReviewScope> {
    let (root, round_message_ids) = round_root(messages, source)?;
    if !is_independent_user_message(root) {
        return None;
    }
    let end = messages
        .iter()
        .filter(|message| {
            message.sender_type == ChatSenderType::User && message.created_at > root.created_at
        })
        .map(|message| message.created_at)
        .min();
    Some(BlindReviewScope {
        own_session_agent_id,
        start: root.created_at,
        end,
        round_message_ids,
    })
}

impl BlindReviewScope {
    fn in_round(&self, at: DateTime<Utc>) -> bool {
        at >= self.start && self.end.is_none_or(|end| at < end)
    }

    fn other_member(&self, session_agent_id: Option<Uuid>) -> bool {
        session_agent_id.is_some_and(|id| id != self.own_session_agent_id)
    }

    pub(crate) fn hides_message(&self, message: &ChatMessage) -> bool {
        if message.sender_type != ChatSenderType::Agent {
            return false;
        }
        let sender = message
            .sender_session_agent_id
            .or_else(|| meta_uuid(&message.meta.0, &["session_agent_id"]));
        let answers_round = meta_uuid(&message.meta.0, &["source_message_id"])
            .is_some_and(|id| self.round_message_ids.contains(&id));
        self.other_member(sender) && (answers_round || self.in_round(message.created_at))
    }

    pub(crate) fn hides_work_item(&self, item: &ChatWorkItem) -> bool {
        self.other_member(Some(item.session_agent_id)) && self.in_round(item.created_at)
    }

    /// A shared-blackboard or work-record line, by its writer and time.
    pub(crate) fn hides_record(&self, entry: &serde_json::Value) -> bool {
        let writer = meta_uuid(entry, &["session_agent_id"]);
        let at = entry
            .get("created_at")
            .and_then(serde_json::Value::as_str)
            .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
            .map(|at| at.with_timezone(&Utc));
        self.other_member(writer) && at.is_some_and(|at| self.in_round(at))
    }

    pub(crate) fn filter_records_jsonl(&self, contents: &str) -> String {
        filter_jsonl_lines(contents, |entry| self.hides_record(entry))
    }

    /// History lines of messages in `hidden`; summaries and lines without a
    /// message id are kept.
    pub(crate) fn filter_history_jsonl(contents: &str, hidden: &HashSet<Uuid>) -> String {
        if hidden.is_empty() {
            return contents.to_string();
        }
        filter_jsonl_lines(contents, |entry| {
            meta_uuid(entry, &["message_id"]).is_some_and(|id| hidden.contains(&id))
        })
    }
}

fn filter_jsonl_lines(contents: &str, hide: impl Fn(&serde_json::Value) -> bool) -> String {
    let mut kept = String::with_capacity(contents.len());
    for line in contents.split_inclusive('\n') {
        let hidden = serde_json::from_str::<serde_json::Value>(line.trim())
            .ok()
            .is_some_and(|entry| hide(&entry));
        if !hidden {
            kept.push_str(line);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use chrono::Duration;
    use db::models::chat_work_item::ChatWorkItemType;
    use serde_json::json;

    use super::*;

    fn message(
        sender_type: ChatSenderType,
        sender_session_agent_id: Option<Uuid>,
        meta: serde_json::Value,
        at: DateTime<Utc>,
    ) -> ChatMessage {
        ChatMessage {
            id: Uuid::new_v4(),
            session_id: Uuid::nil(),
            sender_type,
            sender_id: None,
            sender_session_agent_id,
            content: String::new(),
            client_op_key: None,
            mentions: sqlx::types::Json(Vec::new()),
            meta: sqlx::types::Json(meta),
            created_at: at,
        }
    }

    struct Round {
        me: Uuid,
        other: Uuid,
        earlier: ChatMessage,
        their_earlier: ChatMessage,
        source: ChatMessage,
        theirs: ChatMessage,
        mine: ChatMessage,
        later: ChatMessage,
        their_later: ChatMessage,
        messages: Vec<ChatMessage>,
    }

    fn round() -> Round {
        let t0 = Utc::now() - Duration::minutes(10);
        let me = Uuid::new_v4();
        let other = Uuid::new_v4();
        let earlier = message(ChatSenderType::User, None, json!({}), t0);
        let their_earlier = message(
            ChatSenderType::Agent,
            Some(other),
            json!({"source_message_id": earlier.id}),
            t0 + Duration::minutes(1),
        );
        let source = message(
            ChatSenderType::User,
            None,
            json!({"independent": true}),
            t0 + Duration::minutes(2),
        );
        let theirs = message(
            ChatSenderType::Agent,
            Some(other),
            json!({"source_message_id": source.id}),
            t0 + Duration::minutes(3),
        );
        let mine = message(
            ChatSenderType::Agent,
            Some(me),
            json!({"source_message_id": source.id}),
            t0 + Duration::minutes(3),
        );
        let later = message(
            ChatSenderType::User,
            None,
            json!({}),
            t0 + Duration::minutes(5),
        );
        let their_later = message(
            ChatSenderType::Agent,
            Some(other),
            json!({"source_message_id": later.id}),
            t0 + Duration::minutes(6),
        );
        let messages = vec![
            earlier.clone(),
            their_earlier.clone(),
            source.clone(),
            theirs.clone(),
            mine.clone(),
            later.clone(),
            their_later.clone(),
        ];
        Round {
            me,
            other,
            earlier,
            their_earlier,
            source,
            theirs,
            mine,
            later,
            their_later,
            messages,
        }
    }

    #[test]
    fn hides_only_other_members_work_inside_the_round() {
        let r = round();
        let scope = blind_review_scope(&r.messages, &r.source, r.me).expect("independent");
        assert!(scope.hides_message(&r.theirs));
        assert!(!scope.hides_message(&r.mine));
        assert!(!scope.hides_message(&r.their_earlier));
        assert!(!scope.hides_message(&r.their_later));
        assert!(!scope.hides_message(&r.source));
        assert!(blind_review_scope(&r.messages, &r.earlier, r.me).is_none());
        assert!(blind_review_scope(&r.messages, &r.later, r.me).is_none());
    }

    #[test]
    fn a_protocol_retry_and_a_quota_failover_stay_in_the_round() {
        let r = round();
        // A retry reuses the original id but arrives as a system message.
        let mut retry = r.source.clone();
        retry.sender_type = ChatSenderType::System;
        retry.meta = sqlx::types::Json(json!({"protocol_retry": {"attempt": 1}}));
        let scope = blind_review_scope(&r.messages, &retry, r.me).expect("retry");
        assert!(scope.hides_message(&r.theirs));

        // A failover input is a new notice that names the original.
        let notice = message(
            ChatSenderType::System,
            None,
            json!({"quota_failover": {"original_message_id": r.source.id}}),
            r.source.created_at + Duration::minutes(1),
        );
        let mut messages = r.messages.clone();
        messages.push(notice.clone());
        let scope = blind_review_scope(&messages, &notice, r.me).expect("failover");
        assert!(scope.hides_message(&r.theirs));

        // And a retry of that failover input.
        let mut retry_of_notice = notice.clone();
        retry_of_notice.meta = sqlx::types::Json(json!({"protocol_retry": {"attempt": 1}}));
        assert!(blind_review_scope(&messages, &retry_of_notice, r.me).is_some());
    }

    #[test]
    fn records_and_work_items_are_hidden_by_writer_and_time() {
        let r = round();
        let scope = blind_review_scope(&r.messages, &r.source, r.me).expect("independent");
        let in_round = (r.source.created_at + Duration::seconds(30)).to_rfc3339();
        let before = r.their_earlier.created_at.to_rfc3339();
        let contents = format!(
            "{}\n{}\n{}\nnot json\n",
            json!({"session_agent_id": r.other, "created_at": in_round, "content": "theirs-now"}),
            json!({"session_agent_id": r.me, "created_at": in_round, "content": "mine-now"}),
            json!({"session_agent_id": r.other, "created_at": before, "content": "theirs-before"}),
        );
        let filtered = scope.filter_records_jsonl(&contents);
        assert!(!filtered.contains("theirs-now"));
        assert!(filtered.contains("mine-now"));
        assert!(filtered.contains("theirs-before"));
        assert!(filtered.contains("not json\n"));

        let item = |session_agent_id, created_at| ChatWorkItem {
            id: Uuid::new_v4(),
            session_id: Uuid::nil(),
            run_id: Uuid::new_v4(),
            session_agent_id,
            agent_id: Uuid::new_v4(),
            item_type: ChatWorkItemType::Conclusion,
            content: String::new(),
            created_at,
        };
        let now = r.source.created_at + Duration::seconds(30);
        assert!(scope.hides_work_item(&item(r.other, now)));
        assert!(!scope.hides_work_item(&item(r.me, now)));
        assert!(!scope.hides_work_item(&item(r.other, r.their_earlier.created_at)));
    }

    #[test]
    fn history_lines_are_dropped_by_message_id() {
        let hidden = Uuid::new_v4();
        let contents = format!(
            "{}\n{}\n",
            json!({"message_id": hidden, "content": "theirs"}),
            json!({"sender": "summary", "content": "kept"}),
        );
        let filtered = BlindReviewScope::filter_history_jsonl(&contents, &HashSet::from([hidden]));
        assert!(!filtered.contains("theirs"));
        assert!(filtered.contains("kept"));
    }
}
