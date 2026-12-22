use crate::contract::*;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use std::path::Path;

pub struct Store {
    _ownership_lock: std::fs::File,
    pub db: Connection,
    pub device: String,
}
fn err(_: impl std::fmt::Display) -> String {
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
        if version > VERSION {
            return Err("This database requires a newer Flare Desk. It was not changed.".into());
        }
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;
            BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS conversations(id TEXT PRIMARY KEY, data TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS tasks(id TEXT PRIMARY KEY, idempotency_key TEXT NOT NULL UNIQUE, data TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS steps(id TEXT PRIMARY KEY, task_id TEXT NOT NULL, kind TEXT NOT NULL, outcome TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS approvals(id TEXT PRIMARY KEY, task_id TEXT NOT NULL, state TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS events(id TEXT PRIMARY KEY, task_id TEXT NOT NULL, sequence INTEGER NOT NULL, data TEXT NOT NULL, UNIQUE(task_id,sequence));
            CREATE TABLE IF NOT EXISTS tombstones(id TEXT PRIMARY KEY, deleted_at INTEGER NOT NULL);
            PRAGMA user_version=1; COMMIT;").map_err(err)?;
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
        })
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
            .collect::<Result<_, _>>()?;
        let tasks = read("SELECT data FROM tasks ORDER BY rowid")?
            .iter()
            .map(|s| serde_json::from_str(s).map_err(err))
            .collect::<Result<_, _>>()?;
        let settings: String = self
            .db
            .query_row("SELECT value FROM meta WHERE key='settings'", [], |r| {
                r.get(0)
            })
            .map_err(err)?;
        Ok(Snapshot {
            version: VERSION,
            device_id: self.device.clone(),
            conversations,
            tasks,
            settings: serde_json::from_str(&settings).map_err(err)?,
        })
    }
    pub fn task(&self, id: &str) -> Result<Task, String> {
        let raw: String = self
            .db
            .query_row("SELECT data FROM tasks WHERE id=?1", [id], |r| r.get(0))
            .map_err(err)?;
        serde_json::from_str(&raw).map_err(err)
    }
    pub fn save(
        &mut self,
        task: &mut Task,
        conversation: Option<&Conversation>,
        kind: &str,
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
        tx.execute(
            "INSERT OR IGNORE INTO steps VALUES(?1,?2,'generation','pending')",
            params![task.step_id, task.id],
        )
        .map_err(err)?;
        if !task.state.active() {
            tx.execute(
                "UPDATE steps SET outcome=?1 WHERE id=?2",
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
        task.sequence = sequence;
        Ok(())
    }
    pub fn recover(&mut self) -> Result<(), String> {
        for mut task in self.snapshot()?.tasks {
            if task.state.active() {
                let uncertain: bool = self.db.query_row("SELECT EXISTS(SELECT 1 FROM steps WHERE task_id=?1 AND kind='external-action' AND outcome='pending')", [&task.id], |r| r.get(0)).map_err(err)?;
                task.state = if uncertain {
                    Status::WaitingForApproval
                } else {
                    Status::Interrupted
                };
                task.needs_review = uncertain;
                task.cancellation = "unknown-after-restart".into();
                task.error = Some(if uncertain { "External action outcome is unknown. Review is required; automatic replay is disabled." } else { "Host restarted. Retry explicitly to start a new attempt." }.into());
                self.save(&mut task, None, "recovered")?;
            }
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
        tx.commit().map_err(err)
    }
    pub fn settings(&mut self, settings: Settings) -> Result<(), String> {
        crate::runtime::endpoint(&settings.endpoint)?;
        self.db
            .execute(
                "UPDATE meta SET value=?1 WHERE key='settings'",
                [serde_json::to_string(&settings).map_err(err)?],
            )
            .map_err(err)?;
        Ok(())
    }
    pub fn delete(&mut self, id: &str) -> Result<(), String> {
        if self
            .snapshot()?
            .tasks
            .iter()
            .any(|t| t.conversation_id == id && (t.state.active() || t.needs_review))
        {
            return Err("Finish or review this task before deleting its conversation.".into());
        }
        let tx = self.db.transaction().map_err(err)?;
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
        tx.commit().map_err(err)
    }
}
pub fn validate_conversation(c: &Conversation) -> Result<(), String> {
    let mut ids = std::collections::HashSet::new();
    if c.id.is_empty()
        || c.messages.iter().any(|m| {
            m.id.is_empty()
                || !ids.insert(&m.id)
                || !matches!(m.role.as_str(), "user" | "assistant")
                || m.context.as_ref().is_some_and(|v| {
                    !matches!(v["kind"].as_str(), Some("page" | "selection"))
                        || ["title", "url", "text"].iter().any(|k| !v[*k].is_string())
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
