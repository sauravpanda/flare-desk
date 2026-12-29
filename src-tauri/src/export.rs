//! A portable copy of the user's history, and restoring it. The rules are in
//! docs/task-foundations.md: a file is checked completely before anything is
//! written, existing records are never changed, and nothing imported can run
//! or reach a folder.
use crate::{
    contract::*,
    remote::REMOTE_KEY,
    store::{forget_error, forget_mail, validate_conversation, Store},
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    path::Path,
};

const FORMAT: &str = "flare-desk-export";
/// Version of the file layout. Raise it when an older app would misread a file.
pub const EXPORT_VERSION: u64 = 1;
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
/// Largest integer a JSON reader in any language keeps exact.
const MAX_INTEGER: u64 = (1 << 53) - 1;
const APPROVAL_STATES: [&str; 6] = [
    "pending", "approved", "applied", "failed", "denied", "expired",
];

/// Folder grants, app settings and local model paths are left out: they hold
/// file paths, and none of them may take effect on import.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Export {
    pub format: String,
    pub version: u64,
    pub app_version: String,
    pub exported_at: u64,
    pub device_id: String,
    pub conversations: Vec<Conversation>,
    pub tasks: Vec<Task>,
    pub events: Vec<Event>,
    pub approvals: Vec<Approval>,
    pub tombstones: Vec<Tombstone>,
}
/// A conversation the user deleted, so that a restore doesn't bring it back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tombstone {
    pub id: String,
    pub deleted_at: u64,
}
/// What an import did, for the user to read.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub added: usize,
    /// Already on this device with the same content.
    pub unchanged: usize,
    /// Already on this device with other content, which was kept.
    pub kept: usize,
    /// Deleted on this device earlier, so not restored.
    pub deleted: usize,
    /// Tasks that had not finished when the file was made.
    pub interrupted: usize,
}

fn storage(_: impl std::fmt::Display) -> String {
    "Flare Desk couldn't use its storage. Nothing was changed.".into()
}
fn damaged(what: &str) -> String {
    format!("This file can't be imported: {what}. Nothing was changed.")
}

pub fn export(store: &Store) -> Result<Export, String> {
    let snapshot = store.snapshot()?;
    let mut stmt = store
        .db
        .prepare("SELECT data FROM events ORDER BY task_id, sequence")
        .map_err(storage)?;
    let events = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(storage)?
        .map(|row| serde_json::from_str(&row.map_err(storage)?).map_err(storage))
        .collect::<Result<_, String>>()?;
    let mut stmt = store
        .db
        .prepare("SELECT id, deleted_at FROM tombstones ORDER BY id")
        .map_err(storage)?;
    let tombstones = stmt
        .query_map([], |r| {
            Ok(Tombstone {
                id: r.get(0)?,
                deleted_at: r.get(1)?,
            })
        })
        .map_err(storage)?
        .collect::<Result<_, _>>()
        .map_err(storage)?;
    let mut conversations = snapshot.conversations;
    let mut used_mail = HashSet::new();
    for c in &mut conversations {
        detach_messages(c);
        // A file is out of reach when the user disconnects Gmail.
        if forget_mail(c, &snapshot.tasks) {
            used_mail.insert(c.id.clone());
        }
    }
    let mut tasks = snapshot.tasks;
    let forgotten = |task: &&mut Task| used_mail.contains(&task.conversation_id);
    tasks.iter_mut().filter(forgotten).for_each(forget_error);
    tasks.iter_mut().for_each(detach);
    let mut approvals = snapshot.approvals;
    approvals.iter_mut().for_each(|a| a.decided_by = None);
    let file = Export {
        format: FORMAT.into(),
        version: EXPORT_VERSION,
        app_version: env!("CARGO_PKG_VERSION").into(),
        exported_at: now(),
        device_id: snapshot.device_id,
        conversations,
        tasks,
        events,
        approvals,
        tombstones,
    };
    // Never hand over a backup that this version would refuse to restore.
    validate(&file).map_err(|_| "Your history has a record that can't be exported.".to_string())?;
    Ok(file)
}

/// Removes what ties a task to this device's folders, files and paired phones.
fn detach(task: &mut Task) {
    task.remote = None;
    // It names the phone. The file still needs a key that no other task has,
    // and one from a file must never answer a phone's request.
    if task.idempotency_key.starts_with(REMOTE_KEY) {
        task.idempotency_key = format!("exported:{}", task.id);
    }
    task.grant_id = None;
    task.settings.model_path = None;
    task.settings.tokenizer_path = None;
}

/// Forgets which phone wrote a message, but not that one did: retrying it has
/// the same limits wherever the history is restored.
fn detach_messages(c: &mut Conversation) {
    for phone in c.messages.iter_mut().filter_map(|m| m.phone.as_mut()) {
        phone.clear();
    }
}

