//! The laptop's own controls for phone access, for Settings → Phones. The page
//! can start a pairing and remove a phone, but only the user can let one in:
//! the question is a system dialog that the host opens and the page can't
//! answer.
use crate::gateway::{Answer, ApprovingQuestion, PairingQuestion, PhoneAccess, PhoneStatus, Setup};
use crate::phone_folders::FolderQuestion;
use qrcode::{Color, EcLevel, QrCode};
use serde::Serialize;
use std::{
    sync::{Arc, Mutex, TryLockError},
    time::{Duration, Instant},
};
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
/// Asks the user about the approval key that this phone sent. It only opens the
/// question: the answer comes from the system dialog.
#[tauri::command]
pub async fn phones_ask_approving(app: AppHandle, id: String) -> Result<(), String> {
    let access = access(&app)?;
    let asked = access.approving_question(&id).await?;
    let question = move || ask_approving(&app, &access, &asked);
    tauri::async_runtime::spawn_blocking(question)
        .await
        .map_err(|_| "The question couldn't be asked.")?
}
#[tauri::command]
pub async fn phones_stop_approving(app: AppHandle, id: String) -> Result<(), String> {
    access(&app)?.stop_approving(&id).await
}
/// Clears away a request that can't be allowed any more.
#[tauri::command]
pub async fn phones_dismiss_request(app: AppHandle, id: String) -> Result<(), String> {
    access(&app)?.dismiss_request(&id).await
}
/// Asks the user whether this phone may ask about this folder. As with approving,
/// the answer comes from the system dialog.
#[tauri::command]
pub async fn phones_ask_folder(app: AppHandle, id: String, grant_id: String) -> Result<(), String> {
    let access = access(&app)?;
    let asked = access.folder_question(&id, &grant_id).await?;
    let question = move || ask_folder(&app, &access, &asked);
    tauri::async_runtime::spawn_blocking(question)
        .await
        .map_err(|_| "The question couldn't be asked.")?
}
#[tauri::command]
pub async fn phones_stop_folder(
    app: AppHandle,
    id: String,
    grant_id: String,
) -> Result<(), String> {
    access(&app)?.stop_folder(&id, &grant_id).await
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
    let title = "Pair this phone with Flare Desk?";
    let answer = put(app, title, message(question), true).unwrap_or(Answer::Refuse);
    let answered = access.answer_pairing(&question.pairing, answer);
    // It fails when the time ran out or the pairing was closed meanwhile. A
    // refusal needs no more words then, but someone who allowed it must know.
    let answered = tauri::async_runtime::block_on(answered);
    let (Answer::Allow, Err(error)) = (answer, answered) else {
        return;
    };
    let _ = alone(true, || {
        let mut dialog = app.dialog().message(error);
        if let Some(window) = app.get_webview_window(WINDOW) {
            dialog = dialog.parent(&window);
        }
        dialog
            .title("The phone was not paired")
            .kind(MessageDialogKind::Error)
            .blocking_show();
    });
}
/// Asks whether the phone with these digits may approve notes. The answer goes
/// back with the question, so it can't count for another key.
fn ask_approving(
    app: &AppHandle,
    access: &PhoneAccess,
    question: &ApprovingQuestion,
) -> Result<(), String> {
    let title = "Let this phone approve notes?";
    // A page could ask again and again, so it doesn't wait for its turn.
    let answer = put(app, title, approving_message(question), false)?;
    tauri::async_runtime::block_on(access.answer_approving(question, answer))
}
fn approving_message(question: &ApprovingQuestion) -> String {
    let replaces = if question.replaces {
        "This phone may approve notes already. Allowing this replaces the key it uses now.\n\n"
    } else {
        ""
    };
    format!(
        "Does your phone show {}?\n\n\
         Phone: “{}”\nTailscale login: {}\nPaired: {}\n\n{replaces}\
         If the numbers differ, or you didn’t just start this on the phone, don’t allow it. \
         The phone can then let a task create a new note in a folder you shared, \
         while you are away from this laptop. It shows the whole note and \
         asks for Face ID or the passcode each time. \
         Replacing a file always needs this laptop.",
        spaced(&question.digits),
        question.name,
        question.login,
        question.paired
    )
}
fn ask_folder(
    app: &AppHandle,
    access: &PhoneAccess,
    question: &FolderQuestion,
) -> Result<(), String> {
    let title = "Let this phone ask about this folder?";
    let answer = put(app, title, folder_message(question), false)?;
    tauri::async_runtime::block_on(access.answer_folder(question, answer))
}
fn folder_message(question: &FolderQuestion) -> String {
    format!(
        "Phone: “{}”\nTailscale login: {}\n\n\
         Folder: “{}”\nWhere: {}\n\n\
         Until you stop it, the phone can ask about any file in this folder and its \
         subfolders, also while you are away and without Face ID. The answers can \
         quote the files. They stay in your conversations, and all your paired \
         phones can read them, also ones you pair later. \
         Hidden files stay out, and it can’t change anything in the folder.",
        question.name, question.login, question.folder, question.path
    )
}
fn spaced(digits: &str) -> String {
    let (first, last) = digits.split_at(digits.len() / 2);
    format!("{first} {last}")
}
/// Between two dialogs. The second click of a double click on one must not press
/// a button of the next, which is in the same place.
const PAUSE: Duration = Duration::from_millis(1500);
/// Shows one dialog at a time, whatever it asks, with a pause after each. If
/// another one is open, it waits for that or fails.
pub(crate) fn alone<T>(wait: bool, show: impl FnOnce() -> T) -> Result<T, String> {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = if wait {
        LAST.lock().unwrap_or_else(|e| e.into_inner())
    } else {
        match LAST.try_lock() {
            Ok(last) => last,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => {
                return Err("Answer the question that is already open first.".into())
            }
        }
    };
    if let Some(closed) = *last {
        std::thread::sleep(PAUSE.saturating_sub(closed.elapsed()));
    }
    let answer = show();
    *last = Some(Instant::now());
    Ok(answer)
}
/// Asks a question that only the Allow button answers with yes. It belongs to
/// Desk's window. Without one, macOS would show it from another process, where it
/// stays after Desk has quit.
fn put(app: &AppHandle, title: &str, message: String, wait: bool) -> Result<Answer, String> {
    let window = app.get_webview_window(WINDOW);
    let window = window.ok_or("Flare Desk has no window to ask in.")?;
    alone(wait, || {
        // The user has to see it. If this fails, it is still there to be found.
        let _ = window.unminimize();
        let _ = window.set_focus();
        let pressed = app
            .dialog()
            .message(message)
            .title(title)
            .kind(MessageDialogKind::Warning)
            .buttons(buttons())
            .parent(&window)
            .blocking_show_with_result();
        answer(&pressed)
    })
}
fn message(question: &PairingQuestion) -> String {
    format!(
        "Does your phone show {}?\n\n\
         Phone: “{}”\nTailscale login: {}\n\n\
         If the numbers differ, or you didn’t just scan the code, don’t allow it. \
         A paired phone can read your conversations here and stop tasks.",
        spaced(&question.digits),
        question.name,
        question.login
    )
}
/// Asks the user about something else than a phone, in the same way.
#[cfg(target_os = "macos")]
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn allowed(app: &AppHandle, title: &str, message: String) -> bool {
    matches!(put(app, title, message, true), Ok(Answer::Allow))
}
/// Anything but a press of the Allow button refuses.
fn answer(pressed: &MessageDialogResult) -> Answer {
    match pressed {
        MessageDialogResult::Custom(label) if label == ALLOW => Answer::Allow,
        _ => Answer::Refuse,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the user agreed that this dialog has to say.
    #[test]
    fn the_folder_dialog_says_what_is_allowed() {
        let said = folder_message(&FolderQuestion {
            device: "phone-1".into(),
            grant: "folder-1".into(),
            name: "Alex's iPhone".into(),
            login: "alex@example.com".into(),
            folder: "Garden".into(),
            path: "/Users/alex/Garden".into(),
        });
        for part in [
            "Alex's iPhone",
            "/Users/alex/Garden",
            "Until you stop it",
            "and its subfolders",
            "without Face ID",
            "also ones you pair later",
        ] {
            assert!(said.contains(part), "{part}");
        }
    }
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
    fn only_the_allow_button_allows() {
        // Pairing and approving are both asked with these buttons, by `put`.
        assert_eq!(answer(&reported(MessageDialogResult::No)), Answer::Allow);
        // The first button, which Return presses.
        assert_eq!(answer(&reported(MessageDialogResult::Yes)), Answer::Refuse);
        // The third button, and a dialog that ended without a press.
        assert_eq!(
            answer(&reported(MessageDialogResult::Cancel)),
            Answer::Refuse
        );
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
    fn the_page_has_no_command_that_answers_a_question() {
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
            "ask_approving",
            "stop_approving",
            "dismiss_request",
            "ask_folder",
            "stop_folder",
        ];
        assert_eq!(commands, known);
        // Only the dialog's own function answers.
        let here = include_str!("phones.rs").split("mod tests").next().unwrap();
        for (answer, asks) in [
            (".answer_pairing(", "ask("),
            (".answer_approving(", "ask_approving("),
            (".answer_folder(", "ask_folder("),
        ] {
            let (before, after) = here.split_once(answer).unwrap();
            assert!(!after.contains(answer));
            let inside = before.rsplit("\nfn ").next().unwrap();
            assert!(inside.starts_with(asks), "{inside}");
            // Each only after the one function that shows a dialog.
            assert!(inside.contains("put("), "{inside}");
        }
        // Every dialog is shown on its own.
        for shows in [".blocking_show_with_result(", ".blocking_show("] {
            let (before, after) = here.split_once(shows).unwrap();
            assert!(!after.contains(shows));
            let inside = before.rsplit("\nfn ").next().unwrap();
            assert!(inside.contains("alone("), "{inside}");
        }
        // And every question is asked with the same buttons.
        assert_eq!(here.matches(".buttons(buttons())").count(), 1);
        // So is the one about sending mail to a model server.
        let gmail = include_str!("gmail.rs");
        assert_eq!(gmail.matches("crate::phones::allowed(").count(), 1);
        assert!(!gmail.contains("blocking_show") && !gmail.contains("tauri_plugin_dialog"));
    }
    /// Gmail's file picker is a sheet on the same window as the questions.
    #[test]
    fn a_file_picker_never_comes_with_a_question() {
        let gmail = include_str!("gmail.rs");
        assert_eq!(gmail.matches("crate::pick_file(").count(), 1);
        assert!(!gmail.contains(".dialog()") && !gmail.contains("blocking_pick"));
        let shell = include_str!("lib.rs");
        let (_, pick) = shell.split_once("\nfn pick_file(").unwrap();
        let pick = pick.split("\n}").next().unwrap();
        let (before, _) = pick.split_once(".blocking_pick_file(").unwrap();
        // Refused while a question is open, instead of waiting behind it.
        assert!(before.contains("phones::alone(false, "), "{pick}");
    }
    #[test]
    fn dialogs_come_one_after_another_with_a_pause() {
        let (tell, told) = std::sync::mpsc::channel();
        let (close, closed) = std::sync::mpsc::channel::<()>();
        let first = std::thread::spawn(move || {
            alone(true, || {
                tell.send(()).unwrap();
                closed.recv().unwrap();
                Instant::now()
            })
        });
        told.recv().unwrap();
        // The page's question doesn't wait. A phone that is being paired does.
        assert!(alone(false, || ()).is_err());
        let second = std::thread::spawn(|| alone(true, Instant::now));
        std::thread::sleep(Duration::from_millis(50));
        assert!(!second.is_finished());
        close.send(()).unwrap();
        let ended = first.join().unwrap().unwrap();
        let shown = second.join().unwrap().unwrap();
        assert!(shown.duration_since(ended) >= PAUSE);
        // Also when the question comes after the other one was closed.
        let next = alone(false, Instant::now).unwrap();
        assert!(next.duration_since(shown) >= PAUSE);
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
    fn the_approving_question_says_when_it_replaces_a_key() {
        for replaces in [false, true] {
            let text = approving_message(&ApprovingQuestion::example(replaces));
            for part in ["482 913", "“Alex's iPhone”", "alex@example.com", "3 May"] {
                assert!(text.contains(part), "{text}");
            }
            assert_eq!(text.contains("replaces the key it uses now"), replaces);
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
