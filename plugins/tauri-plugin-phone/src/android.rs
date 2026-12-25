//! The Android backend: every operation is one call into the Kotlin
//! `PhonePlugin`, which talks to the accessibility service.
use crate::{
    error::{Error, Result},
    models::*,
    timing::{self, Timed},
    validate, PhoneActuator,
};
use serde::{de::DeserializeOwned, Serialize};
use std::{sync::mpsc, time::Duration};
use tauri::{
    plugin::{mobile::PluginInvokeError, PluginApi, PluginHandle},
    AppHandle, Runtime,
};

const PLUGIN_IDENTIFIER: &str = "com.flarellm.desk.phone";

pub fn init<R: Runtime, C: DeserializeOwned>(
    _app: &AppHandle<R>,
    api: PluginApi<R, C>,
) -> Result<Phone<R>> {
    let handle = api
        .register_android_plugin(PLUGIN_IDENTIFIER, "PhonePlugin")
        .map_err(map_error)?;
    Ok(Phone(handle))
}

/// Access to the phone from the app handle. Clone freely; calls are
/// serialized on the Kotlin side.
pub struct Phone<R: Runtime>(PluginHandle<R>);
impl<R: Runtime> Clone for Phone<R> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<R: Runtime> std::fmt::Debug for Phone<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Phone(android)")
    }
}
impl<R: Runtime> Phone<R> {
    /// One call into Kotlin, given up after the start limit plus `work`. The
    /// call runs as a task of its own, so a service that never answers costs
    /// that task and not the caller's thread. The task is never cancelled:
    /// Tauri panics when an answer arrives for a dropped call.
    fn call<T: DeserializeOwned + Send + 'static>(
        &self,
        command: &'static str,
        args: impl Serialize,
        work: Duration,
    ) -> Result<T> {
        let payload = serde_json::to_value(Timed::new(args))
            .map_err(|e| Error::InvalidArgument(e.to_string()))?;
        let (tx, rx) = mpsc::sync_channel(1);
        let handle = self.0.clone();
        tauri::async_runtime::spawn(async move {
            let _ = tx.send(handle.run_mobile_plugin_async::<T>(command, payload).await);
        });
        timing::wait(&rx, timing::START_LIMIT + work)?.map_err(map_error)
    }
}
fn map_error(error: PluginInvokeError) -> Error {
    match error {
        PluginInvokeError::InvokeRejected(response) => {
            let message = response
                .message
                .clone()
                .unwrap_or_else(|| "The phone rejected the call.".into());
            match response.code.as_deref() {
                Some("serviceNotEnabled") => Error::ServiceNotEnabled,
                Some("unsupported") => Error::Unsupported,
                Some("invalid") => Error::InvalidArgument(message),
                _ => Error::Failed(message),
            }
        }
        other => Error::Failed(other.to_string()),
    }
}

#[derive(Serialize)]
struct Empty {}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LaunchArgs<'a> {
    package: &'a str,
}

impl<R: Runtime> PhoneActuator for Phone<R> {
    fn status(&self) -> Result<Status> {
        self.call("status", Empty {}, timing::WORK)
    }
    fn request_permission(&self) -> Result<()> {
        self.call::<serde_json::Value>("requestPermission", Empty {}, timing::WORK)
            .map(|_| ())
    }
    fn tree(&self, options: &TreeOptions) -> Result<Tree> {
        validate::tree_options(options)?;
        self.call("tree", options, timing::WORK)
    }
    fn screenshot(&self, options: &ScreenshotOptions) -> Result<Screenshot> {
        validate::screenshot_options(options)?;
        self.call("screenshot", options, timing::WORK)
    }
    fn tap(&self, tap: &Tap) -> Result<ActionResult> {
        validate::tap(tap)?;
        self.call("tap", tap, timing::WORK)
    }
    fn type_text(&self, input: &TypeText) -> Result<ActionResult> {
        validate::type_text(input)?;
        self.call("typeText", input, timing::WORK)
    }
    fn swipe(&self, swipe: &Swipe) -> Result<ActionResult> {
        validate::swipe(swipe)?;
        self.call(
            "swipe",
            swipe,
            timing::WORK + Duration::from_millis(swipe.duration_ms.into()),
        )
    }
    fn press(&self, press: &Press) -> Result<ActionResult> {
        validate::press(press)?;
        self.call("press", press, timing::WORK)
    }
    fn launch(&self, package: &str) -> Result<ActionResult> {
        validate::package(package)?;
        self.call("launch", LaunchArgs { package }, timing::WORK)
    }
}
