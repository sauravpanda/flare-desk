//! The laptop's own controls for phone access, for Settings → Phones. The page
//! can start a pairing and remove a phone, but only the user can let one in:
//! the question is a system dialog that the host opens and the page can't
//! answer.
use crate::gateway::{Answer, PairingQuestion, PhoneAccess, PhoneStatus, Setup};
use qrcode::{Color, EcLevel, QrCode};
use serde::Serialize;
use std::sync::Arc;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{
    DialogExt, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
};

/// Missing unless the app was started with the developer switch.
fn access(app: &AppHandle) -> Result<Arc<PhoneAccess>, String> {
    let access = app.try_state::<Arc<PhoneAccess>>();
    let access = access.ok_or("Phone access isn't available in this app.")?;
    Ok(access.inner().clone())
}
/// Nothing when this app has no phone access, so the page shows no controls.
#[tauri::command]
pub async fn phones_status(app: AppHandle) -> Result<Option<PhoneStatus>, String> {
    match access(&app) {
        Ok(access) => access.status().await.map(Some),
        Err(_) => Ok(None),
    }
}
#[tauri::command]
pub async fn phones_setup(app: AppHandle) -> Result<Setup, String> {
    access(&app)?.setup().await
}
#[tauri::command]
pub async fn phones_turn_on(app: AppHandle, port: u16, address: String) -> Result<(), String> {
    access(&app)?.turn_on(port, address.trim()).await
}
/// Tries again after phone access couldn't start with the app.
#[tauri::command]
pub async fn phones_retry(app: AppHandle) -> Result<(), String> {
    access(&app)?.resume().await.map(|_| ())
}
#[tauri::command]
pub async fn phones_turn_off(app: AppHandle) -> Result<(), String> {
    access(&app)?.turn_off().await
}
#[tauri::command]
pub async fn phones_rename(app: AppHandle, id: String, name: String) -> Result<(), String> {
    access(&app)?.rename_phone(&id, &name).await
}
#[tauri::command]
pub async fn phones_remove(app: AppHandle, id: String) -> Result<(), String> {
    access(&app)?.remove_phone(&id).await
}
/// Removes every phone and gives this laptop a new key.
#[tauri::command]
pub async fn phones_reset(app: AppHandle) -> Result<(), String> {
    access(&app)?.reset().await
}
#[tauri::command]
pub async fn phones_end_pairing(app: AppHandle) -> Result<(), String> {
    access(&app)?.end_pairing().await;
    Ok(())
}

/// A pairing code to show. It has no `Debug`, because of the secret in it.
#[derive(Serialize)]
pub struct ShownCode {
    /// The pairing's ID, which is no secret.
    id: String,
    /// What the QR code says, for a phone that can't scan it.
    text: String,
    /// Squares on each side of the QR code, and the dark ones as an SVG path.
    size: usize,
    path: String,
}
#[tauri::command]
pub async fn phones_pair(app: AppHandle) -> Result<ShownCode, String> {
    let access = access(&app)?;
    let asked = access.clone();
    let code = access
        .begin_pairing(move |question| ask(&app, &asked, &question))
        .await?;
    let text = serde_json::to_string(&code).map_err(|_| "The code couldn't be made.")?;
    let (size, path) = draw(&text)?;
    Ok(ShownCode {
        id: code.id,
        text,
        size,
        path,
    })
}
fn draw(text: &str) -> Result<(usize, String), String> {
    let code = QrCode::with_error_correction_level(text, EcLevel::L)
        .map_err(|_| "The code couldn't be drawn.")?;
    let size = code.width();
    let mut path = String::new();
    for (i, color) in code.to_colors().into_iter().enumerate() {
        if color == Color::Dark {
            path += &format!("M{} {}h1v1h-1z", i % size, i / size);
        }
    }
    Ok((size, path))
}

/// The label that Tauri gives the app's only window.
const WINDOW: &str = "main";
const REFUSE: &str = "Don’t Allow";
const ALLOW: &str = "Allow";
const CANCEL: &str = "Cancel";
/// Return presses the first button. The third also stands for a dialog that
/// ended without a press, such as with Escape or the window's close button:
/// the plugin reports that as this button's label. So both must refuse.
fn buttons() -> MessageDialogButtons {
    MessageDialogButtons::YesNoCancelCustom(REFUSE.into(), ALLOW.into(), CANCEL.into())
}

