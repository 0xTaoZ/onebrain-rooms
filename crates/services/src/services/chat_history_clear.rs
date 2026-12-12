//! Clearing a chat's history while keeping the chat itself.
//!
//! "Clear history" removes every message and what was derived from them: run
//! records and logs, work items, shared records, the context snapshots given
//! to members, attachments and compressed history. Members, their settings and
//! the session's own settings stay, and every member starts its next run with a
//! fresh context. Deleting a session uses [`remove_session_files`] too, so the
//! files left on disk go with it.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use db::models::chat_session::ChatSession;
use sqlx::SqlitePool;
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum ClearHistoryError {
    #[error("A member is still running; clear the history after it finishes.")]
    Busy,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Every workspace this session's members ran in, plus the session default.
pub async fn session_workspaces(
    pool: &SqlitePool,
    session: &ChatSession,
) -> Result<BTreeSet<PathBuf>, sqlx::Error> {
    let mut paths: Vec<Option<String>> = vec![session.default_workspace_path.clone()];
    paths.extend(
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT workspace_path FROM chat_session_agents WHERE session_id = ?1",
        )
        .bind(session.id)
        .fetch_all(pool)
        .await?,
    );
    paths.extend(
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT DISTINCT workspace_path FROM chat_runs WHERE session_id = ?1",
        )
        .bind(session.id)
        .fetch_all(pool)
        .await?,
    );
    let mut workspaces: BTreeSet<PathBuf> = paths
        .into_iter()
        .flatten()
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from)
        .collect();
    // Members without a workspace of their own run under the app's folder.
    let generated = session_asset_dir(session.id).join("agents");
    if let Ok(entries) = std::fs::read_dir(&generated) {
        workspaces.extend(entries.flatten().map(|entry| entry.path()));
    }
    Ok(workspaces)
}

fn session_asset_dir(session_id: Uuid) -> PathBuf {
    utils::assets::asset_dir()
        .join("chat")
        .join(format!("session_{session_id}"))
}

/// The files that hold this session's conversation. Every path is built from
/// the session id, so nothing outside this session's own folders is touched.
fn session_file_targets(
    session_id: Uuid,
    workspaces: &BTreeSet<PathBuf>,
    run_ids: &[Uuid],
    asset_root: &Path,
    history_dir: Option<&Path>,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let id = session_id.to_string();
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for workspace in workspaces {
        let openteams = workspace.join(".openteams");
        dirs.push(openteams.join("context").join(&id));
        dirs.push(openteams.join("runs").join(&id));
        for run_id in run_ids {
            files.push(
                openteams
                    .join("tmp")
                    .join("runs")
                    .join(format!("{run_id}.log")),
            );
        }
    }
    let session_dir = asset_root
        .join("chat")
        .join(format!("session_{session_id}"));
    dirs.push(session_dir.join("protocol"));
    dirs.push(session_dir.join("attachments"));
    if let Some(history_dir) = history_dir {
        files.push(history_dir.join(format!("{session_id}.json")));
        files.push(history_dir.join(format!("{session_id}_split.json")));
    }
    (dirs, files)
}

/// Remove the files that hold this session's conversation. Missing files are
/// fine; other errors are logged and skipped so one locked file does not keep
/// the rest on disk.
pub async fn remove_session_files(
    session_id: Uuid,
    workspaces: &BTreeSet<PathBuf>,
    run_ids: &[Uuid],
) {
    let history_dir = crate::services::chat_history_file::chat_history_dir().ok();
    let (dirs, files) = session_file_targets(
        session_id,
        workspaces,
        run_ids,
        &utils::assets::asset_dir(),
        history_dir.as_deref(),
    );
    for dir in dirs {
        if let Err(err) = tokio::fs::remove_dir_all(&dir).await
            && err.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %dir.display(), error = %err, "could not remove session folder");
        }
    }
    for file in files {
        if let Err(err) = tokio::fs::remove_file(&file).await
            && err.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %file.display(), error = %err, "could not remove session file");
        }
    }
}

pub async fn session_run_ids(
    pool: &SqlitePool,
    session_id: Uuid,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM chat_runs WHERE session_id = ?1")
        .bind(session_id)
        .fetch_all(pool)
        .await
}

