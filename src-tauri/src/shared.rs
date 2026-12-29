//! Text that another app shared with Flare Desk. The share extension leaves it
//! in a folder that only the extension and the app reach; the app takes each
//! one once. Only the user can then ask a model something about it.
use crate::capture::{tidy, Captured};
use serde::Deserialize;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

/// More than the extension writes: 40,000 characters, escaped as JSON.
const MAX_BYTES: u64 = 512 * 1024;

#[derive(Deserialize)]
struct Shared {
    text: String,
    more: bool,
}

/// Takes the oldest text and deletes it. One that can't be read is deleted too,
/// or it would come back forever. Nothing if none waits.
pub fn take(inbox: &Path) -> Result<Option<Captured>, String> {
    let Ok(entries) = fs::read_dir(inbox) else {
        // Nobody has shared anything yet.
        return Ok(None);
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|kind| kind == "json"))
        .collect();
    files.sort();
    for file in files {
        let text = read(&file);
        // First, so that a text is never handed out twice.
        fs::remove_file(&file).map_err(|_| "Shared text couldn't be taken. Try again.")?;
        if let Some(text) = text {
            return Ok(Some(text));
        }
    }
    Ok(None)
}
fn read(file: &Path) -> Option<Captured> {
    // A link could lead anywhere.
    if !fs::symlink_metadata(file).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    let open = fs::File::open(file).ok()?;
    open.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let shared: Shared = serde_json::from_slice(&bytes).ok()?;
    tidy(&shared.text, shared.more)
}

#[cfg(target_os = "ios")]
pub mod commands {
    use super::*;
    use tauri_plugin_capture::Capture;

    /// The next text that another app shared. Nothing if none waits.
    #[tauri::command]
    pub async fn capture_shared(
        capture: tauri::State<'_, Capture<tauri::Wry>>,
    ) -> Result<Option<Captured>, String> {
        // None if this build has no share extension.
        match capture.inbox().await {
            Some(inbox) => take(&inbox),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;
