//! Webview-facing commands (`invoke("plugin:phone|tree")`). They exist for the
//! developer screen; which of them a window may call is decided by the app's
//! capability file, not here. Each call blocks a worker thread while the
//! phone answers, never the UI or the Tauri main thread.
use crate::{
    error::{Error, Result},
    models::*,
    PhoneActuator, PhoneExt,
};
use tauri::{AppHandle, Runtime};

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| Error::Failed("The phone command stopped unexpectedly.".into()))?
}

#[tauri::command]
pub(crate) async fn status<R: Runtime>(app: AppHandle<R>) -> Result<Status> {
    blocking(move || app.phone().status()).await
}

#[tauri::command]
pub(crate) async fn request_permission<R: Runtime>(app: AppHandle<R>) -> Result<()> {
    blocking(move || app.phone().request_permission()).await
}

#[tauri::command]
pub(crate) async fn tree<R: Runtime>(
    app: AppHandle<R>,
    options: Option<TreeOptions>,
) -> Result<Tree> {
    blocking(move || app.phone().tree(&options.unwrap_or_default())).await
}

#[tauri::command]
pub(crate) async fn screenshot<R: Runtime>(
    app: AppHandle<R>,
    options: Option<ScreenshotOptions>,
) -> Result<Screenshot> {
    blocking(move || app.phone().screenshot(&options.unwrap_or_default())).await
}

#[tauri::command]
pub(crate) async fn tap<R: Runtime>(app: AppHandle<R>, tap: Tap) -> Result<ActionResult> {
    blocking(move || app.phone().tap(&tap)).await
}

#[tauri::command]
pub(crate) async fn type_text<R: Runtime>(
    app: AppHandle<R>,
    input: TypeText,
) -> Result<ActionResult> {
    blocking(move || app.phone().type_text(&input)).await
}

#[tauri::command]
pub(crate) async fn swipe<R: Runtime>(app: AppHandle<R>, swipe: Swipe) -> Result<ActionResult> {
    blocking(move || app.phone().swipe(&swipe)).await
}

#[tauri::command]
pub(crate) async fn press<R: Runtime>(app: AppHandle<R>, press: Press) -> Result<ActionResult> {
    blocking(move || app.phone().press(&press)).await
}

#[tauri::command]
pub(crate) async fn launch<R: Runtime>(app: AppHandle<R>, package: String) -> Result<ActionResult> {
    blocking(move || app.phone().launch(&package)).await
}
