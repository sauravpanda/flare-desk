// The phone's side of phone access, which isn't finished: no release build
// contains it.
#[cfg(any(test, all(mobile, debug_assertions)))]
#[allow(dead_code)]
mod companion;
// Text from the camera or a photo, which only phones and tablets have so far.
#[allow(dead_code)]
mod capture;
// Measures the on-device model on a real phone. No release build has it.
#[cfg(any(test, all(target_os = "ios", debug_assertions)))]
#[cfg_attr(test, allow(dead_code))]
mod context_check;
mod contract;
// Records of paired phones and laptops. Release builds have no gateway and no
// phone client yet.
#[allow(dead_code)]
mod devices;
mod diagnostics;
mod dialogs;
mod export;
// Phone access isn't finished, so release builds don't contain its server. In a
// debug build it also needs the developer switch below.
#[cfg(all(desktop, any(test, debug_assertions)))]
#[allow(dead_code)]
mod gateway;
// Reading Gmail isn't finished, so release builds don't contain it.
#[cfg(all(target_os = "macos", any(test, debug_assertions)))]
mod gmail;
#[cfg(all(target_os = "macos", any(test, debug_assertions)))]
mod gmail_api;
#[cfg(all(target_os = "macos", any(test, debug_assertions)))]
mod gmail_auth;
mod host;
#[cfg(test)]
mod http_tests;
// Keys for phone access, which release builds don't have yet.
#[allow(dead_code)]
mod keys;
// What the phone's screens show about the laptop, wherever its client is.
#[cfg(any(test, all(mobile, debug_assertions)))]
#[cfg_attr(test, allow(dead_code))]
mod laptop;
// Tries an approval key without a laptop. No release build has it.
#[cfg(any(test, all(target_os = "ios", debug_assertions)))]
#[cfg_attr(test, allow(dead_code))]
mod approval_key_test;
// Tries a phone's key while the phone is locked. No release build has it.
#[cfg(any(test, all(target_os = "ios", debug_assertions)))]
#[cfg_attr(test, allow(dead_code))]
mod lock_test;
#[cfg(all(target_os = "macos", any(test, debug_assertions)))]
mod mail_html;
#[cfg(all(target_os = "macos", any(test, debug_assertions)))]
mod mail_question;
#[cfg(all(target_os = "macos", any(test, debug_assertions)))]
mod mail_text;
mod memory;
mod models;
mod note_request;
// Phone tools: the registry and executor the host will use once phone control
// joins the model loop. Not called by the host yet.
#[allow(dead_code)]
mod phone_tools;
// What a paired phone and its laptop exchange. Release builds have no gateway
// and no phone client yet.
#[allow(dead_code)]
mod remote;
// The laptop's controls for paired phones, wherever the gateway is.
#[allow(dead_code)]
mod phone_folders;
#[cfg(all(desktop, debug_assertions))]
mod phones;
// The note on the phone's screen that its user is asked to approve.
#[cfg(any(test, all(mobile, debug_assertions)))]
#[allow(dead_code)]
mod review;
mod runtime;
// Text that other apps share, which only phones and tablets have so far.
#[allow(dead_code)]
mod shared;
mod store;
mod text_actions;
mod tools;
#[cfg(all(test, desktop))]
mod window_tests;
use contract::*;
use host::Host;
use models::{Downloads, ModelsView};
use runtime::{FlareNative, ModelFiles, ModelInfo};
use std::{path::PathBuf, sync::Arc};
use tauri::{Emitter, Manager};

