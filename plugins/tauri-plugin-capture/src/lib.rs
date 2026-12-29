//! Reads text from the camera or from photos with Apple's own frameworks, on
//! the device. It exists on iOS only and gives back lines of text, never a
//! picture. The page can't call it: the host does, and tidies the result.
#![cfg(target_os = "ios")]
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{
    plugin::{mobile::PluginInvokeError, Builder, PluginHandle, TauriPlugin},
    Manager, Runtime,
};

tauri::ios_plugin_binding!(init_plugin_capture);

/// A line of text, and where it is on its page: 0 is the left or top edge, 1
/// the right or bottom one.
#[derive(Debug, Deserialize)]
pub struct Line {
    pub text: String,
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
}
#[derive(Debug, Deserialize)]
pub struct Read {
    pub pages: Vec<Vec<Line>>,
    /// Pages were left out, because those before them have enough characters.
    pub more: bool,
}
/// Why there is no text.
#[derive(Debug, PartialEq)]
pub enum Stopped {
    Cancelled,
    NoCamera,
    Refused,
    Busy,
    Failed,
}
impl From<PluginInvokeError> for Stopped {
    fn from(error: PluginInvokeError) -> Self {
        let PluginInvokeError::InvokeRejected(error) = error else {
            return Self::Failed;
        };
        match error.code.as_deref() {
            Some("cancelled") => Self::Cancelled,
            Some("no-camera") => Self::NoCamera,
            Some("refused") => Self::Refused,
            Some("busy") => Self::Busy,
            _ => Self::Failed,
        }
    }
}
#[derive(Clone, Copy)]
pub enum Source {
    Camera,
    Photos,
}

pub struct Capture<R: Runtime>(PluginHandle<R>);
impl<R: Runtime> Capture<R> {
    /// Shows the system's camera or photo picker and reads what the user chose.
    /// Stops after the page with which there are `characters` of them.
    pub async fn read(&self, source: Source, characters: usize) -> Result<Read, Stopped> {
        #[derive(Serialize)]
        struct Limit {
            characters: usize,
        }
        let command = match source {
            Source::Camera => "scan",
            Source::Photos => "photos",
        };
        let read = self
            .0
            .run_mobile_plugin_async(command, Limit { characters });
        Ok(read.await?)
    }
    /// The folder in which the share extension leaves texts. Nothing if this
    /// build has no share extension.
    pub async fn inbox(&self) -> Option<PathBuf> {
        #[derive(Deserialize)]
        struct Inbox {
            path: Option<PathBuf>,
        }
        let inbox = self.0.run_mobile_plugin_async::<Inbox>("inbox", ());
        inbox.await.ok()?.path
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("capture")
        .setup(|app, api| {
            app.manage(Capture(api.register_ios_plugin(init_plugin_capture)?));
            Ok(())
        })
        .build()
}
