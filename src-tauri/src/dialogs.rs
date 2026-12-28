//! System dialogs. On a computer they are sheets on Desk's one window, so they
//! take turns, whether they ask something or let the user choose a file.
use std::path::PathBuf;
#[cfg(desktop)]
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex, TryLockError,
    },
    time::{Duration, Instant},
};
#[cfg(desktop)]
use tauri::Manager;
use tauri::{AppHandle, Wry};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder, FilePath};

/// The label that Tauri gives the app's only window.
#[cfg(desktop)]
pub const WINDOW: &str = "main";

/// Between two dialogs. The second click of a double click on one must not press
/// a button of the next, which is in the same place.
#[cfg(desktop)]
const PAUSE: Duration = Duration::from_millis(1500);
#[cfg(desktop)]
struct Turns {
    /// When the last dialog was closed. Held while one is open.
    last: Mutex<Option<Instant>>,
    /// How many wait for their turn.
    waiting: AtomicUsize,
}
#[cfg(desktop)]
impl Turns {
    const fn new() -> Self {
        Self {
            last: Mutex::new(None),
            waiting: AtomicUsize::new(0),
        }
    }
    fn alone<T>(&self, wait: bool, show: impl FnOnce() -> T) -> Result<T, String> {
        let mut last = if wait {
            self.waiting.fetch_add(1, Ordering::SeqCst);
            let last = self.last.lock().unwrap_or_else(|e| e.into_inner());
            self.waiting.fetch_sub(1, Ordering::SeqCst);
            last
        } else {
            let open =
                || "Another window of Flare Desk is waiting for you. Finish with that first.";
            // Otherwise a page that opens one after another could keep a
            // question of a phone away.
            if self.waiting.load(Ordering::SeqCst) > 0 {
                return Err(open().into());
            }
            match self.last.try_lock() {
                Ok(last) => last,
                Err(TryLockError::Poisoned(e)) => e.into_inner(),
                Err(TryLockError::WouldBlock) => return Err(open().into()),
            }
        };
        if let Some(closed) = *last {
            std::thread::sleep(PAUSE.saturating_sub(closed.elapsed()));
        }
        let answer = show();
        *last = Some(Instant::now());
        Ok(answer)
    }
}
/// Shows one dialog at a time, whatever it is for, with a pause after each. If
/// another one is open or waits, it waits too or fails.
#[cfg(desktop)]
pub fn alone<T>(wait: bool, show: impl FnOnce() -> T) -> Result<T, String> {
    static TURNS: Turns = Turns::new();
    TURNS.alone(wait, show)
}

/// Lets the user choose a file or a folder. `show` says which. Nothing if they
/// cancelled. Blocks, so not for the main thread.
pub fn choose(
    app: &AppHandle,
    show: impl FnOnce(FileDialogBuilder<Wry>) -> Option<FilePath>,
) -> Result<Option<PathBuf>, String> {
    let dialog = app.dialog().file();
    #[cfg(desktop)]
    let chosen = {
        let window = app.get_webview_window(WINDOW);
        let window = window.ok_or("Flare Desk has no window to show your files in.")?;
        #[cfg(any(windows, target_os = "macos"))]
        let dialog = dialog.set_parent(&window);
        alone(false, || {
            // Unseen, it would keep the others waiting.
            let _ = window.unminimize();
            let _ = window.set_focus();
            show(dialog)
        })?
    };
    // A phone asks its questions elsewhere, and shows one picker at a time.
    #[cfg(mobile)]
    let chosen = show(dialog);
    let local = |path: FilePath| path.into_path();
    let chosen = chosen.map(local).transpose();
    chosen.map_err(|_| "Choose a file on this device.".into())
}

#[cfg(all(test, desktop))]
mod tests {
    use super::*;
    use std::sync::{mpsc::channel, Arc};

    #[test]
    fn dialogs_come_one_after_another_with_a_pause() {
        let turns = Arc::new(Turns::new());
        let (tell, told) = channel();
        let (close, closed) = channel::<()>();
        let open = turns.clone();
        let first = std::thread::spawn(move || {
            open.alone(true, || {
                tell.send(()).unwrap();
                closed.recv().unwrap();
                Instant::now()
            })
        });
        told.recv().unwrap();
        // What the page starts doesn't wait. A phone that is being paired does.
        assert!(turns.alone(false, || ()).is_err());
        let waits = turns.clone();
        let second = std::thread::spawn(move || waits.alone(true, Instant::now));
        std::thread::sleep(Duration::from_millis(50));
        assert!(!second.is_finished());
        close.send(()).unwrap();
        let ended = first.join().unwrap().unwrap();
        let shown = second.join().unwrap().unwrap();
        assert!(shown.duration_since(ended) >= PAUSE);
        // Also when the question comes after the other one was closed.
        let next = turns.alone(false, Instant::now).unwrap();
        assert!(next.duration_since(shown) >= PAUSE);
    }
    #[test]
    fn what_the_page_opens_never_gets_ahead_of_a_waiting_question() {
        let turns = Turns::new();
        // One waits, and the dialog before it has just been closed.
        turns.waiting.store(1, Ordering::SeqCst);
        assert!(turns.last.try_lock().is_ok());
        assert!(turns.alone(false, || ()).is_err());
        turns.waiting.store(0, Ordering::SeqCst);
        // Whoever waited is counted only until its turn.
        turns.alone(true, || ()).unwrap();
        assert_eq!(turns.waiting.load(Ordering::SeqCst), 0);
        assert!(turns.alone(false, || ()).is_ok());
    }
    /// The questions have their own checks in `phones.rs`.
    #[test]
    fn every_other_dialog_takes_its_turn_here() {
        for (name, source) in [
            ("lib.rs", include_str!("lib.rs")),
            ("gmail.rs", include_str!("gmail.rs")),
        ] {
            assert!(!source.contains(".dialog()"), "{name}");
            assert!(!source.contains("DialogExt"), "{name}");
        }
        // The page can't open one by itself.
        let allowed = include_str!("../capabilities/default.json");
        assert!(!allowed.contains("\"dialog:"));
        let here = include_str!("dialogs.rs")
            .split("mod tests")
            .next()
            .unwrap();
        let (_, choose) = here.split_once("pub fn choose(").unwrap();
        assert!(choose.contains("alone(false, "));
    }
}
