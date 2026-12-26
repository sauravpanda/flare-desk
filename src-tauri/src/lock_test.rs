//! A check for a person with a real iPhone: does the system refuse a phone's
//! key while the phone is locked? The app stops all its own requests as soon as
//! it leaves the screen, so nothing else ever shows this. Only debug builds for
//! iOS have it. The steps are in docs/real-device-test.md.
//!
//! It signs once a second with a key of its own, of the same kind as the one a
//! laptop knows. Nothing is sent, and the key is deleted afterwards. One that is
//! left, because the app was ended, goes at the next start like any other key
//! that no record names.
use crate::{
    contract::id,
    keys::{Consent, KeyError, KeyId, KeyRole, KeyStore},
};
use serde::Serialize;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

const EVERY: Duration = Duration::from_secs(1);
/// Seconds the app is running, not those it is suspended for.
const TRIES: u32 = 120;
/// iOS ends an app that still holds on to its background time when that is over.
const TO_SPARE: Duration = Duration::from_secs(5);

/// What the system says about the phone.
pub trait Phone: Send {
    /// Keys for an unlocked phone can't be used now. This begins some seconds
    /// after the screen locks, and never on a phone without a passcode.
    fn locked(&self) -> Option<bool>;
    /// How long the app may go on in the background.
    fn time_left(&self) -> Option<Duration>;
    /// Gives the rest of that time back. The app is suspended soon after.
    fn let_go(&mut self);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    #[default]
    Ready,
    Running,
    /// Refused each time while the phone was locked, and it works again since.
    Refused,
    /// It was refused, but the phone wasn't seen unlocked after that.
    NotUnlocked,
    /// The key was never tried while the phone was locked.
    NotLocked,
    /// The key could be used while the phone was locked.
    Signed,
    /// It failed in another way, or while the phone was unlocked.
    Failed,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub verdict: Verdict,
    /// How often the key was tried while the phone was locked.
    pub while_locked: u32,
    /// The first failure that isn't the expected one.
    pub error: Option<String>,
}

type Signed = Result<(), KeyError>;
fn judge(tries: &[(bool, Signed)]) -> Report {
    let locked = || tries.iter().filter(|(locked, _)| *locked);
    let wrong = tries.iter().find_map(|(locked, signed)| match signed {
        Err(KeyError::Refused) if *locked => None,
        Err(error) => Some(error.to_string()),
        Ok(()) => None,
    });
    let while_locked = locked().count() as u32;
    let verdict = if locked().any(|(_, signed)| signed.is_ok()) {
        Verdict::Signed
    } else if wrong.is_some() {
        Verdict::Failed
    } else if while_locked == 0 {
        Verdict::NotLocked
    } else if tries.last().is_some_and(|(locked, _)| *locked) {
        Verdict::NotUnlocked
    } else {
        Verdict::Refused
    };
    Report {
        verdict,
        while_locked,
        error: wrong,
    }
}

/// Tries the key until the phone was locked and unlocked again.
fn run(keys: &dyn KeyStore, mut phone: impl Phone, every: Duration, tries: u32) -> Report {
    let failed = |error: KeyError| Report {
        verdict: Verdict::Failed,
        while_locked: 0,
        error: Some(error.to_string()),
    };
    let key = match KeyId::new(KeyRole::Device, &id()) {
        Ok(key) => key,
        Err(error) => return failed(error),
    };
    if let Err(error) = keys.create(&key) {
        return failed(error);
    }
    let mut seen: Vec<(bool, Signed)> = Vec::new();
    for _ in 0..tries {
        let before = phone.locked();
        let signed = keys.sign(&key, b"flare-desk-lock-test", Consent::NotNeeded);
        let after = phone.locked();
        // If it changed during the try, the result fits either state.
        if let (Some(locked), true) = (before, before == after) {
            let was_locked = seen.iter().any(|(locked, _)| *locked);
            seen.push((locked, signed.map(|_| ())));
            if was_locked && !locked {
                break;
            }
        }
        if phone.time_left().is_none_or(|left| left < TO_SPARE) {
            phone.let_go();
        }
        std::thread::sleep(every);
    }
    phone.let_go();
    let _ = keys.delete(&key);
    judge(&seen)
}

