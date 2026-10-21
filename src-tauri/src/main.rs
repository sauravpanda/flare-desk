#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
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
fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let initialized = (|| -> Result<Arc<Host>, String> {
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
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let managed = window.state::<ManagedHost>();
                let active = managed
                    .get()
                    .ok()
                    .and_then(|h| h.snapshot().ok())
                    .is_some_and(|s| s.tasks.iter().any(|t| t.state.active()));
                if active {
                    // Keep the host alive and the window reachable from the taskbar/dock.
                    api.prevent_close();
                    let _ = window.minimize();
                }
            }
        })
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