/// Asks the user about a phone that used the code. Runs on its own thread.
fn ask(app: &AppHandle, access: &PhoneAccess, question: &PairingQuestion) {
    let answer = put(app, question);
    let answered = access.answer_pairing(&question.pairing, answer);
    // It fails when the time ran out or the pairing was closed meanwhile. A
    // refusal needs no more words then, but someone who allowed it must know.
    if let (Err(error), true) = (
        tauri::async_runtime::block_on(answered),
        answer != Answer::Refuse,
    ) {
        let mut dialog = app.dialog().message(error);
        if let Some(window) = app.get_webview_window(WINDOW) {
            dialog = dialog.parent(&window);
        }
        dialog
            .title("The phone was not paired")
            .kind(MessageDialogKind::Error)
            .blocking_show();
    }
}
/// The question belongs to Desk's window. Without one, macOS would show it from
/// another process, where it stays after Desk has quit.
fn put(app: &AppHandle, question: &PairingQuestion) -> Answer {
    let Some(window) = app.get_webview_window(WINDOW) else {
        return Answer::Refuse;
    };
    // The user has to see it. If this fails, it is still there to be found.
    let _ = window.unminimize();
    let _ = window.set_focus();
    let pressed = app
        .dialog()
        .message(message(question))
        .title("Pair this phone with Flare Desk?")
        .kind(MessageDialogKind::Warning)
        .buttons(buttons())
        .parent(&window)
        .blocking_show_with_result();
    answer(&pressed)
}
fn message(question: &PairingQuestion) -> String {
    let (first, last) = question.digits.split_at(question.digits.len() / 2);
    format!(
        "Does your phone show {first} {last}?\n\n\
         Phone: “{}”\nTailscale login: {}\n\n\
         If the numbers differ, or you didn’t just scan the code, don’t allow it. \
         A paired phone can read your conversations here and stop tasks.",
        question.name, question.login
    )
}
/// Anything but a press of the Allow button refuses. Approving notes from a
/// phone is a question of its own, which comes with that feature.
fn answer(pressed: &MessageDialogResult) -> Answer {
    match pressed {
        MessageDialogResult::Custom(label) if label == ALLOW => {
            Answer::Allow { may_approve: false }
        }
        _ => Answer::Refuse,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `tauri-plugin-dialog` reports for a dialog with these buttons.
    /// Systems that don't give labels say yes, no or cancel, and cancel is also
    /// what a dialog that ended without a press gives. The plugin turns each
    /// into the label in that place.
    fn reported(result: MessageDialogResult) -> MessageDialogResult {
        let MessageDialogButtons::YesNoCancelCustom(yes, no, cancel) = buttons() else {
            panic!("the plugin reports other buttons differently");
        };
        MessageDialogResult::Custom(match result {
            MessageDialogResult::Yes => yes,
            MessageDialogResult::No => no,
            MessageDialogResult::Cancel => cancel,
            other => return other,
        })
    }
    #[test]
    fn only_the_allow_button_lets_a_phone_in() {
        let allowed = Answer::Allow { may_approve: false };
        assert_eq!(answer(&reported(MessageDialogResult::No)), allowed);
        // The first button, which Return presses.
        assert_eq!(answer(&reported(MessageDialogResult::Yes)), Answer::Refuse);
        // The third button, and a dialog that ended without a press.
        let dismissed = reported(MessageDialogResult::Cancel);
        assert_eq!(answer(&dismissed), Answer::Refuse);
        for other in [
            MessageDialogResult::Yes,
            MessageDialogResult::No,
            MessageDialogResult::Ok,
            MessageDialogResult::Cancel,
            MessageDialogResult::Custom("allow".into()),
        ] {
            assert_eq!(answer(&other), Answer::Refuse);
        }
    }
    /// The page can call every command in this list. None may answer a
    /// pairing, so a new one is added here only after checking that.
    #[test]
    fn the_page_has_no_command_that_answers_a_pairing() {
        let lib = include_str!("lib.rs");
        let commands = lib.split("phones::phones_").skip(1);
        let commands: Vec<_> = commands
            .map(|rest| rest.split(',').next().unwrap().trim())
            .collect();
        let known = [
            "status",
            "setup",
            "turn_on",
            "retry",
            "turn_off",
            "rename",
            "remove",
            "reset",
            "pair",
            "end_pairing",
        ];
        assert_eq!(commands, known);
        // Only the dialog's own function answers.
        let here = include_str!("phones.rs").split("mod tests").next().unwrap();
        let (before, after) = here.split_once(".answer_pairing(").unwrap();
        assert!(!after.contains(".answer_pairing("));
        let inside = before.rsplit("\nfn ").next().unwrap();
        assert!(inside.starts_with("ask("), "{inside}");
    }
    #[test]
    fn the_question_names_the_phone_its_login_and_the_digits() {
        let text = message(&PairingQuestion {
            pairing: "pairing-1".into(),
            name: "Alex's iPhone".into(),
            login: "alex@example.com".into(),
            digits: "482913".into(),
        });
        for part in ["482 913", "“Alex's iPhone”", "alex@example.com"] {
            assert!(text.contains(part), "{text}");
        }
    }
    #[test]
    fn the_drawing_is_the_code() {
        let text = "x".repeat(480);
        let (size, path) = draw(&text).unwrap();
        // Small enough to scan at the size the page draws it.
        assert!(size <= 77, "{size}");
        // The corner pattern: a ring of 7 by 7 with a light one inside it.
        assert!(path.starts_with("M0 0h1v1h-1z"));
        assert!(path.contains("M6 6h1v1h-1z") && !path.contains("M1 1h1v1h-1z"));
        assert!(path.contains(&format!("M{} 0h1v1h-1z", size - 1)));
    }
}
