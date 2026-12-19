mod contract;
mod host;
mod runtime;
mod store;
use contract::*;
use host::Host;
use std::sync::Arc;
use tauri::Manager;

// Keep the UI available to explain startup/storage errors without overwriting data.
struct ManagedHost(Result<Arc<Host>, String>);
impl ManagedHost {
    fn get(&self) -> Result<&Arc<Host>, String> {
        self.0.as_ref().map_err(Clone::clone)
    }
}
#[tauri::command]
fn desk_initialize(
    host: tauri::State<ManagedHost>,
    legacy: Option<String>,
) -> Result<Snapshot, String> {
    let host = host.get()?;
    host.store.lock().unwrap().migrate(legacy)?;
    host.snapshot()
}
#[tauri::command]
fn desk_snapshot(host: tauri::State<ManagedHost>) -> Result<Snapshot, String> {
    host.get()?.snapshot()
}
#[tauri::command]
fn desk_capabilities(host: tauri::State<ManagedHost>) -> Result<Capabilities, String> {
    Ok(host.get()?.capabilities())
}
#[tauri::command]
fn desk_submit(host: tauri::State<ManagedHost>, input: Submit) -> Result<Task, String> {
    host.get()?.submit(input)
}
#[tauri::command]
fn desk_cancel(host: tauri::State<ManagedHost>, task_id: String) -> Result<(), String> {
    host.get()?.cancel(&task_id)
}
#[tauri::command]
fn desk_settings(host: tauri::State<ManagedHost>, settings: Settings) -> Result<(), String> {
    host.get()?.store.lock().unwrap().settings(settings)
}
#[tauri::command]
fn desk_delete(host: tauri::State<ManagedHost>, conversation_id: String) -> Result<(), String> {
    host.get()?.store.lock().unwrap().delete(&conversation_id)
}
/// Shared entry point. Desktop calls it from `main.rs`; iOS/Android call the
/// generated `start_app` symbol that `mobile_entry_point` exports.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let initialized = (|| -> Result<Arc<Host>, String> {
                // Desktop: the OS per-user app data folder. iOS: the app sandbox's
                // Library/Application Support (backed up, not purgeable like Caches).
                let directory = app
                    .path()
                    .app_data_dir()
                    .map_err(|_| "Application data directory is unavailable")?;
                std::fs::create_dir_all(&directory)
                    .map_err(|_| "Application data directory cannot be created")?;
                Host::new(
                    store::Store::open(&directory.join("desk-v1.sqlite3"))?,
                    Arc::new(runtime::FlareHttp),
                )
            })();
            app.manage(ManagedHost(initialized));
            #[cfg(target_os = "ios")]
            edge_to_edge(app);
            Ok(())
        })
        .on_window_event(on_window_event)
        .invoke_handler(tauri::generate_handler![
            desk_initialize,
            desk_snapshot,
            desk_capabilities,
            desk_submit,
            desk_cancel,
            desk_settings,
            desk_delete
        ])
        .run(tauri::generate_context!())
        .expect("failed to run Flare Desk");
}

// Desktop windows can be minimized, so closing one during work keeps the native
// host (and its worker) alive and the window reachable from the taskbar/dock.
#[cfg(desktop)]
fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
        let managed = window.state::<ManagedHost>();
        let active = managed
            .get()
            .ok()
            .and_then(|h| h.snapshot().ok())
            .is_some_and(|s| s.tasks.iter().any(|t| t.state.active()));
        if active {
            api.prevent_close();
            let _ = window.minimize();
        }
    }
}

// Mobile apps have no "keep running when the window closes": the OS suspends a
// backgrounded app and may kill it without notice. Interrupt executing work when
// the app resigns active so it ends the way restart recovery ends it (partial
// output kept, task interrupted, explicit retry). If the process is killed
// before the worker settles, the committed cancellation intent is recovered as
// interrupted on next launch.
// TODO(mobile-background): request background execution time (iOS
// beginBackgroundTask / BGProcessingTask, an Android foreground service) once
// inference runs in-process, so short generations can finish instead of being
// interrupted.
#[cfg(mobile)]
fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    if let tauri::WindowEvent::Suspended = event {
        if let Ok(host) = window.state::<ManagedHost>().get() {
            let _ = host.interrupt(
                "Flare Desk left the foreground, so this response was interrupted. Retry explicitly to start a new attempt.",
            );
        }
    }
}

// WKWebView insets its scroll view by the safe areas by default, which leaves
// the layout viewport short of the screen under `viewport-fit=cover`. Let the
// page own the full screen; the CSS pads with env(safe-area-inset-*) instead.
#[cfg(target_os = "ios")]
fn edge_to_edge(app: &tauri::App) {
    use objc2::{msg_send, runtime::AnyObject};
    const UI_SCROLL_VIEW_CONTENT_INSET_ADJUSTMENT_NEVER: isize = 2;
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let _ = window.with_webview(|platform| unsafe {
        let webview = platform.inner().cast::<AnyObject>();
        let scroll_view: *mut AnyObject = msg_send![webview, scrollView];
        let _: () = msg_send![
            scroll_view,
            setContentInsetAdjustmentBehavior: UI_SCROLL_VIEW_CONTENT_INSET_ADJUSTMENT_NEVER
        ];
    });
}