// Keep the UI available to explain startup/storage errors without overwriting data.
struct ManagedHost(Result<Arc<Host>, String>);
// Shares the loaded engine with the host's runtime, so a model checked in
// Settings is the one the next message uses.
struct ManagedNative {
    engine: FlareNative,
    models: Result<PathBuf, String>,
    downloads: Result<Arc<Downloads>, String>,
}
impl ManagedNative {
    fn downloads(&self) -> Result<&Arc<Downloads>, String> {
        self.downloads.as_ref().map_err(Clone::clone)
    }
}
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
/// About how many tokens a text takes, to compare with the `inputTokens` of the
/// capabilities. Meant to be too high rather than too low.
#[tauri::command]
fn desk_text_tokens(text: String) -> usize {
    tools::estimate_tokens(&text)
}
#[tauri::command]
fn desk_capabilities(host: tauri::State<ManagedHost>) -> Result<Capabilities, String> {
    host.get()?.capabilities()
}
/// Loads a model and tokenizer into the on-device engine, so Settings can
/// report whether the engine accepts them before they are saved.
#[tauri::command]
async fn desk_check_model(
    native: tauri::State<'_, ManagedNative>,
    model_path: String,
    tokenizer_path: String,
) -> Result<ModelInfo, String> {
    native
        .engine
        .prepare(ModelFiles {
            model: local_path(&model_path)?,
            tokenizer: local_path(&tokenizer_path)?,
        })
        .await
}
#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum ModelPart {
    Model,
    Tokenizer,
}
/// Lets the user choose a file of their own model. Nothing if they cancelled.
#[tauri::command]
async fn desk_choose_file(
    app: tauri::AppHandle,
    part: ModelPart,
) -> Result<Option<String>, String> {
    let (title, kind, extension) = match part {
        ModelPart::Model => ("Choose a GGUF model", "GGUF model", "gguf"),
        ModelPart::Tokenizer => ("Choose tokenizer.json", "Tokenizer", "json"),
    };
    tauri::async_runtime::spawn_blocking(move || {
        let path = dialogs::choose(&app, |dialog| {
            let dialog = dialog.set_title(title);
            // iOS and Android have no file type for .gguf, so it would be hidden.
            let dialog = if cfg!(desktop) {
                dialog.add_filter(kind, &[extension])
            } else {
                dialog
            };
            dialog.blocking_pick_file()
        });
        Ok(path?.map(|path| path.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|_| "Flare Desk can't show your files right now.".to_string())?
}
/// Resolves a file the user picked into a path the engine can keep opening.
/// Phones hand the app a temporary copy, so mobile imports it into the app's
/// own data folder; desktops use the file where it is.
#[tauri::command]
async fn desk_use_file(
    native: tauri::State<'_, ManagedNative>,
    path: String,
) -> Result<String, String> {
    let source = local_path(&path)?;
    if !source.is_file() {
        return Err("Flare can't open that file. Choose it again.".into());
    }
    if cfg!(desktop) {
        return Ok(source.to_string_lossy().into_owned());
    }
    let models = native.models.clone()?;
    tauri::async_runtime::spawn_blocking(move || import(&source, &models))
        .await
        .map_err(|_| "Importing the file failed.".to_string())?
}
fn local_path(input: &str) -> Result<PathBuf, String> {
    let invalid = || "Choose a file on this device.".to_string();
    if input.starts_with("file:") {
        return reqwest::Url::parse(input)
            .map_err(|_| invalid())?
            .to_file_path()
            .map_err(|_| invalid());
    }
    let path = PathBuf::from(input);
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(invalid())
    }
}
fn import(source: &std::path::Path, models: &std::path::Path) -> Result<String, String> {
    let name = source.file_name().ok_or("Choose a file on this device.")?;
    let target = models.join(name);
    if source != target {
        std::fs::create_dir_all(models).map_err(|_| "The models folder cannot be created.")?;
        // Copy beside the target, then rename, so an interrupted import never
        // leaves a truncated model under the real name.
        let partial = target.with_extension("partial");
        std::fs::copy(source, &partial).map_err(|_| {
            let _ = std::fs::remove_file(&partial);
            "Importing the file failed. Check that the device has enough free space."
        })?;
        std::fs::rename(&partial, &target).map_err(|_| "Importing the file failed.")?;
        // The picker hands over a copy in the app's temporary folder; drop it,
        // but never delete a file the app does not own.
        let temp = std::env::temp_dir().canonicalize();
        if let (Ok(temp), Ok(source)) = (temp, source.canonicalize()) {
            if source.starts_with(temp) {
                let _ = std::fs::remove_file(source);
            }
        }
    }
    Ok(target.to_string_lossy().into_owned())
}
/// The model catalog with what is installed or downloading, and free space.
#[tauri::command]
fn desk_models(native: tauri::State<ManagedNative>) -> Result<ModelsView, String> {
    Ok(native.downloads()?.list())
}
/// Starts or resumes a catalog download after an explicit tap. Progress
/// arrives as `model-download` events.
#[tauri::command]
fn desk_download_model(native: tauri::State<ManagedNative>, id: String) -> Result<(), String> {
    native.downloads()?.start(&id)
}
#[tauri::command]
fn desk_pause_download(native: tauri::State<ManagedNative>, id: String) -> Result<(), String> {
    native.downloads()?.pause(&id);
    Ok(())
}
#[tauri::command]
fn desk_cancel_download(native: tauri::State<ManagedNative>, id: String) -> Result<(), String> {
    native.downloads()?.cancel(&id)
}
/// Checks an installed model against its published checksums. Progress and the
/// result arrive as `model-download` events.
#[tauri::command]
fn desk_verify_model(native: tauri::State<ManagedNative>, id: String) -> Result<(), String> {
    native.downloads()?.check(&id)
}
#[tauri::command]
fn desk_stop_verify(native: tauri::State<ManagedNative>, id: String) -> Result<(), String> {
    native.downloads()?.stop_check(&id);
    Ok(())
}
/// Replaces the damaged files of a model after an explicit tap, first
/// unloading it if the engine holds it.
#[tauri::command]
async fn desk_repair_model(
    native: tauri::State<'_, ManagedNative>,
    id: String,
) -> Result<(), String> {
    let downloads = native.downloads()?.clone();
    native.engine.unload_within(downloads.model_dir(&id)).await;
    downloads.repair(&id)
}
/// Deletes a downloaded model, first unloading it if the engine holds it.
#[tauri::command]
async fn desk_delete_model(
    native: tauri::State<'_, ManagedNative>,
    id: String,
) -> Result<(), String> {
    let downloads = native.downloads()?.clone();
    let dir = downloads.model_dir(&id);
    native.engine.unload_within(dir).await;
    downloads.delete(&id)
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
fn desk_delete(host: tauri::State<ManagedHost>, conversation_id: String) -> Result<bool, String> {
    host.get()?.store.lock().unwrap().delete(&conversation_id)
}
/// Lets the user choose a folder and shares it with the file tools, on this
/// device only. The page can't name one. Nothing if they cancelled.
#[cfg(desktop)]
#[tauri::command]
async fn desk_share_folder(
    app: tauri::AppHandle,
    host: tauri::State<'_, ManagedHost>,
) -> Result<Option<Grant>, String> {
    let host = host.get()?.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let path = dialogs::choose(&app, |dialog| {
            let dialog = dialog.set_title("Share a folder with Flare");
            dialog.blocking_pick_folder()
        });
        path?
            .map(|path| host.grant_folder(&path.to_string_lossy()))
            .transpose()
    })
    .await
    .map_err(|_| "The folder couldn't be shared.".to_string())?
}
#[tauri::command]
fn desk_revoke_grant(host: tauri::State<ManagedHost>, grant_id: String) -> Result<(), String> {
    host.get()?.revoke_grant(&grant_id)
}
/// The user approved a proposed action; the task resumes and applies it.
#[tauri::command]
fn desk_approve(host: tauri::State<ManagedHost>, approval_id: String) -> Result<(), String> {
    host.get()?.approve(&approval_id)
}
#[tauri::command]
fn desk_deny(host: tauri::State<ManagedHost>, approval_id: String) -> Result<(), String> {
    host.get()?.deny(&approval_id)
}
/// Looks at the file of an action whose outcome is unknown; changes nothing.
#[tauri::command]
async fn desk_check_action(
    host: tauri::State<'_, ManagedHost>,
    task_id: String,
) -> Result<ActionCheck, String> {
    let host = host.get()?.clone();
    host.check_action(&task_id).await
}
/// The user said whether an action with an unknown outcome was saved.
#[tauri::command]
fn desk_settle_action(
    host: tauri::State<ManagedHost>,
    task_id: String,
    outcome: ReviewOutcome,
) -> Result<(), String> {
    host.get()?.settle_action(&task_id, outcome)
}
/// What "Save as note" would write for an answer, for the user to edit.
#[tauri::command]
fn desk_note_draft(
    host: tauri::State<ManagedHost>,
    conversation_id: String,
    message_id: String,
    grant_id: String,
) -> Result<NoteDraft, String> {
    host.get()?
        .note_draft(&conversation_id, &message_id, &grant_id)
}
/// The user asked to save an answer as a note; the write still needs approval.
#[tauri::command]
fn desk_save_note(host: tauri::State<ManagedHost>, input: SaveNote) -> Result<Task, String> {
    host.get()?.save_note(input)
}
/// Saves the history to a file the user picks. The host opens the dialog, so
/// the page never names a path to write. Returns false when it was cancelled.
#[tauri::command]
async fn desk_export(
    app: tauri::AppHandle,
    host: tauri::State<'_, ManagedHost>,
) -> Result<bool, String> {
    let host = host.get()?.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let path = dialogs::choose(&app, |dialog| {
            dialog
                .set_file_name("flare-desk-export.json")
                .add_filter("Flare Desk export", &["json"])
                .blocking_save_file()
        });
        let Some(path) = path? else {
            return Ok(false);
        };
        let file = export::export(&host.store.lock().unwrap())?;
        let bytes = serde_json::to_vec_pretty(&file).map_err(|_| "The export failed.")?;
        export::write_file(&path, &bytes)?;
        Ok(true)
    })
    .await
    .map_err(|_| "The export failed.".to_string())?
}
/// Restores history from a file the user picks. Returns nothing when it was
/// cancelled.
#[tauri::command]
async fn desk_import(
    app: tauri::AppHandle,
    host: tauri::State<'_, ManagedHost>,
) -> Result<Option<export::ImportReport>, String> {
    let host = host.get()?.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let path = dialogs::choose(&app, |dialog| {
            let dialog = dialog.add_filter("Flare Desk export", &["json"]);
            dialog.blocking_pick_file()
        });
        let Some(path) = path? else {
            return Ok(None);
        };
        let file = export::parse(&export::read_file(&path)?)?;
        // Refuses while storage is known to be broken.
        host.snapshot()?;
        let mut store = host.store.lock().unwrap();
        export::import(&mut store, file).map(Some)
    })
    .await
    .map_err(|_| "The import failed. Nothing was changed.".to_string())?
}
/// The diagnostic report as the exact text to show and save. Works without
/// storage, so a start-up failure can be reported too.
#[tauri::command]
fn desk_diagnostics(
    host: tauri::State<ManagedHost>,
    native: tauri::State<ManagedNative>,
) -> Result<String, String> {
    let snapshot = host.get().and_then(|host| host.snapshot());
    let models = native.downloads().ok().map(|downloads| downloads.list());
    let report = diagnostics::report(snapshot.as_ref().map_err(|e| e.as_str()), models.as_ref());
    serde_json::to_string_pretty(&report).map_err(|_| "The report failed.".into())
}
/// Saves the report the user was shown, unchanged, to a file they pick.
/// Returns false when it was cancelled.
#[tauri::command]
async fn desk_save_diagnostics(app: tauri::AppHandle, text: String) -> Result<bool, String> {
    if text.len() > diagnostics::MAX_BYTES {
        return Err("The report is too large to save.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let path = dialogs::choose(&app, |dialog| {
            dialog
                .set_file_name("flare-desk-diagnostics.json")
                .add_filter("Diagnostic report", &["json"])
                .blocking_save_file()
        });
        let Some(path) = path? else {
            return Ok(false);
        };
        export::write_file(&path, text.as_bytes())?;
        Ok(true)
    })
    .await
    .map_err(|_| "The report couldn't be saved.".to_string())?
}
/// Matches the native window chrome to the page's theme: the title bar on
/// desktop, the status bar and system sheets on iOS. `None` follows the system.
#[tauri::command]
fn desk_appearance(window: tauri::WebviewWindow, theme: Option<Appearance>) {
    let theme = match theme {
        Some(Appearance::Light) => Some(tauri::Theme::Light),
        Some(Appearance::Dark) => Some(tauri::Theme::Dark),
        _ => None,
    };
    #[cfg(desktop)]
    let _ = window.set_theme(theme);
    #[cfg(target_os = "ios")]
    override_interface_style(&window, theme);
    #[cfg(not(any(desktop, target_os = "ios")))]
    let _ = (window, theme);
}
/// iOS has no window theme API, so set the UIKit trait override directly. The
/// status bar's default style follows it: dark text in light, light in dark.
#[cfg(target_os = "ios")]
fn override_interface_style(window: &tauri::WebviewWindow, theme: Option<tauri::Theme>) {
    use objc2::{msg_send, runtime::AnyObject};
    // UIUserInterfaceStyle: Unspecified, Light, Dark.
    let style: isize = match theme {
        Some(tauri::Theme::Light) => 1,
        Some(tauri::Theme::Dark) => 2,
        _ => 0,
    };
    let _ = window.with_webview(move |platform| unsafe {
        let webview = platform.inner().cast::<AnyObject>();
        let ui_window: *mut AnyObject = msg_send![webview, window];
        if !ui_window.is_null() {
            let _: () = msg_send![ui_window, setOverrideUserInterfaceStyle: style];
        }
        let controller = platform.view_controller().cast::<AnyObject>();
        if !controller.is_null() {
            let _: () = msg_send![controller, setOverrideUserInterfaceStyle: style];
            let _: () = msg_send![controller, setNeedsStatusBarAppearanceUpdate];
        }
    });
}
/// Shared entry point. Desktop calls it from `main.rs`; iOS/Android call the
/// generated `start_app` symbol that `mobile_entry_point` exports.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let native = FlareNative::new(
        runtime::ContextRule::platform(),
        FlareNative::platform_threads(),
    );
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_phone::init());
    // The camera, for a laptop's pairing code.
    #[cfg(all(target_os = "ios", debug_assertions))]
    let builder = builder.plugin(tauri_plugin_barcode_scanner::init());
    #[cfg(target_os = "ios")]
    let builder = builder.plugin(tauri_plugin_capture::init());
    builder
        .setup(move |app| {
            let data = app.path().app_data_dir();
            let models = data
                .as_ref()
                .map(|d| d.join("models"))
                .map_err(|_| "Application data directory is unavailable".to_string());
            let handle = app.handle().clone();
            let downloads = models.clone().and_then(|root| {
                Ok(Arc::new(Downloads::new(
                    root,
                    models::catalog().to_vec(),
                    models::pinned_client()?,
                    Arc::new(move |progress| {
                        let _ = handle.emit("model-download", progress);
                    }),
                )))
            });
            if let Ok(downloads) = &downloads {
                native.set_guard(Arc::new(models::CatalogGuard(downloads.clone())));
            }
            #[cfg(all(target_os = "ios", debug_assertions))]
            let check_models = models.clone();
            app.manage(ManagedNative {
                engine: native.clone(),
                models,
                downloads,
            });
            #[cfg(target_os = "ios")]
            let engine = native.clone();
            // Decided before the conversations are opened: the check leaves them alone.
            #[cfg(all(target_os = "ios", debug_assertions))]
            let checking = context_check::commands::start(app, check_models);
            #[cfg(not(all(target_os = "ios", debug_assertions)))]
            let checking = false;
            let initialized = (|| -> Result<Arc<Host>, String> {
                if checking {
                    return Err("Flare Desk was started to measure its on-device model.".into());
                }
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
                    Arc::new(runtime::Runtimes {
                        http: runtime::FlareHttp,
                        native,
                    }),
                )
            })();
            #[cfg(all(desktop, debug_assertions, not(test)))]
            if let Ok(host) = &initialized {
                phone_access(app, host.clone());
            }
            #[cfg(all(target_os = "macos", debug_assertions, not(test)))]
            if let Ok(host) = &initialized {
                if let Err(error) = gmail::commands::start(app, host) {
                    eprintln!("Gmail is off: {error}");
                }
            }
            #[cfg(all(mobile, debug_assertions))]
            if let Ok(host) = &initialized {
                laptop::commands::start(app, host.clone());
            }
            #[cfg(all(target_os = "ios", debug_assertions))]
            lock_test::commands::start(app);
            #[cfg(target_os = "ios")]
            if let Ok(host) = &initialized {
                free_memory_when_asked(host.clone(), engine);
            }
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
            desk_text_tokens,
            desk_submit,
            desk_cancel,
            desk_settings,
            desk_delete,
            #[cfg(desktop)]
            desk_share_folder,
            desk_revoke_grant,
            desk_approve,
            desk_deny,
            desk_check_action,
            desk_settle_action,
            desk_note_draft,
            desk_save_note,
            desk_export,
            desk_import,
            desk_diagnostics,
            desk_save_diagnostics,
            desk_check_model,
            desk_choose_file,
            desk_use_file,
            desk_models,
            desk_download_model,
            desk_pause_download,
            desk_cancel_download,
            desk_delete_model,
            desk_verify_model,
            desk_stop_verify,
            desk_repair_model,
            desk_appearance,
            #[cfg(target_os = "ios")]
            capture::commands::capture_scan,
            #[cfg(target_os = "ios")]
            capture::commands::capture_photo,
            #[cfg(target_os = "ios")]
            shared::commands::capture_shared,
            #[cfg(target_os = "ios")]
            shared::commands::capture_shared_done,
            #[cfg(all(desktop, debug_assertions))]
            phones::phones_status,
            #[cfg(all(desktop, debug_assertions))]
            phones::phones_setup,
            #[cfg(all(desktop, debug_assertions))]
            phones::phones_turn_on,
            #[cfg(all(desktop, debug_assertions))]
            phones::phones_retry,
            #[cfg(all(desktop, debug_assertions))]
            phones::phones_turn_off,
            #[cfg(all(desktop, debug_assertions))]
            phones::phones_rename,
            #[cfg(all(desktop, debug_assertions))]
            phones::phones_remove,
            #[cfg(all(desktop, debug_assertions))]
            phones::phones_reset,
            #[cfg(all(desktop, debug_assertions))]
            phones::phones_pair,
            #[cfg(all(desktop, debug_assertions))]
            phones::phones_end_pairing,
            #[cfg(all(desktop, debug_assertions))]
            phones::phones_ask_approving,
            #[cfg(all(desktop, debug_assertions))]
            phones::phones_stop_approving,
            #[cfg(all(desktop, debug_assertions))]
            phones::phones_dismiss_request,
            #[cfg(all(desktop, debug_assertions))]
            phones::phones_ask_folder,
            #[cfg(all(desktop, debug_assertions))]
            phones::phones_stop_folder,
            #[cfg(all(target_os = "macos", debug_assertions, not(test)))]
            gmail::commands::gmail_status,
            #[cfg(all(target_os = "macos", debug_assertions, not(test)))]
            gmail::commands::gmail_set_client,
            #[cfg(all(target_os = "macos", debug_assertions, not(test)))]
            gmail::commands::gmail_choose_client,
            #[cfg(all(target_os = "macos", debug_assertions, not(test)))]
            gmail::commands::gmail_drop_client,
            #[cfg(all(target_os = "macos", debug_assertions, not(test)))]
            gmail::commands::gmail_open_setup,
            #[cfg(all(target_os = "macos", debug_assertions, not(test)))]
            gmail::commands::gmail_remove_client,
            #[cfg(all(target_os = "macos", debug_assertions, not(test)))]
            gmail::commands::gmail_sign_in,
            #[cfg(all(target_os = "macos", debug_assertions, not(test)))]
            gmail::commands::gmail_cancel,
            #[cfg(all(target_os = "macos", debug_assertions, not(test)))]
            gmail::commands::gmail_disconnect,
            #[cfg(all(target_os = "macos", debug_assertions, not(test)))]
            gmail::commands::gmail_ask,
            #[cfg(all(target_os = "macos", debug_assertions, not(test)))]
            gmail::commands::gmail_open,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_status,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_pair,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_ask_again,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_end_pairing,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_dismiss_notice,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_refresh,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_older,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_folders,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_watch,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_unwatch,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_stop,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_send,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_send_again,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_dismiss,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_renew,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_forget,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_background,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_foreground,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_review,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_end_review,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_approving,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_set_up_approving,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_approve,
            #[cfg(all(mobile, debug_assertions))]
            laptop::commands::companion_deny,
            #[cfg(all(target_os = "ios", debug_assertions))]
            lock_test::commands::lock_test_start,
            #[cfg(all(target_os = "ios", debug_assertions))]
            lock_test::commands::lock_test_report,
            #[cfg(all(target_os = "ios", debug_assertions))]
            approval_key_test::commands::approval_key_test,
        ])
        .run(tauri::generate_context!())
        .expect("failed to run Flare Desk");
}