/// The latest test. Kept in memory only.
#[derive(Default)]
pub struct LockTest(Mutex<Report>);
impl LockTest {
    pub fn report(&self) -> Report {
        self.0.lock().unwrap().clone()
    }
    /// Starts a test, unless one is running.
    pub fn start<P: Phone + 'static>(
        self: &Arc<Self>,
        keys: Arc<dyn KeyStore>,
        phone: impl FnOnce() -> P + Send + 'static,
    ) {
        {
            let mut report = self.0.lock().unwrap();
            if report.verdict == Verdict::Running {
                return;
            }
            *report = Report {
                verdict: Verdict::Running,
                ..Report::default()
            };
        }
        let test = self.clone();
        std::thread::spawn(move || {
            let report = run(&*keys, phone(), EVERY, TRIES);
            *test.0.lock().unwrap() = report;
        });
    }
}

#[cfg(all(target_os = "ios", debug_assertions))]
pub mod commands {
    use super::*;
    use objc2::{class, msg_send, runtime::AnyObject};
    use std::sync::mpsc;
    use tauri::{AppHandle, Manager, State};

    struct ThisPhone {
        app: AppHandle,
        /// The system's number for the background time that is held.
        held: Option<usize>,
    }
    impl ThisPhone {
        fn new(app: AppHandle) -> Self {
            let mut phone = Self { app, held: None };
            let held = phone.ask(|shared| {
                // It is given back `TO_SPARE` before its end, so there is
                // nothing to call then.
                let handler: *mut AnyObject = std::ptr::null_mut();
                // SAFETY: the handler may be null, and the result is an
                // NSUInteger.
                let held: usize =
                    unsafe { msg_send![shared, beginBackgroundTaskWithExpirationHandler: handler] };
                held
            });
            // Zero means that the system gives none.
            phone.held = held.filter(|held| *held != 0);
            phone
        }
        /// UIKit answers on the main thread only.
        fn ask<T: Send + 'static>(
            &self,
            question: impl FnOnce(*mut AnyObject) -> T + Send + 'static,
        ) -> Option<T> {
            let (tell, told) = mpsc::channel();
            let asked = self.app.run_on_main_thread(move || {
                // SAFETY: the shared application exists while the app runs.
                let shared = unsafe { msg_send![class!(UIApplication), sharedApplication] };
                let _ = tell.send(question(shared));
            });
            asked.ok()?;
            told.recv().ok()
        }
    }
    impl Phone for ThisPhone {
        fn locked(&self) -> Option<bool> {
            self.ask(|shared| {
                // SAFETY: a property without side effects.
                let available: bool = unsafe { msg_send![shared, isProtectedDataAvailable] };
                !available
            })
        }
        fn time_left(&self) -> Option<Duration> {
            let seconds = self.ask(|shared| {
                // SAFETY: a property without side effects. In the foreground it
                // is the largest number there is.
                let seconds: f64 = unsafe { msg_send![shared, backgroundTimeRemaining] };
                seconds
            })?;
            Some(Duration::from_secs_f64(seconds.clamp(0.0, 3600.0)))
        }
        fn let_go(&mut self) {
            let Some(held) = self.held.take() else { return };
            self.ask(move |shared| {
                // SAFETY: the number came from the system, and is used once.
                let () = unsafe { msg_send![shared, endBackgroundTask: held] };
            });
        }
    }

    pub fn start(app: &tauri::App) {
        app.manage(Arc::new(LockTest::default()));
    }
    #[tauri::command]
    pub fn lock_test_start(app: AppHandle, test: State<'_, Arc<LockTest>>) -> Result<(), String> {
        let data = app.path().app_data_dir().map_err(|e| e.to_string())?;
        let keys = crate::keys::platform(&app.config().identifier, &data);
        test.start(keys, move || ThisPhone::new(app));
        Ok(())
    }
    #[tauri::command]
    pub fn lock_test_report(test: State<'_, Arc<LockTest>>) -> Report {
        test.report()
    }
}

#[cfg(test)]
#[path = "lock_test_tests.rs"]
mod tests;
