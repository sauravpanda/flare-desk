//! Desktop, iOS and release builds for Android: the plugin loads so the app and its permissions build
//! everywhere, but every operation reports that there is no phone to act on.
use crate::{
    error::{Error, Result},
    models::*,
    PhoneActuator,
};
use serde::de::DeserializeOwned;
use std::marker::PhantomData;
use tauri::{plugin::PluginApi, AppHandle, Runtime};

pub fn init<R: Runtime, C: DeserializeOwned>(
    _app: &AppHandle<R>,
    _api: PluginApi<R, C>,
) -> Result<Phone<R>> {
    Ok(Phone(PhantomData))
}

#[derive(Debug)]
pub struct Phone<R: Runtime>(PhantomData<fn() -> R>);
impl<R: Runtime> Clone for Phone<R> {
    fn clone(&self) -> Self {
        Self(PhantomData)
    }
}

impl<R: Runtime> PhoneActuator for Phone<R> {
    fn status(&self) -> Result<Status> {
        Ok(Status {
            supported: false,
            service_enabled: false,
            api_level: 0,
            can_screenshot: false,
            foreground_package: None,
        })
    }
    fn request_permission(&self) -> Result<()> {
        Err(Error::Unsupported)
    }
    fn tree(&self, _options: &TreeOptions) -> Result<Tree> {
        Err(Error::Unsupported)
    }
    fn screenshot(&self, _options: &ScreenshotOptions) -> Result<Screenshot> {
        Err(Error::Unsupported)
    }
    fn tap(&self, _tap: &Tap) -> Result<ActionResult> {
        Err(Error::Unsupported)
    }
    fn type_text(&self, _input: &TypeText) -> Result<ActionResult> {
        Err(Error::Unsupported)
    }
    fn swipe(&self, _swipe: &Swipe) -> Result<ActionResult> {
        Err(Error::Unsupported)
    }
    fn press(&self, _press: &Press) -> Result<ActionResult> {
        Err(Error::Unsupported)
    }
    fn launch(&self, _package: &str) -> Result<ActionResult> {
        Err(Error::Unsupported)
    }
}
