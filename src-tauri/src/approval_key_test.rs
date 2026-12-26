//! A check for a person with a real iPhone: does an approval key work there,
//! with Face ID and with the passcode? It needs no laptop and sends nothing.
//! Only debug builds for iOS have it. The steps are in docs/real-device-test.md.
//!
//! The key is a new one of the same kind as the one for approving notes, whose
//! own key is never touched. It is deleted afterwards. One that is left, because
//! the app was ended, goes at the next start like any other key that no record
//! names.
use crate::{
    contract::id,
    keys::{Consent, KeyError, KeyId, KeyRole, KeyStore},
    remote::verify,
};

const TEXT: &str = "flare-desk-approval-key-test";
const REASON: &str = "Test a key for approving. Nothing is approved.";

/// `confirmed` asks what the dialog before Face ID asks, and waits.
fn run(keys: &dyn KeyStore, confirmed: impl FnOnce() -> bool) -> Result<(), String> {
    let tried = |key: &KeyId| {
        let public = keys.create(key)?;
        if !confirmed() {
            return Err(KeyError::Cancelled);
        }
        let signature = keys.sign(key, TEXT.as_bytes(), Consent::Ask(REASON))?;
        Ok(verify(TEXT, &signature, &public).is_ok())
    };
    let key = KeyId::new(KeyRole::Approval, &id()).map_err(|e| e.to_string())?;
    let fits = tried(&key);
    let deleted = keys.delete(&key);
    if !fits.map_err(|e| e.to_string())? {
        return Err("The signature doesn't fit the key.".into());
    }
    deleted.map_err(|e| e.to_string())?;
    match keys.public_key(&key) {
        Err(KeyError::Missing) => Ok(()),
        _ => Err("The key is still there after it was deleted.".into()),
    }
}

#[cfg(all(target_os = "ios", debug_assertions))]
pub mod commands {
    use super::*;
    use crate::laptop::commands::{close_question, confirm};
    use tauri::{AppHandle, Manager};

    #[tauri::command]
    pub async fn approval_key_test(app: AppHandle) -> Result<(), String> {
        let data = app.path().app_data_dir().map_err(|e| e.to_string())?;
        let keys = crate::keys::platform(&app.config().identifier, &data);
        let runtime = tokio::runtime::Handle::current();
        let test = tokio::task::spawn_blocking(move || {
            run(&*keys, || {
                const TITLE: &str = "Test an approval key?";
                let answer = confirm(&app, TITLE, "Continue", "Nothing is sent or approved.");
                let limit = crate::keys::QUESTION;
                let answer = runtime.block_on(async { tokio::time::timeout(limit, answer).await });
                close_question(&app, TITLE);
                matches!(answer, Ok(Ok(true)))
            })
        });
        test.await.map_err(|e| e.to_string())?
    }
}

#[cfg(test)]
#[path = "approval_key_test_tests.rs"]
mod tests;