/// iOS ends an app that takes too much memory, after one warning. The model is
/// the only large thing here, and it can be loaded again.
#[cfg(target_os = "ios")]
fn free_memory_when_asked(host: Arc<Host>, engine: FlareNative) {
    memory::on_warning(move || {
        let (host, engine) = (host.clone(), engine.clone());
        // Not on the main thread, which has to stay free for the page.
        std::thread::spawn(move || {
            engine.on_memory_warning(|| {
                let _ = host.interrupt(runtime::STOPPED_FOR_MEMORY);
            })
        });
    });
}

/// Listens for paired phones again if phone access was turned on, but only in a
/// debug build started with this variable set to 1.
#[cfg(all(desktop, debug_assertions, not(test)))]
fn phone_access(app: &tauri::App, host: Arc<Host>) {
    if std::env::var("FLARE_DESK_PHONE_ACCESS").as_deref() != Ok("1") {
        return;
    }
    let Ok(data) = app.path().app_data_dir() else {
        return;
    };
    let keys = keys::platform(&app.config().identifier, &data);
    let access = gateway::PhoneAccess::new(host, keys, gateway::Options::default());
    let access = Arc::new(access);
    app.manage(access.clone());
    tauri::async_runtime::spawn(async move {
        if let Err(error) = access.resume().await {
            eprintln!("Phone access is off: {error}");
        }
    });
}