/// Reads a file completely, or says why it can't be used.
pub fn parse(raw: &[u8]) -> Result<Export, String> {
    let value: Value = serde_json::from_slice(raw)
        .map_err(|_| damaged("it isn't a complete Flare Desk export"))?;
    if value["format"] != FORMAT {
        return Err(damaged("it isn't a Flare Desk export"));
    }
    // Checked before the contents, which a newer version may have changed.
    match value["version"].as_u64() {
        Some(version) if version > EXPORT_VERSION => {
            return Err(
                "This file was made by a newer Flare Desk. Update the app, then import it again. Nothing was changed."
                    .into(),
            )
        }
        Some(EXPORT_VERSION) => {}
        _ => return Err(damaged("its version is missing or unknown")),
    }
    let file: Export =
        serde_json::from_value(value).map_err(|_| damaged("some of its records are damaged"))?;
    validate(&file)?;
    Ok(file)
}

fn validate(file: &Export) -> Result<(), String> {
    let unique = |ids: Vec<&str>| {
        let mut seen = HashSet::new();
        ids.into_iter().all(|id| !id.is_empty() && seen.insert(id))
    };
    if !unique(file.conversations.iter().map(|c| &*c.id).collect())
        || !unique(file.tasks.iter().map(|t| &*t.id).collect())
        || !unique(file.tasks.iter().map(|t| &*t.idempotency_key).collect())
        || !unique(file.approvals.iter().map(|a| &*a.id).collect())
        || !unique(file.tombstones.iter().map(|t| &*t.id).collect())
        || !unique(file.events.iter().map(|e| &*e.id).collect())
    {
        return Err(damaged("it has missing or repeated IDs"));
    }
    for c in &file.conversations {
        validate_conversation(c).map_err(|_| damaged("a conversation is damaged"))?;
    }
    let conversations: HashSet<&str> = file.conversations.iter().map(|c| &*c.id).collect();
    if file
        .tombstones
        .iter()
        .any(|t| conversations.contains(&*t.id) || t.deleted_at > MAX_INTEGER)
    {
        return Err(damaged("a deleted conversation is damaged"));
    }
    if file.tasks.iter().any(|t| {
        t.version != VERSION
            || t.sequence > MAX_INTEGER
            || !conversations.contains(&*t.conversation_id)
    }) {
        return Err(damaged("a task is damaged"));
    }
    let tasks: HashMap<&str, &Task> = file.tasks.iter().map(|t| (&*t.id, t)).collect();
    if file.events.iter().any(|e| {
        e.id != format!("{}:{}", e.task_id, e.sequence)
            || e.sequence == 0
            || tasks
                .get(&*e.task_id)
                .is_none_or(|t| e.sequence > t.sequence)
    }) {
        return Err(damaged("a task's history is damaged"));
    }
    if file
        .approvals
        .iter()
        .any(|a| !tasks.contains_key(&*a.task_id) || !APPROVAL_STATES.contains(&&*a.state))
    {
        return Err(damaged("an approval is damaged"));
    }
    Ok(())
}

