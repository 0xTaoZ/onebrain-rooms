//! Independent ("blind") rounds: when the user sends a message with
//! `meta.independent = true`, each member answers it without seeing what
//! the other members replied to that same message, so later answers do not
//! just echo earlier ones. Everything from before the round stays visible.

use std::collections::HashSet;

use db::models::chat_message::{ChatMessage, ChatSenderType};
use uuid::Uuid;

/// What one member must not see while answering an independent message.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct BlindReviewScope {
    pub(crate) hidden_message_ids: HashSet<Uuid>,
    pub(crate) hidden_run_ids: HashSet<Uuid>,
}

pub(crate) fn is_independent_message(message: &ChatMessage) -> bool {
    message.sender_type == ChatSenderType::User
        && message
            .meta
            .0
            .get("independent")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
}

fn meta_uuid(message: &ChatMessage, key: &str) -> Option<Uuid> {
    message
        .meta
        .0
        .get(key)
        .and_then(serde_json::Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
}

/// The other members' replies to `source` (and the runs behind them), or
/// `None` when `source` is not an independent message.
pub(crate) fn blind_review_scope(
    messages: &[ChatMessage],
    source: &ChatMessage,
    own_session_agent_id: Uuid,
) -> Option<BlindReviewScope> {
    if !is_independent_message(source) {
        return None;
    }
    let mut scope = BlindReviewScope::default();
    for message in messages {
        if message.sender_type != ChatSenderType::Agent
            || meta_uuid(message, "source_message_id") != Some(source.id)
        {
            continue;
        }
        let sender = message
            .sender_session_agent_id
            .or_else(|| meta_uuid(message, "session_agent_id"));
        if sender == Some(own_session_agent_id) {
            continue;
        }
        scope.hidden_message_ids.insert(message.id);
        if let Some(run_id) = meta_uuid(message, "run_id") {
            scope.hidden_run_ids.insert(run_id);
        }
    }
    Some(scope)
}

/// Drop JSONL lines whose `key` field names one of `hidden`. Lines that do
/// not parse, or carry no such field, are kept as they are.
pub(crate) fn filter_jsonl(contents: &str, key: &str, hidden: &HashSet<Uuid>) -> String {
    if hidden.is_empty() {
        return contents.to_string();
    }
    let mut kept = String::with_capacity(contents.len());
    for line in contents.split_inclusive('\n') {
        let id = serde_json::from_str::<serde_json::Value>(line.trim())
            .ok()
            .and_then(|value| {
                value
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .and_then(|id| Uuid::parse_str(id).ok())
            });
        if id.is_some_and(|id| hidden.contains(&id)) {
            continue;
        }
        kept.push_str(line);
    }
    kept
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use serde_json::json;

    use super::*;

    fn message(
        sender_type: ChatSenderType,
        sender_session_agent_id: Option<Uuid>,
        meta: serde_json::Value,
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
            created_at: Utc::now(),
        }
    }

    #[test]
    fn hides_only_other_members_replies_to_the_same_message() {
        let me = Uuid::new_v4();
        let other = Uuid::new_v4();
        let run = Uuid::new_v4();
        let source = message(ChatSenderType::User, None, json!({"independent": true}));
        let earlier = message(ChatSenderType::User, None, json!({}));
        let mine = message(
            ChatSenderType::Agent,
            Some(me),
            json!({"source_message_id": source.id, "run_id": Uuid::new_v4()}),
        );
        let theirs = message(
            ChatSenderType::Agent,
            Some(other),
            json!({"source_message_id": source.id, "run_id": run}),
        );
        let their_older = message(
            ChatSenderType::Agent,
            Some(other),
            json!({"source_message_id": earlier.id}),
        );
        let messages = vec![
            earlier.clone(),
            their_older.clone(),
            source.clone(),
            mine.clone(),
            theirs.clone(),
        ];

        let scope = blind_review_scope(&messages, &source, me).expect("independent");
        assert_eq!(scope.hidden_message_ids, HashSet::from([theirs.id]));
        assert_eq!(scope.hidden_run_ids, HashSet::from([run]));

        assert!(blind_review_scope(&messages, &earlier, me).is_none());
    }

    #[test]
    fn filter_jsonl_drops_hidden_lines_and_keeps_the_rest() {
        let hidden = Uuid::new_v4();
        let kept = Uuid::new_v4();
        let contents = format!(
            "{}\n{}\nnot json\n{{\"sender\":\"summary\"}}\n",
            json!({"run_id": hidden, "content": "theirs"}),
            json!({"run_id": kept, "content": "mine"}),
        );
        let filtered = filter_jsonl(&contents, "run_id", &HashSet::from([hidden]));
        assert!(!filtered.contains("theirs"));
        assert!(filtered.contains("mine"));
        assert!(filtered.contains("not json\n"));
        assert!(filtered.contains("summary"));
        assert_eq!(filter_jsonl(&contents, "run_id", &HashSet::new()), contents);
    }
}
