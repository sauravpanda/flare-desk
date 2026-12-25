//! Flare Desk's phone actuator: a Tauri 2 mobile plugin that lets the Rust
//! host read an Android screen and act on it through an accessibility
//! service the user turns on.
//!
//! What it offers, and nothing more: read the window in front as a bounded
//! node tree, take a scaled screenshot, tap (a point or a node), type into a
//! field, swipe, press back/home/recents, and launch an app by package name.
//! There is no shell, no ADB, no arbitrary intents, and no background work:
//! every operation is one synchronous call the host makes while a session
//! the user started is running.
//!
//! The host sees one trait, [`PhoneActuator`]. The Android build implements
//! it over the Kotlin plugin in debug builds; everything else reports [`Error::Unsupported`];
//! and [`FakePhone`] is an in-memory implementation for tests.
mod commands;
mod error;
pub mod fake;
mod models;
#[cfg(any(all(target_os = "android", debug_assertions), test))]
mod timing;
pub mod validate;

// Phone control is a developer preview: the Kotlin side, with its
// accessibility service, is in debug builds only (`android/src/debug`).
#[cfg(all(target_os = "android", debug_assertions))]
mod android;
#[cfg(all(target_os = "android", debug_assertions))]
use android as platform;
#[cfg(not(all(target_os = "android", debug_assertions)))]
mod unsupported;
#[cfg(not(all(target_os = "android", debug_assertions)))]
use unsupported as platform;

pub use error::{Error, Result};
pub use fake::FakePhone;
pub use models::*;
pub use platform::Phone;

use tauri::{
    plugin::{Builder, TauriPlugin},
    Manager, Runtime,
};

/// The operations the host can ask of a phone. Implementations validate
/// arguments with [`validate`], bound every result, and answer within a time
/// limit. An action on the screen carries the `generation` of the read it was
/// decided from and uses that read up: the next one needs a new read.
pub trait PhoneActuator: Send + Sync {
    fn status(&self) -> Result<Status>;
    /// Opens the system accessibility settings so the user can turn the
    /// service on. Android offers no way to grant it from inside an app.
    fn request_permission(&self) -> Result<()>;
    /// The window in front, flattened and bounded.
    fn tree(&self, options: &TreeOptions) -> Result<Tree>;
    fn screenshot(&self, options: &ScreenshotOptions) -> Result<Screenshot>;
    fn tap(&self, tap: &Tap) -> Result<ActionResult>;
    fn type_text(&self, input: &TypeText) -> Result<ActionResult>;
    fn swipe(&self, swipe: &Swipe) -> Result<ActionResult>;
    fn press(&self, press: &Press) -> Result<ActionResult>;
    fn launch(&self, package: &str) -> Result<ActionResult>;
}

/// Reaches the phone from any Tauri manager (`app.phone()`).
pub trait PhoneExt<R: Runtime> {
    fn phone(&self) -> &Phone<R>;
}
impl<R: Runtime, T: Manager<R>> PhoneExt<R> for T {
    fn phone(&self) -> &Phone<R> {
        self.state::<Phone<R>>().inner()
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("phone")
        .invoke_handler(tauri::generate_handler![
            commands::status,
            commands::request_permission,
            commands::tree,
            commands::screenshot,
            commands::tap,
            commands::type_text,
            commands::swipe,
            commands::press,
            commands::launch
        ])
        .setup(|app, api| {
            let phone = platform::init(app, api)?;
            app.manage(phone);
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests;