/// Whether the host is carrying out a task, which closing the window (and so
/// ending the app) would cut off.
#[cfg(desktop)]
fn working(managed: &ManagedHost) -> bool {
    managed
        .get()
        .ok()
        .and_then(|h| h.snapshot().ok())
        .is_some_and(|s| s.tasks.iter().any(|t| t.state.active()))
}
// Desktop windows can be minimized, so closing one during work keeps the native
// host (and its worker) alive and the window reachable from the taskbar/dock.
#[cfg(desktop)]
fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    #[cfg(all(target_os = "macos", debug_assertions, not(test)))]
    gmail::commands::on_window_event(window, event);
    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
        if working(&window.state::<ManagedHost>()) {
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
//
// Model downloads stop the same way, keeping the bytes already fetched, and
// pick up again with a Range request when the app returns. If iOS kills the
// app meanwhile, the partial file is listed as resumable on next launch.
#[cfg(mobile)]
fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    let downloads = window.state::<ManagedNative>().downloads().ok().cloned();
    match event {
        tauri::WindowEvent::Suspended => {
            if let Ok(host) = window.state::<ManagedHost>().get() {
                let _ = host.interrupt(
                    "Flare Desk left the foreground, so this response was interrupted. Retry explicitly to start a new attempt.",
                );
            }
            if let Some(downloads) = downloads {
                downloads.suspend();
            }
        }
        tauri::WindowEvent::Resumed => {
            if let Some(downloads) = downloads {
                downloads.resume_suspended();
            }
        }
        _ => {}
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