/// Remove the session's messages and everything derived from them, and give
/// every member a fresh context. Refuses while a member is running.
pub async fn clear_session_history(
    pool: &SqlitePool,
    session: &ChatSession,
) -> Result<(), ClearHistoryError> {
    let workspaces = session_workspaces(pool, session).await?;
    let run_ids = session_run_ids(pool, session.id).await?;

    let mut tx = pool.begin().await?;
    let busy: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM chat_session_agents
         WHERE session_id = ?1 AND state NOT IN ('idle', 'dead')",
    )
    .bind(session.id)
    .fetch_one(&mut *tx)
    .await?;
    if busy > 0 {
        return Err(ClearHistoryError::Busy);
    }
    for statement in [
        // Deliveries, routing targets and idempotency keys go with their message.
        "DELETE FROM chat_messages WHERE session_id = ?1",
        "DELETE FROM chat_work_items WHERE session_id = ?1",
        "DELETE FROM chat_artifacts WHERE session_id = ?1",
        "DELETE FROM chat_session_compression_states WHERE session_id = ?1",
        "DELETE FROM inbox_items WHERE session_id = ?1 AND kind = 'chat_message'",
        // Runs linked to a project work item stay, so that record keeps its link.
        "DELETE FROM chat_runs WHERE session_id = ?1
           AND id NOT IN (SELECT run_id FROM project_work_item_execution_links
                          WHERE run_id IS NOT NULL)",
        "UPDATE chat_session_agents
            SET pty_session_key = NULL,
                agent_session_id = NULL,
                agent_message_id = NULL,
                updated_at = datetime('now', 'subsec')
          WHERE session_id = ?1",
    ] {
        sqlx::query(statement)
            .bind(session.id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    remove_session_files(session.id, &workspaces, &run_ids).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_targets_stay_inside_the_sessions_own_folders() {
        let session_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let workspace = PathBuf::from("/work/project");
        let workspaces = BTreeSet::from([workspace.clone()]);
        let (dirs, files) = session_file_targets(
            session_id,
            &workspaces,
            &[run_id],
            Path::new("/assets"),
            Some(Path::new("/data/history")),
        );
        let id = session_id.to_string();
        assert!(dirs.contains(&workspace.join(".openteams/context").join(&id)));
        assert!(dirs.contains(&workspace.join(".openteams/runs").join(&id)));
        assert!(dirs.contains(&PathBuf::from(format!(
            "/assets/chat/session_{id}/protocol"
        ))));
        assert!(dirs.contains(&PathBuf::from(format!(
            "/assets/chat/session_{id}/attachments"
        ))));
        assert!(files.contains(&workspace.join(format!(".openteams/tmp/runs/{run_id}.log"))));
        assert!(files.contains(&PathBuf::from(format!("/data/history/{id}.json"))));
        // Every target names this session or one of its runs; the workspace,
        // the member folders and the archive export are never targets.
        for path in dirs.iter().chain(&files) {
            let text = path.to_string_lossy();
            assert!(
                text.contains(&id) || text.contains(&run_id.to_string()),
                "{text}"
            );
            assert!(!text.contains("/agents"), "{text}");
            assert!(!text.ends_with("/archive"), "{text}");
        }
    }

    #[tokio::test]
    async fn clearing_history_removes_messages_files_and_member_context_only() {
        use db::models::{
            chat_agent::{ChatAgent, CreateChatAgent},
            chat_message::ChatMessage,
            chat_session::CreateChatSession,
            chat_session_agent::{ChatSessionAgent, ChatSessionAgentState, CreateChatSessionAgent},
            member_execution_config::MemberExecutionConfig,
        };
        use sqlx::sqlite::SqlitePoolOptions;

        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("../db/migrations").run(&pool).await.unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let workspace_path = workspace.path().to_string_lossy().to_string();
        let create_session = |title: &str| CreateChatSession {
            title: Some(title.to_string()),
            workspace_path: Some(workspace_path.clone()),
            project_id: None,
            worktree_mode: None,
        };
        let session = ChatSession::create(&pool, &create_session("cleared"), Uuid::new_v4())
            .await
            .unwrap();
        let other = ChatSession::create(&pool, &create_session("kept"), Uuid::new_v4())
            .await
            .unwrap();
        let agent = ChatAgent::create(
            &pool,
            &CreateChatAgent {
                name: "keeper".to_string(),
                runner_type: "CLAUDE_CODE".to_string(),
                system_prompt: None,
                tools_enabled: None,
                model_name: None,
                owner_project_id: None,
            },
            Uuid::new_v4(),
        )
        .await
        .unwrap();
        let member = ChatSessionAgent::create(
            &pool,
            &CreateChatSessionAgent {
                session_id: session.id,
                agent_id: agent.id,
                member_name: Some(agent.name.clone()),
                workspace_path: Some(workspace_path.clone()),
                allowed_skill_ids: Vec::new(),
                project_member_id: None,
                execution_config: MemberExecutionConfig::default(),
            },
            Uuid::new_v4(),
        )
        .await
        .unwrap();
        for (session_id, content) in [(session.id, "secret plan"), (other.id, "other chat")] {
            sqlx::query(
                "INSERT INTO chat_messages (id, session_id, sender_type, content, mentions, meta)
                 VALUES (?1, ?2, 'user', ?3, '[]', '{}')",
            )
            .bind(Uuid::new_v4())
            .bind(session_id)
            .bind(content)
            .execute(&pool)
            .await
            .unwrap();
        }
        ChatSessionAgent::update_agent_session_id(&pool, member.id, Some("cli".into()))
            .await
            .unwrap();
        let openteams = workspace.path().join(".openteams");
        let context = openteams.join("context").join(session.id.to_string());
        let other_context = openteams.join("context").join(other.id.to_string());
        for dir in [&context, &other_context] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("messages.jsonl"), "{}").unwrap();
        }
        std::fs::write(workspace.path().join("notes.md"), "work").unwrap();

        // A running member blocks the clear and nothing changes.
        ChatSessionAgent::update_state(&pool, member.id, ChatSessionAgentState::Running)
            .await
            .unwrap();
        assert!(matches!(
            clear_session_history(&pool, &session).await,
            Err(ClearHistoryError::Busy)
        ));
        assert!(context.exists());

        ChatSessionAgent::update_state(&pool, member.id, ChatSessionAgentState::Idle)
            .await
            .unwrap();
        clear_session_history(&pool, &session).await.unwrap();

        let messages = |id| ChatMessage::find_by_session_id(&pool, id, None);
        assert!(messages(session.id).await.unwrap().is_empty());
        assert_eq!(messages(other.id).await.unwrap().len(), 1);
        let member = ChatSessionAgent::find_by_id(&pool, member.id)
            .await
            .unwrap()
            .unwrap();
        assert!(member.agent_session_id.is_none());
        assert_eq!(member.state, ChatSessionAgentState::Idle);
        assert!(
            ChatSession::find_by_id(&pool, session.id)
                .await
                .unwrap()
                .is_some()
        );
        assert!(!context.exists());
        assert!(other_context.join("messages.jsonl").exists());
        assert!(workspace.path().join("notes.md").exists());
    }
}
