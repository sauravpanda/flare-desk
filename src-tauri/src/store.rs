use crate::contract::*;
use crate::phone_folders::stop_answer;
use crate::remote::{conversation_of, REMOTE_KEY};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use std::path::Path;

/// SQLite schema version. The wire contract (`VERSION`) is separate: additive
/// JSON fields do not bump either.
pub const SCHEMA: u32 = 3;
/// The error of a task held for review because its write may have happened.
pub const OUTCOME_UNKNOWN: &str =
    "External action outcome is unknown. Review is required; automatic replay is disabled.";
pub struct Store {
    _ownership_lock: std::fs::File,
    pub db: Connection,
    pub device: String,
    changes: tokio::sync::watch::Sender<u64>,
}
pub(crate) fn err(_: impl std::fmt::Display) -> String {
    "Task storage is full, unavailable, or incompatible. Recoverable data has been retained.".into()
}
pub fn defaults() -> Settings {
    Settings {
        endpoint: "http://127.0.0.1:8080".into(),
        model: "flare-local".into(),
        system_prompt:
            "You are Flare, a helpful desktop assistant. Be clear, thoughtful, and concise.".into(),
        runtime: RuntimeKind::default(),
        model_path: None,
        tokenizer_path: None,
        appearance: Appearance::default(),
    }
}
impl Store {
    pub fn open(path: &Path) -> Result<Self, String> {
        // Recover only after proving no other host is executing from this database.
        let lock_path = path.with_extension("host-lock");
        let ownership_lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)
            .map_err(err)?;
        fs2::FileExt::try_lock_exclusive(&ownership_lock).map_err(|_| {
            "Another Flare Desk host owns this storage. Close it before reopening.".to_string()
        })?;
        let db = Connection::open(path).map_err(err)?;
        db.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(err)?;
        let version: u32 = db
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(err)?;
        if version > SCHEMA {
            return Err("This database requires a newer Flare Desk. It was not changed.".into());
        }
        // Schema 1 had approvals without a data column; schema 2 adds it and
        // the grants table. Schema 3 adds the two tables for phone access.
        // Everything else is additive JSON.
        let upgrade = if version == 1 {
            "ALTER TABLE approvals ADD COLUMN data TEXT NOT NULL DEFAULT '{}';"
        } else {
            ""
        };
        db.execute_batch(&format!("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;
            BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS conversations(id TEXT PRIMARY KEY, data TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS tasks(id TEXT PRIMARY KEY, idempotency_key TEXT NOT NULL UNIQUE, data TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS steps(id TEXT PRIMARY KEY, task_id TEXT NOT NULL, kind TEXT NOT NULL, outcome TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS approvals(id TEXT PRIMARY KEY, task_id TEXT NOT NULL, state TEXT NOT NULL, data TEXT NOT NULL DEFAULT '{{}}');
            CREATE TABLE IF NOT EXISTS events(id TEXT PRIMARY KEY, task_id TEXT NOT NULL, sequence INTEGER NOT NULL, data TEXT NOT NULL, UNIQUE(task_id,sequence));
            CREATE TABLE IF NOT EXISTS tombstones(id TEXT PRIMARY KEY, deleted_at INTEGER NOT NULL);
            CREATE INDEX IF NOT EXISTS tasks_by_conversation ON tasks(json_extract(data,'$.conversationId'));
            CREATE INDEX IF NOT EXISTS tasks_by_state ON tasks(json_extract(data,'$.state'));
            CREATE TABLE IF NOT EXISTS grants(id TEXT PRIMARY KEY, data TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS devices(id TEXT PRIMARY KEY, data TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS laptops(id TEXT PRIMARY KEY, data TEXT NOT NULL);
            {upgrade}
            PRAGMA user_version={SCHEMA}; COMMIT;")).map_err(err)?;
        let device = db
            .query_row("SELECT value FROM meta WHERE key='device'", [], |r| {
                r.get(0)
            })
            .optional()
            .map_err(err)?
            .unwrap_or_else(id);
        db.execute("INSERT OR IGNORE INTO meta VALUES('device',?1)", [&device])
            .map_err(err)?;
        db.execute(
            "INSERT OR IGNORE INTO meta VALUES('settings',?1)",
            [serde_json::to_string(&defaults()).unwrap()],
        )
        .map_err(err)?;
        if let Some(data) = path.parent() {
            relocate_model_paths(&db, data)?;
        }
        Ok(Self {
            db,
            device,
            _ownership_lock: ownership_lock,
            changes: tokio::sync::watch::Sender::new(0),
        })
    }
    /// A number that grows after each commit that changes what a reader could
    /// see. It says only that something changed: read the store to learn what.
    /// It starts again at 0 with each run.
    #[cfg_attr(not(debug_assertions), allow(dead_code))] // Only the gateway waits on it.
    pub fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }
    /// Every write calls this once its commit has succeeded, and never before.
    pub(crate) fn changed(&self) {
        self.changes.send_modify(|count| *count += 1);
    }
    pub fn snapshot(&self) -> Result<Snapshot, String> {
        let read = |sql| -> Result<Vec<String>, String> {
            let mut stmt = self.db.prepare(sql).map_err(err)?;
            let rows = stmt.query_map([], |r| r.get(0)).map_err(err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(err)
        };
        let conversations = read("SELECT data FROM conversations ORDER BY rowid DESC")?
            .iter()
            .map(|s| serde_json::from_str(s).map_err(err))
            .collect::<Result<Vec<Conversation>, _>>()?;
        let tasks = read("SELECT data FROM tasks ORDER BY rowid")?
            .iter()
            .map(|s| serde_json::from_str(s).map_err(err))
            .collect::<Result<_, _>>()?;
        let grants = read("SELECT data FROM grants ORDER BY rowid")?
            .iter()
            .map(|s| serde_json::from_str(s).map_err(err))
            .collect::<Result<_, _>>()?;
        let approvals = read("SELECT data FROM approvals WHERE data<>'{}' ORDER BY rowid")?
            .iter()
            .map(|s| serde_json::from_str(s).map_err(err))
            .collect::<Result<Vec<Approval>, _>>()?;
        let settings: String = self
            .db
            .query_row("SELECT value FROM meta WHERE key='settings'", [], |r| {
                r.get(0)
            })
            .map_err(err)?;
        let messages = conversations.iter().flat_map(|c| &c.messages);
        let wrote = messages.filter_map(|m| m.phone.as_ref());
        let decided = approvals.iter().filter_map(|a| a.decided_by.as_ref());
        let named: std::collections::HashSet<_> =
            wrote.chain(decided.map(|by| &by.device)).collect();
        let mut phones = self.devices()?;
        phones.retain(|d| named.contains(&d.id));
        Ok(Snapshot {
            version: VERSION,
            device_id: self.device.clone(),
            conversations,
            tasks,
            settings: serde_json::from_str(&settings).map_err(err)?,
            grants,
            approvals,
            phones: phones.into_iter().map(|d| (d.id, d.name)).collect(),
        })
    }
    pub fn task(&self, id: &str) -> Result<Task, String> {
        let raw: String = self
            .db
            .query_row("SELECT data FROM tasks WHERE id=?1", [id], |r| r.get(0))
            .map_err(err)?;
        serde_json::from_str(&raw).map_err(err)
    }
    pub fn conversation(&self, id: &str) -> Result<Conversation, String> {
        let raw: String = self
            .db
            .query_row("SELECT data FROM conversations WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .map_err(err)?;
        serde_json::from_str(&raw).map_err(err)
    }
    /// Whether any task here is still at work.
    pub fn has_active(&self) -> Result<bool, String> {
        let sql = "SELECT EXISTS(SELECT 1 FROM tasks
             WHERE json_extract(data,'$.state') IN ('queued','running','cancelling'))";
        self.db.query_row(sql, [], |r| r.get(0)).map_err(err)
    }
    pub fn task_by_key(&self, key: &str) -> Result<Option<Task>, String> {
        let sql = "SELECT data FROM tasks WHERE idempotency_key=?1";
        let raw: Option<String> = self
            .db
            .query_row(sql, [key], |r| r.get(0))
            .optional()
            .map_err(err)?;
        raw.map(|raw| serde_json::from_str(&raw).map_err(err))
            .transpose()
    }
    /// A snapshot of one conversation, if it exists, with its tasks and the
    /// settings. Unlike the whole one, it doesn't grow with the history.
    pub fn snapshot_of(&self, conversation: &str) -> Result<Snapshot, String> {
        let rows = |sql| -> Result<Vec<String>, String> {
            let mut stmt = self.db.prepare(sql).map_err(err)?;
            let rows = stmt.query_map([conversation], |r| r.get(0)).map_err(err)?;
            rows.collect::<Result<_, _>>().map_err(err)
        };
        let conversations = rows("SELECT data FROM conversations WHERE id=?1")?;
        let tasks = rows(
            "SELECT data FROM tasks WHERE json_extract(data,'$.conversationId')=?1 ORDER BY rowid",
        )?;
        let settings: String = self
            .db
            .query_row("SELECT value FROM meta WHERE key='settings'", [], |r| {
                r.get(0)
            })
            .map_err(err)?;
        Ok(Snapshot {
            version: VERSION,
            device_id: self.device.clone(),
            conversations: conversations
                .iter()
                .map(|s| serde_json::from_str(s).map_err(err))
                .collect::<Result<_, _>>()?,
            tasks: tasks
                .iter()
                .map(|s| serde_json::from_str(s).map_err(err))
                .collect::<Result<_, _>>()?,
            settings: serde_json::from_str(&settings).map_err(err)?,
            grants: Vec::new(),
            approvals: Vec::new(),
            phones: Default::default(),
        })
    }
    pub fn is_deleted(&self, conversation: &str) -> Result<bool, String> {
        let sql = "SELECT EXISTS(SELECT 1 FROM tombstones WHERE id=?1)";
        let row = self.db.query_row(sql, [conversation], |r| r.get(0));
        row.map_err(err)
    }
    /// Whether the user ever asked for their mail in this conversation. Reads
    /// none of what was said in it.
    pub fn used_mail(&self, conversation: &str) -> Result<bool, String> {
        let sql = "SELECT EXISTS(SELECT 1 FROM tasks
             WHERE json_extract(data,'$.conversationId')=?1 AND json_extract(data,'$.mail'))";
        let row = self.db.query_row(sql, [conversation], |r| r.get(0));
        row.map_err(err)
    }
    pub fn grant(&self, id: &str) -> Result<Grant, String> {
        let raw: String = self
            .db
            .query_row("SELECT data FROM grants WHERE id=?1", [id], |r| r.get(0))
            .optional()
            .map_err(err)?
            .ok_or("That folder grant does not exist on this device.")?;
        serde_json::from_str(&raw).map_err(err)
    }
    /// Every folder ever shared, oldest first.
    #[cfg_attr(any(mobile, not(debug_assertions)), allow(dead_code))] // For the gateway.
    pub fn grants(&self) -> Result<Vec<Grant>, String> {
        let sql = "SELECT data FROM grants ORDER BY rowid";
        let mut grants = self.db.prepare(sql).map_err(err)?;
        let grants = grants.query_map([], |r| r.get(0)).map_err(err)?;
        grants
            .map(|raw: Result<String, _>| serde_json::from_str(&raw.map_err(err)?).map_err(err))
            .collect()
    }
    /// A time in milliseconds, as this device's clock on the wall shows it.
    #[cfg_attr(any(mobile, not(debug_assertions)), allow(dead_code))] // For the gateway.
    pub fn local_time(&self, ms: u64) -> Result<String, String> {
        let sql = "SELECT strftime('%Y-%m-%d %H:%M', ?1, 'unixepoch', 'localtime')";
        self.db
            .query_row(sql, [ms / 1000], |r| r.get(0))
            .map_err(err)
    }
    pub fn save_grant(&mut self, grant: &Grant) -> Result<(), String> {
        self.db
            .execute(
                "INSERT INTO grants VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET data=excluded.data",
                params![grant.id, serde_json::to_string(grant).map_err(err)?],
            )
            .map_err(err)?;
        self.changed();
        Ok(())
    }
    pub fn approval(&self, id: &str) -> Result<Approval, String> {
        self.find_approval(id)?
            .ok_or("That approval does not exist.".into())
    }
    pub fn find_approval(&self, id: &str) -> Result<Option<Approval>, String> {
        let raw: Option<String> = self
            .db
            .query_row("SELECT data FROM approvals WHERE id=?1", [id], |r| r.get(0))
            .optional()
            .map_err(err)?;
        raw.map(|raw| serde_json::from_str(&raw).map_err(err))
            .transpose()
    }
    pub fn approvals_for(&self, task_id: &str) -> Result<Vec<Approval>, String> {
        let mut stmt = self
            .db
            .prepare("SELECT data FROM approvals WHERE task_id=?1 AND data<>'{}' ORDER BY rowid")
            .map_err(err)?;
        let rows = stmt
            .query_map([task_id], |r| r.get::<_, String>(0))
            .map_err(err)?;
        rows.map(|r| {
            r.map_err(err)
                .and_then(|s| serde_json::from_str(&s).map_err(err))
        })
        .collect()
    }
    /// Checkpoints a task and, in the same transaction, an approval decision.
    /// Used so "approved" and "running" (or "denied" and "cancelled") commit
    /// together and recovery never sees one without the other.
    pub fn save_with_approval(
        &mut self,
        task: &mut Task,
        conversation: Option<&Conversation>,
        kind: &str,
        step: Option<(&str, &str)>,
        approval: &Approval,
    ) -> Result<(), String> {
        self.checkpoint(task, conversation, kind, step, Some(approval))
    }
    /// Checkpoints a task with the current step's kind and outcome. A step that
    /// is `external-action` + `pending` is what restart recovery quarantines.
    pub fn save_step(
        &mut self,
        task: &mut Task,
        conversation: Option<&Conversation>,
        kind: &str,
        step: (&str, &str),
    ) -> Result<(), String> {
        self.checkpoint(task, conversation, kind, Some(step), None)
    }
    pub fn save(
        &mut self,
        task: &mut Task,
        conversation: Option<&Conversation>,
        kind: &str,
    ) -> Result<(), String> {
        self.checkpoint(task, conversation, kind, None, None)
    }
    fn checkpoint(
        &mut self,
        task: &mut Task,
        conversation: Option<&Conversation>,
        kind: &str,
        step: Option<(&str, &str)>,
        approval: Option<&Approval>,
    ) -> Result<(), String> {
        let sequence = task.sequence + 1;
        let mut saved = task.clone();
        saved.sequence = sequence;
        let event = Event {
            id: format!("{}:{}", task.id, sequence),
            task_id: task.id.clone(),
            sequence,
            state: task.state,
            kind: kind.into(),
        };
        let tx = self.db.transaction().map_err(err)?;
        tx.execute(
            "INSERT INTO tasks VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE SET data=excluded.data",
            params![
                task.id,
                task.idempotency_key,
                serde_json::to_string(&saved).map_err(err)?
            ],
        )
        .map_err(err)?;
        if let Some(c) = conversation {
            tx.execute("INSERT INTO conversations VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET data=excluded.data", params![c.id, serde_json::to_string(c).map_err(err)?]).map_err(err)?;
        }
        match step {
            Some((step_kind, outcome)) => tx
                .execute(
                    "INSERT INTO steps VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET kind=excluded.kind, outcome=excluded.outcome",
                    params![task.step_id, task.id, step_kind, outcome],
                )
                .map_err(err)?,
            None => tx
                .execute(
                    "INSERT OR IGNORE INTO steps VALUES(?1,?2,'generation','pending')",
                    params![task.step_id, task.id],
                )
                .map_err(err)?,
        };
        if !task.state.active() && task.state != Status::WaitingForApproval {
            tx.execute(
                "UPDATE steps SET outcome=?1 WHERE id=?2 AND outcome='pending'",
                params![
                    if task.state == Status::Completed {
                        "completed"
                    } else {
                        "interrupted"
                    },
                    task.step_id
                ],
            )
            .map_err(err)?;
        }
        if let Some(approval) = approval {
            tx.execute(
                "INSERT INTO approvals VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET state=excluded.state, data=excluded.data",
                params![
                    approval.id,
                    approval.task_id,
                    approval.state,
                    serde_json::to_string(approval).map_err(err)?
                ],
            )
            .map_err(err)?;
        }
        tx.execute(
            "INSERT INTO events VALUES(?1,?2,?3,?4)",
            params![
                event.id,
                task.id,
                sequence,
                serde_json::to_string(&event).map_err(err)?
            ],
        )
        .map_err(err)?;
        tx.commit().map_err(err)?;
        self.changed();
        task.sequence = sequence;
        Ok(())
    }
    /// Settles a task whose worker is gone, and says why.
    pub fn abandon(&mut self, mut task: Task, stopped: &str, why: &str) -> Result<(), String> {
        let uncertain: bool = self.db.query_row("SELECT EXISTS(SELECT 1 FROM steps WHERE task_id=?1 AND kind='external-action' AND outcome='pending')", [&task.id], |r| r.get(0)).map_err(err)?;
        task.state = if uncertain {
            Status::WaitingForApproval
        } else {
            Status::Interrupted
        };
        task.needs_review = uncertain;
        task.cancellation = stopped.into();
        task.error = Some(if uncertain { OUTCOME_UNKNOWN } else { why }.into());
        // It ended before the host could stop it.
        let stopped = if self.has_lost_folder(&task)? {
            let mut c = self.conversation(&task.conversation_id)?;
            stop_answer(&mut task, &mut c);
            Some(c)
        } else {
            None
        };
        self.save(&mut task, stopped.as_ref(), "recovered")
    }
    pub fn recover(&mut self) -> Result<(), String> {
        for task in self.snapshot()?.tasks {
            if task.state.active() {
                let why = "Host restarted. Retry explicitly to start a new attempt.";
                self.abandon(task, "unknown-after-restart", why)?;
            }
        }
        // What the app was quit in the middle of. If it fails again, it stays
        // due, and the rest of the app works.
        if self.due(FORGET_DUE)? {
            let _ = self.forget_mail();
        } else {
            let _ = self.compact_if_due();
        }
        Ok(())
    }
    // An exact legacy backup and the migration marker commit with imported data.
    // The source localStorage key is retained by the client for rollback.
    pub fn migrate(&mut self, raw: Option<String>) -> Result<(), String> {
        let done: bool = self
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM meta WHERE key='legacy-migrated')",
                [],
                |r| r.get(0),
            )
            .map_err(err)?;
        if done {
            return Ok(());
        }
        let raw = raw.unwrap_or_else(|| "{}".into());
        let value: Value = serde_json::from_str(&raw).map_err(|_| {
            "Legacy history is invalid. Original data was retained; migration was not applied."
                .to_string()
        })?;
        if !value.is_object() {
            return Err("Invalid legacy history; source retained.".into());
        }
        let conversations: Vec<Conversation> = serde_json::from_value(
            value
                .get("conversations")
                .cloned()
                .unwrap_or_else(|| serde_json::json!([])),
        )
        .map_err(|_| "Invalid legacy conversations; source retained.".to_string())?;
        let mut conversation_ids = std::collections::HashSet::new();
        for c in &conversations {
            validate_conversation(c)?;
            if !conversation_ids.insert(&c.id) {
                return Err("Duplicate legacy conversation IDs; source retained.".into());
            }
        }
        let settings: Settings = serde_json::from_value(
            value
                .get("settings")
                .cloned()
                .unwrap_or_else(|| serde_json::to_value(defaults()).unwrap()),
        )
        .map_err(|_| "Invalid legacy settings; source retained.".to_string())?;
        crate::runtime::endpoint(&settings.endpoint)?;
        let tx = self.db.transaction().map_err(err)?;
        for c in conversations {
            tx.execute("INSERT OR IGNORE INTO conversations SELECT ?1,?2 WHERE NOT EXISTS(SELECT 1 FROM tombstones WHERE id=?1)", params![c.id, serde_json::to_string(&c).map_err(err)?]).map_err(err)?;
        }
        tx.execute("INSERT INTO meta VALUES('legacy-backup',?1)", [&raw])
            .map_err(err)?;
        tx.execute("INSERT INTO meta VALUES('legacy-migrated','1')", [])
            .map_err(err)?;
        tx.execute(
            "UPDATE meta SET value=?1 WHERE key='settings'",
            [serde_json::to_string(&settings).map_err(err)?],
        )
        .map_err(err)?;
        tx.commit().map_err(err)?;
        self.changed();
        Ok(())
    }
    pub fn settings(&mut self, settings: Settings) -> Result<(), String> {
        crate::runtime::endpoint(&settings.endpoint)?;
        self.db
            .execute(
                "UPDATE meta SET value=?1 WHERE key='settings'",
                [serde_json::to_string(&settings).map_err(err)?],
            )
            .map_err(err)?;
        self.changed();
        Ok(())
    }
    /// Says whether nothing of it is left in the file either. It matters only
    /// for a conversation that used mail, and is tried again later.
    pub fn delete(&mut self, id: &str) -> Result<bool, String> {
        if self
            .snapshot()?
            .tasks
            .iter()
            .any(|t| t.conversation_id == id && t.state.active())
        {
            return Err("Stop this task before deleting its conversation.".into());
        }
        let used_mail = crate::host::uses_mail(&self.snapshot_of(id)?.tasks, id);
        let tx = self.db.transaction().map_err(err)?;
        // A phone may still ask what became of a message to this conversation.
        // It did run, so the answer has to be "deleted" and not "unknown".
        let keys: Vec<String> = {
            let sql = "SELECT idempotency_key FROM tasks
                 WHERE json_extract(data,'$.conversationId')=?1";
            let mut stmt = tx.prepare(sql).map_err(err)?;
            let rows = stmt.query_map([id], |r| r.get(0)).map_err(err)?;
            rows.collect::<Result<_, _>>().map_err(err)?
        };
        for key in keys.iter().filter(|key| key.starts_with(REMOTE_KEY)) {
            tx.execute(
                "INSERT OR REPLACE INTO tombstones VALUES(?1,?2)",
                params![conversation_of(key), now()],
            )
            .map_err(err)?;
        }
        for table in ["events", "steps", "approvals"] {
            tx.execute(&format!("DELETE FROM {table} WHERE task_id IN (SELECT id FROM tasks WHERE json_extract(data,'$.conversationId')=?1)"), [id]).map_err(err)?;
        }
        tx.execute(
            "DELETE FROM tasks WHERE json_extract(data,'$.conversationId')=?1",
            [id],
        )
        .map_err(err)?;
        tx.execute("DELETE FROM conversations WHERE id=?1", [id])
            .map_err(err)?;
        tx.execute(
            "INSERT OR REPLACE INTO tombstones VALUES(?1,?2)",
            params![id, now()],
        )
        .map_err(err)?;
        // Backups contain attachments too. Explicit deletion must not retain them.
        tx.execute("DELETE FROM meta WHERE key='legacy-backup'", [])
            .map_err(err)?;
        if used_mail {
            mark(&tx, COMPACT_DUE)?;
        }
        tx.commit().map_err(err)?;
        self.changed();
        Ok(self.compact_if_due().is_ok())
    }
    /// Makes sure that mail is forgotten, now or at the next start.
    #[cfg_attr(any(not(target_os = "macos"), not(debug_assertions)), allow(dead_code))]
    pub fn forget_mail_later(&self) -> Result<(), String> {
        mark(&self.db, FORGET_DUE)
    }
    /// Clears what came from mail out of every conversation. Says whether
    /// nothing of it is left in the file either, like `delete`.
    pub fn forget_mail(&mut self) -> Result<bool, String> {
        let Snapshot {
            conversations,
            tasks,
            ..
        } = self.snapshot()?;
        let tx = self.db.transaction().map_err(err)?;
        for mut c in conversations {
            let said: Vec<_> = c.messages.iter().map(|m| m.id.clone()).collect();
            if !forget_mail(&mut c, &tasks) {
                continue;
            }
            let kept = c.messages.iter().filter(|m| m.content != MAIL_FORGOTTEN);
            let kept: std::collections::HashSet<_> = kept.map(|m| &m.id).collect();
            let mut gone: Vec<_> = said.into_iter().filter(|id| !kept.contains(id)).collect();
            // Also answers that a page which is behind has dropped already.
            let here = tasks.iter().filter(|t| t.conversation_id == c.id);
            let since = here.skip_while(|t| !t.mail);
            gone.extend(since.map(|t| t.assistant_id.clone()));
            let data = serde_json::to_string(&c).map_err(err)?;
            let sql = "UPDATE conversations SET data=?2 WHERE id=?1";
            tx.execute(sql, params![c.id, data]).map_err(err)?;
            for task in tasks.iter().filter(|t| t.conversation_id == c.id) {
                let mut task = task.clone();
                forget_error(&mut task);
                if task.mail {
                    task.cleared.append(&mut gone);
                    task.cleared.sort();
                    task.cleared.dedup();
                }
                let data = serde_json::to_string(&task).map_err(err)?;
                let sql = "UPDATE tasks SET data=?2 WHERE id=?1";
                tx.execute(sql, params![task.id, data]).map_err(err)?;
            }
        }
        tx.execute("DELETE FROM meta WHERE key=?1", [FORGET_DUE])
            .map_err(err)?;
        mark(&tx, COMPACT_DUE)?;
        tx.commit().map_err(err)?;
        self.changed();
        Ok(self.compact_if_due().is_ok())
    }
    /// Whether clearing what came from mail was begun and never finished.
    #[cfg_attr(any(not(target_os = "macos"), not(debug_assertions)), allow(dead_code))]
    pub fn forget_mail_due(&self) -> Result<bool, String> {
        self.due(FORGET_DUE)
    }
    fn due(&self, what: &str) -> Result<bool, String> {
        let sql = "SELECT EXISTS(SELECT 1 FROM meta WHERE key=?1)";
        self.db.query_row(sql, [what], |r| r.get(0)).map_err(err)
    }
    /// Writes the database anew, without what was deleted from it, and empties
    /// its log: what a mail said must not be left in the file's free space.
    fn compact_if_due(&self) -> Result<(), String> {
        if !self.due(COMPACT_DUE)? {
            return Ok(());
        }
        self.db.execute_batch("VACUUM").map_err(err)?;
        // This one reports that it was kept from it as an ordinary result.
        let sql = "PRAGMA wal_checkpoint(TRUNCATE)";
        let busy: i64 = self.db.query_row(sql, [], |r| r.get(0)).map_err(err)?;
        if busy != 0 {
            return Err(err("busy"));
        }
        self.db
            .execute("DELETE FROM meta WHERE key=?1", [COMPACT_DUE])
            .map_err(err)?;
        Ok(())
    }
}
/// Marks in the table `meta`: what a disconnect or a deletion still has to do.
const FORGET_DUE: &str = "forget-mail-due";
const COMPACT_DUE: &str = "compact-due";
fn mark(db: &Connection, what: &str) -> Result<(), String> {
    let sql = "INSERT OR REPLACE INTO meta VALUES(?1,'1')";
    db.execute(sql, [what]).map_err(err)?;
    Ok(())
}
/// In place of an answer that was cleared with the user's mail.
pub const MAIL_FORGOTTEN: &str = "This answer was removed, because it came from your mail.";
/// A model server can repeat what it was sent in its error.
pub fn forget_error(task: &mut Task) {
    if task.error.is_some() {
        task.error =
            Some("The details were removed, because they may have come from your mail.".into());
    }
}
/// Takes the emails and every answer since the first use of mail out of a
/// conversation, since later answers may repeat it. The user's own messages
/// stay. Says whether the conversation used mail at all.
pub fn forget_mail(c: &mut Conversation, tasks: &[Task]) -> bool {
    let used = tasks.iter().filter(|t| t.mail && t.conversation_id == c.id);
    let answers: std::collections::HashSet<_> = used.map(|t| &t.assistant_id).collect();
    let first = c
        .messages
        .iter()
        .position(|m| m.mail.is_some() || answers.contains(&m.id));
    let Some(first) = first else {
        return !answers.is_empty();
    };
    let since = c.messages.split_off(first);
    let kept = since.into_iter().filter(|m| m.role != "tool");
    c.messages.extend(kept.map(|m| {
        if m.role == "user" && !m.is_host_note() {
            return m;
        }
        Message {
            id: m.id,
            name: m.name,
            interrupted: m.interrupted,
            mail: m.mail.map(|_| Vec::new()),
            ..Message::new(&m.role, MAIL_FORGOTTEN.into())
        }
    }));
    true
}
/// A call the runtime couldn't read, saved as the text the model wrote. It has
/// no tool name, so it can't match a tool and is always rejected.
fn garbled(call: &ToolCall) -> bool {
    call.name.is_empty() && call.arguments.is_string()
}
pub fn validate_conversation(c: &Conversation) -> Result<(), String> {
    let mut ids = std::collections::HashSet::new();
    let mut open_calls: Vec<String> = Vec::new();
    if c.id.is_empty()
        || c.messages.iter().any(|m| {
            let role_ok = match m.role.as_str() {
                "user" => m.tool_calls.is_none() && m.tool_call_id.is_none(),
                "assistant" => {
                    // Tool calls are answered by the tool messages that follow.
                    open_calls = m
                        .tool_calls
                        .iter()
                        .flatten()
                        .map(|t| t.id.clone())
                        .collect();
                    m.tool_call_id.is_none()
                        && m.tool_calls.as_ref().is_none_or(|calls| {
                            calls.iter().all(|t| {
                                !t.id.is_empty() && (t.arguments.is_object() || garbled(t))
                            })
                        })
                }
                "tool" => {
                    // A result must answer a call of the preceding assistant message.
                    let answers = m
                        .tool_call_id
                        .as_ref()
                        .and_then(|id| open_calls.iter().position(|open| open == id));
                    if let Some(index) = answers {
                        open_calls.remove(index);
                    }
                    answers.is_some() && m.context.is_none()
                }
                _ => false,
            };
            if m.role != "tool" && m.role != "assistant" {
                open_calls.clear();
            }
            m.id.is_empty()
                || !ids.insert(&m.id)
                || !role_ok
                || m.context.as_ref().is_some_and(|v| {
                    let page = matches!(v["kind"].as_str(), Some("page" | "selection"))
                        && ["title", "url", "text"].iter().all(|k| v[*k].is_string());
                    let text =
                        v["kind"] == "text" && m.role == "user" && crate::text_actions::valid(v);
                    !page && !text
                })
        })
    {
        return Err("Invalid conversation; original data retained.".into());
    }
    Ok(())
}

/// iOS gives the app a new data container (a new UUID in its path) when it is
/// reinstalled, so model and tokenizer paths saved as absolute paths stop
/// resolving even though the files moved with the container. On open, point any
/// saved path that no longer exists at the same file under the current app data
/// folder, and save that, so the chosen model keeps working.
fn relocate_model_paths(db: &Connection, data: &Path) -> Result<(), String> {
    let raw: String = db
        .query_row("SELECT value FROM meta WHERE key='settings'", [], |r| {
            r.get(0)
        })
        .map_err(err)?;
    let Ok(mut settings) = serde_json::from_str::<Settings>(&raw) else {
        return Ok(());
    };
    let mut moved = false;
    for path in [&mut settings.model_path, &mut settings.tokenizer_path] {
        if let Some(found) = path.as_deref().and_then(|p| relocate(p, data)) {
            *path = Some(found);
            moved = true;
        }
    }
    if moved {
        db.execute(
            "UPDATE meta SET value=?1 WHERE key='settings'",
            [serde_json::to_string(&settings).map_err(err)?],
        )
        .map_err(err)?;
    }
    Ok(())
}

/// The same file under `data` when `stored` is missing and names a file inside
/// an app data folder with `data`'s name, e.g.
/// `/…/Application/<old>/Library/Application Support/<app>/models/m.gguf`.
pub(crate) fn relocate(stored: &str, data: &Path) -> Option<String> {
    let stored = Path::new(stored);
    if !stored.is_absolute() || stored.exists() {
        return None;
    }
    let name = data.file_name()?;
    let parts: Vec<_> = stored.components().collect();
    let at = parts.iter().rposition(|c| c.as_os_str() == name)?;
    let rest: std::path::PathBuf = parts[at + 1..].iter().collect();
    if rest.as_os_str().is_empty() {
        return None;
    }
    let candidate = data.join(rest);
    candidate
        .is_file()
        .then(|| candidate.to_string_lossy().into_owned())
}

#[cfg(test)]
mod relocate_tests {
    use super::*;

    fn data_dir() -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("desk-relocate-{}", id()));
        let data = root.join("new").join("com.example.desk");
        std::fs::create_dir_all(data.join("models/qwen")).unwrap();
        std::fs::write(data.join("models/qwen/model.gguf"), b"gguf").unwrap();
        std::fs::write(data.join("models/qwen/tokenizer.json"), b"{}").unwrap();
        data
    }
    fn old(file: &str) -> String {
        format!("/private/var/mobile/Containers/Data/Application/OLD-UUID/Library/Application Support/com.example.desk/models/qwen/{file}")
    }

    #[test]
    fn missing_paths_move_to_the_current_data_folder() {
        let data = data_dir();
        let found = relocate(&old("model.gguf"), &data).unwrap();
        assert_eq!(Path::new(&found), data.join("models/qwen/model.gguf"));
    }

    #[test]
    fn existing_foreign_and_absent_files_are_left_alone() {
        let data = data_dir();
        let here = data.join("models/qwen/model.gguf");
        assert_eq!(relocate(here.to_str().unwrap(), &data), None);
        assert_eq!(relocate("/Users/me/Downloads/model.gguf", &data), None);
        assert_eq!(relocate(&old("gone.gguf"), &data), None);
        assert_eq!(relocate("models/qwen/model.gguf", &data), None);
    }

    #[test]
    fn opening_the_store_repairs_saved_paths() {
        let data = data_dir();
        let db = data.join("desk-v1.sqlite3");
        {
            let mut store = Store::open(&db).unwrap();
            let mut settings = defaults();
            settings.model_path = Some(old("model.gguf"));
            settings.tokenizer_path = Some(old("tokenizer.json"));
            store.settings(settings).unwrap();
        }
        let settings = Store::open(&db).unwrap().snapshot().unwrap().settings;
        assert_eq!(
            settings.model_path.as_deref().map(Path::new),
            Some(data.join("models/qwen/model.gguf").as_path())
        );
        assert_eq!(
            settings.tokenizer_path.as_deref().map(Path::new),
            Some(data.join("models/qwen/tokenizer.json").as_path())
        );
    }
}