/// Adds the conversations this device doesn't have, each with its tasks,
/// events and approvals, in one transaction. Repeating it adds nothing.
pub fn import(store: &mut Store, file: Export) -> Result<ImportReport, String> {
    validate(&file)?;
    let mut report = ImportReport::default();
    let tx = store.db.transaction().map_err(storage)?;
    let mut added = HashSet::new();
    let mut used_mail = HashSet::new();
    // The newest conversation comes first in the file and last in the table.
    for c in file.conversations.iter().rev() {
        let mut c = c.clone();
        detach_messages(&mut c);
        crate::text_actions::show_all(&mut c);
        crate::text_actions::check_again(&mut c, |_, _| false);
        if forget_mail(&mut c, &file.tasks) {
            used_mail.insert(c.id.clone());
        }
        let existing: Option<String> = tx
            .query_row("SELECT data FROM conversations WHERE id=?1", [&c.id], |r| {
                r.get(0)
            })
            .optional()
            .map_err(storage)?;
        if let Some(existing) = existing {
            let mut existing: Conversation = serde_json::from_str(&existing).map_err(storage)?;
            detach_messages(&mut existing);
            crate::text_actions::check_again(&mut existing, |_, _| false);
            forget_mail(&mut existing, &file.tasks);
            let value = |c: &Conversation| serde_json::to_value(c).map_err(storage);
            if value(&existing)? == value(&c)? {
                report.unchanged += 1;
            } else {
                report.kept += 1;
            }
        } else if exists(&tx, "tombstones", &c.id)? {
            report.deleted += 1;
        } else {
            insert(&tx, "INSERT INTO conversations VALUES(?1,?2)", &c.id, &c)?;
            added.insert(c.id);
            report.added += 1;
        }
    }
    let mut imported = HashSet::new();
    for task in &file.tasks {
        if !added.contains(&*task.conversation_id) {
            continue;
        }
        let mut task = task.clone();
        detach(&mut task);
        if used_mail.contains(&task.conversation_id) {
            forget_error(&mut task);
        }
        let unfinished =
            task.state.active() || task.state == Status::WaitingForApproval || task.needs_review;
        if unfinished {
            task.error = Some(
                if task.needs_review {
                    "Imported. Whether this task's last action finished is unknown, so check the file before you retry."
                } else {
                    "Imported before it finished. Retry to start a new attempt."
                }
                .into(),
            );
            task.state = Status::Interrupted;
            task.needs_review = false;
            task.cancellation = "imported".into();
            task.sequence += 1;
            report.interrupted += 1;
        }
        let taken: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 OR idempotency_key=?2)",
                [&task.id, &task.idempotency_key],
                |r| r.get(0),
            )
            .map_err(storage)?;
        if taken {
            return Err(damaged("a task belongs to another conversation here"));
        }
        tx.execute(
            "INSERT INTO tasks VALUES(?1,?2,?3)",
            params![
                task.id,
                task.idempotency_key,
                serde_json::to_string(&task).map_err(storage)?
            ],
        )
        .map_err(storage)?;
        if unfinished {
            insert_event(
                &tx,
                &Event {
                    id: format!("{}:{}", task.id, task.sequence),
                    task_id: task.id.clone(),
                    sequence: task.sequence,
                    state: task.state,
                    kind: "imported".into(),
                },
            )?;
        }
        imported.insert(task.id);
    }
    for event in file.events.iter().filter(|e| imported.contains(&e.task_id)) {
        insert_event(&tx, event)?;
    }
    for approval in &file.approvals {
        if !imported.contains(&approval.task_id) {
            continue;
        }
        if exists(&tx, "approvals", &approval.id)? {
            return Err(damaged("an approval belongs to another task here"));
        }
        let mut approval = approval.clone();
        approval.decided_by = None;
        // An open decision must not carry over: nothing here may still run.
        if matches!(&*approval.state, "pending" | "approved") {
            approval.state = "expired".into();
            approval.decided_at.get_or_insert(now());
        }
        tx.execute(
            "INSERT INTO approvals VALUES(?1,?2,?3,?4)",
            params![
                approval.id,
                approval.task_id,
                approval.state,
                serde_json::to_string(&approval).map_err(storage)?
            ],
        )
        .map_err(storage)?;
    }
    // Deletions elsewhere never delete anything here; they only stop an older
    // file from bringing those conversations back.
    for tombstone in &file.tombstones {
        tx.execute(
            "INSERT OR IGNORE INTO tombstones SELECT ?1,?2 WHERE NOT EXISTS(SELECT 1 FROM conversations WHERE id=?1)",
            params![tombstone.id, tombstone.deleted_at],
        )
        .map_err(storage)?;
    }
    tx.commit().map_err(storage)?;
    store.changed();
    Ok(report)
}
fn exists(db: &Connection, table: &str, id: &str) -> Result<bool, String> {
    db.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id=?1)"),
        [id],
        |r| r.get(0),
    )
    .map_err(storage)
}
fn insert(db: &Connection, sql: &str, id: &str, data: &impl Serialize) -> Result<(), String> {
    db.execute(
        sql,
        params![id, serde_json::to_string(data).map_err(storage)?],
    )
    .map_err(storage)?;
    Ok(())
}
fn insert_event(db: &Connection, event: &Event) -> Result<(), String> {
    db.execute(
        "INSERT INTO events VALUES(?1,?2,?3,?4)",
        params![
            event.id,
            event.task_id,
            event.sequence,
            serde_json::to_string(event).map_err(storage)?
        ],
    )
    .map_err(storage)?;
    Ok(())
}

pub fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let unreadable = |_| "Flare Desk can't open that file. Nothing was changed.".to_string();
    let info = std::fs::metadata(path).map_err(unreadable)?;
    if !info.is_file() || info.len() > MAX_FILE_BYTES {
        return Err(damaged("it's too large to be a Flare Desk export"));
    }
    std::fs::read(path).map_err(unreadable)
}
/// Writes beside the target and renames, so a failure never leaves half a file
/// or damages one being replaced. Only the user's account can read the result.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let partial = path.with_file_name(format!(".flare-desk-{}.partial", id()));
    let write = || -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&partial)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&partial, path)
    };
    write().map_err(|_| {
        let _ = std::fs::remove_file(&partial);
        "The file couldn't be saved. Check the folder and the free space, then try again.".into()
    })
}

#[cfg(test)]
#[path = "export_tests.rs"]
mod tests;
