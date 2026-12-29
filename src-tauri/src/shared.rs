//! Text that another app shared with Flare Desk. The share extension leaves it
//! in a folder that only the extension and the app reach. A text stays there
//! until the page says that it has it, so it can come twice but is never lost.
//! Only the user can then ask a model something about it.
use crate::capture::{tidy, Captured};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

/// More than the extension ever writes: 40,000 characters, each at most 6 bytes
/// as JSON.
const MAX_BYTES: u64 = 512 * 1024;

const LATER: &str = "Shared text can't be read just now. Try again.";

#[derive(Deserialize)]
struct Shared {
    text: String,
    more: bool,
    #[serde(default)]
    empty: usize,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Waiting {
    /// For `done`. It says nothing to the page.
    pub id: String,
    #[serde(flatten)]
    pub captured: Captured,
}

enum Unread {
    /// It can never be read.
    Broken,
    /// Perhaps later, for example once the phone is unlocked.
    Later,
}
impl From<std::io::Error> for Unread {
    fn from(_: std::io::Error) -> Self {
        Self::Later
    }
}

/// The oldest text, which stays where it is. Nothing if none waits. One that is
/// broken is deleted, or it would come back forever.
pub fn next(inbox: &Path) -> Result<Option<Waiting>, String> {
    let mut later = false;
    for (id, file) in files(inbox)? {
        match read(&file) {
            Ok(captured) => return Ok(Some(Waiting { id, captured })),
            Err(Unread::Broken) => {
                let _ = fs::remove_file(&file);
            }
            // Only one that is still there can come later.
            Err(Unread::Later) => later |= fs::symlink_metadata(&file).is_ok(),
        }
    }
    if later {
        return Err(LATER.into());
    }
    Ok(None)
}
/// Deletes the text with this id. The page sends the id, so it is only compared
/// with what is there and never becomes part of a path. Nothing if it is gone.
pub fn done(inbox: &Path, id: &str) -> Result<(), String> {
    let found = files(inbox)?.into_iter().find(|(known, _)| known == id);
    match found.map(|(_, file)| fs::remove_file(file)) {
        Some(Err(error)) if error.kind() != ErrorKind::NotFound => {
            Err("Shared text couldn't be deleted. Try again.".into())
        }
        _ => Ok(()),
    }
}

/// The oldest first, each with its id.
fn files(inbox: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let entries = match fs::read_dir(inbox) {
        Ok(entries) => entries,
        // Nobody has shared anything yet.
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(vec![]),
        Err(_) => return Err(LATER.into()),
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry.map_err(|_| LATER)?.path();
        if path.extension().is_some_and(|kind| kind == "json") {
            if let Some(id) = path.file_stem().and_then(|name| name.to_str()) {
                files.push((id.to_string(), path));
            }
        }
    }
    files.sort();
    Ok(files)
}
fn read(file: &Path) -> Result<Captured, Unread> {
    // A link could lead anywhere.
    if !fs::symlink_metadata(file)?.is_file() {
        return Err(Unread::Broken);
    }
    let mut bytes = Vec::new();
    let open = fs::File::open(file)?;
    open.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Unread::Broken);
    }
    let shared: Shared = serde_json::from_slice(&bytes).map_err(|_| Unread::Broken)?;
    let captured = tidy(&shared.text, shared.more).ok_or(Unread::Broken)?;
    Ok(Captured {
        empty: shared.empty,
        ..captured
    })
}

#[cfg(target_os = "ios")]
pub mod commands {
    use super::*;
    use tauri_plugin_capture::Capture;

    type Native<'a> = tauri::State<'a, Capture<tauri::Wry>>;

    /// The oldest text that another app shared. Nothing if none waits, or if this
    /// build has no share extension.
    #[tauri::command]
    pub async fn capture_shared(capture: Native<'_>) -> Result<Option<Waiting>, String> {
        capture.inbox().await.map_or(Ok(None), |inbox| next(&inbox))
    }
    /// The page has the text, so it can go.
    #[tauri::command]
    pub async fn capture_shared_done(capture: Native<'_>, id: String) -> Result<(), String> {
        let inbox = capture.inbox().await;
        inbox.map_or(Ok(()), |inbox| done(&inbox, &id))
    }
}

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;
