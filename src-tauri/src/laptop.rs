//! What the phone's screens show and do about the laptop it is paired with. It
//! keeps one open `Companion`, pairs, and remembers what the user still has to
//! be told. The design is in docs/device-pairing.md.
//!
//! A phone may have records of several laptops. These screens show the first,
//! and a code from another one is refused, so no pairing is ever out of sight.
use crate::{
    companion::{laptop_in, Companion, Options, Paired, Pairing, Problem, Sent, Told, View},
    devices::delete_unused_keys,
    host::Host,
    keys::{KeyError, KeyStore, Protection},
    remote::UpdateNeeded,
    review::Review,
};
use serde::Serialize;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{oneshot, Notify},
    task::JoinHandle,
};

/// A streamed answer changes with every word. The page isn't told more often.
const BETWEEN_CHANGES: Duration = Duration::from_millis(50);

/// Why something didn't work, as a word the page has a sentence for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Reason(String);
impl Reason {
    /// The code comes from another laptop than the one this phone has.
    fn other_laptop() -> Self {
        Self("other-laptop".into())
    }
}
impl From<Problem> for Reason {
    fn from(problem: Problem) -> Self {
        let word = match problem {
            Problem::Unreachable => "unreachable",
            Problem::Unanswered => "unanswered",
            Problem::NotTheLaptop => "not-the-laptop",
            Problem::UpdateNeeded(UpdateNeeded::Ours) => "update-phone",
            Problem::UpdateNeeded(UpdateNeeded::Theirs) => "update-laptop",
            Problem::TooLarge => "too-large",
            Problem::Key(KeyError::Unsupported) => "no-key-store",
            Problem::Key(_) => "key",
            Problem::ApprovalKey(error) => match error {
                KeyError::Cancelled => "cancelled",
                KeyError::Refused => "not-recognized",
                KeyError::LockedOut => "locked-out",
                KeyError::NoPasscode => "no-passcode",
                // Turning the passcode off deletes it.
                KeyError::Missing | KeyError::Damaged => "approval-key-gone",
                KeyError::Unsupported => "no-key-store",
                _ => "approval-key",
            },
            Problem::Storage => "storage",
            Problem::BadCode => "bad-code",
            Problem::BadName => "bad-name",
            Problem::NotPaired => "not-paired",
            Problem::Unsettled => "unsettled",
            Problem::ApprovalWaiting => "approval-waiting",
            Problem::Renewing => "renewing",
            // The laptop's own word, such as "pairing-used".
            Problem::Refused(code) => {
                let word = serde_json::to_value(code).ok();
                let word = word.as_ref().and_then(|word| word.as_str());
                return Self(word.unwrap_or("unknown").into());
            }
        };
        Self(word.into())
    }
}

/// How far a pairing is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "stage", rename_all = "kebab-case")]
pub enum Stage {
    Connecting,
    /// The laptop asks its user whether the phone shows these digits.
    Confirm {
        digits: String,
    },
    /// The laptop stopped answering. It may still have said yes, so the phone
    /// can ask again.
    NoAnswer {
        digits: String,
    },
    Refused,
    Expired,
    Failed {
        reason: Reason,
    },
}
/// What the user has to know after a pairing ended, until they say they do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Notice {
    pub kind: NoticeKind,
    pub laptop: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NoticeKind {
    /// Paired again, and the laptop may list the old entry as well.
    ListedTwice,
    /// Forgotten here, but the laptop wasn't told.
    StillListed,
    /// Forgotten here. The laptop may have been told.
    MaybeListed,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    #[serde(flatten)]
    pub view: View,
    /// Stopping the shown task could be delivered now.
    pub can_stop: bool,
    /// The notes of the watched task that the user can refuse from here.
    pub can_deny: Vec<String>,
}
/// Everything the screens need. Nothing here is a secret or an address.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// This device has a place for its key, so it can be paired.
    pub can_pair: bool,
    /// The key is in a plain file, as in the Simulator.
    pub software_key: bool,
    pub laptop: Option<Shown>,
    pub pairing: Option<Stage>,
    pub notice: Option<Notice>,
}

struct Open {
    /// Which pairing this is. Pairing again gives the phone another ID.
    device: String,
    companion: Arc<Companion>,
    telling: JoinHandle<()>,
}
impl Drop for Open {
    fn drop(&mut self) {
        self.telling.abort();
    }
}
struct Attempt {
    number: u64,
    stage: Stage,
    again: Arc<Notify>,
    work: Option<JoinHandle<()>>,
}
impl Drop for Attempt {
    fn drop(&mut self) {
        if let Some(work) = self.work.take() {
            work.abort();
        }
    }
}
#[derive(Default)]
struct State {
    open: Option<Open>,
    attempt: Option<Attempt>,
    attempts: u64,
    notice: Option<Notice>,
}
pub struct Laptops {
    host: Arc<Host>,
    keys: Arc<dyn KeyStore>,
    options: Options,
    /// Tells the page to ask for the status again. It carries nothing.
    changed: Arc<dyn Fn() + Send + Sync>,
    state: Mutex<State>,
    /// So that two calls at once don't open the same laptop twice.
    opening: tokio::sync::Mutex<()>,
}
impl Laptops {
    pub fn new(
        host: Arc<Host>,
        keys: Arc<dyn KeyStore>,
        options: Options,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Arc<Self> {
        // Left by an app that ended while pairing or while renewing its key.
        // Nothing can make another key before this returns. What can't be
        // deleted now is tried again at the next start.
        let _ = delete_unused_keys(&host.store, &*keys);
        Arc::new(Self {
            host,
            keys,
            options,
            changed: Arc::new(changed),
            state: Mutex::default(),
            opening: tokio::sync::Mutex::default(),
        })
    }
    /// The laptop's record: its ID, and this phone's ID there.
    async fn record(&self) -> Result<Option<(String, String)>, Problem> {
        let host = self.host.clone();
        let read = move || host.store.lock().unwrap().laptops();
        let laptops = tokio::task::spawn_blocking(read).await;
        let laptops = laptops.map_err(|_| Problem::Storage)?;
        let first = laptops.map_err(|_| Problem::Storage)?.into_iter().next();
        Ok(first.map(|laptop| (laptop.id, laptop.device_id)))
    }
    /// The one open laptop. It is opened, and asked for its tasks, when there
    /// is none yet and after pairing again.
    async fn current(&self) -> Result<Option<Arc<Companion>>, Problem> {
        let _opening = self.opening.lock().await;
        let record = self.record().await?;
        {
            let state = self.state.lock().unwrap();
            let open = state.open.as_ref();
            let same = match &record {
                Some((_, device)) => open.is_some_and(|open| open.device == *device),
                // It was removed there, which the screen still has to say.
                None => true,
            };
            if same {
                return Ok(open.map(|open| open.companion.clone()));
            }
        }
        let Some((laptop, device)) = record else {
            return Ok(None);
        };
        let (host, keys) = (self.host.clone(), self.keys.clone());
        let companion = Companion::open(host, keys, self.options.clone(), &laptop).await?;
        let companion = Arc::new(companion);
        let (mut view, changed) = (companion.view(), self.changed.clone());
        let telling = tokio::spawn(async move {
            while view.changed().await.is_ok() {
                changed();
                tokio::time::sleep(BETWEEN_CHANGES).await;
            }
        });
        let first = companion.clone();
        // Whatever goes wrong is in the view.
        tokio::spawn(async move { first.resume().await });
        self.state.lock().unwrap().open = Some(Open {
            device,
            companion: companion.clone(),
            telling,
        });
        Ok(Some(companion))
    }
    async fn paired(&self) -> Result<Arc<Companion>, Problem> {
        self.current().await?.ok_or(Problem::NotPaired)
    }
    pub async fn status(&self) -> Result<Status, Reason> {
        let companion = self.current().await?;
        let protection = self.keys.protection();
        let laptop = companion.map(|companion| {
            let view = companion.view().borrow().clone();
            Shown {
                can_stop: view.actions().stop,
                can_deny: view.actions().deny,
                view,
            }
        });
        let state = self.state.lock().unwrap();
        Ok(Status {
            can_pair: protection != Protection::None,
            software_key: protection == Protection::Software,
            laptop,
            pairing: state.attempt.as_ref().map(|attempt| attempt.stage.clone()),
            notice: state.notice.clone(),
        })
    }

    /// Starts a pairing, in place of any that is under way.
    pub async fn pair(self: &Arc<Self>, code: String, name: String) -> Result<(), Reason> {
        let laptop = laptop_in(&code)?;
        if self.record().await?.is_some_and(|(id, _)| id != laptop) {
            return Err(Reason::other_laptop());
        }
        let again = Arc::new(Notify::new());
        {
            let mut state = self.state.lock().unwrap();
            state.attempts += 1;
            let number = state.attempts;
            let work = self.clone().work(number, again.clone(), code, name);
            state.attempt = Some(Attempt {
                number,
                stage: Stage::Connecting,
                again,
                work: Some(tokio::spawn(work)),
            });
        }
        (self.changed)();
        Ok(())
    }
    async fn work(self: Arc<Self>, number: u64, again: Arc<Notify>, code: String, name: String) {
        let (host, keys) = (self.host.clone(), self.keys.clone());
        let begun = Pairing::begin(host, keys, self.options.clone(), &code, &name).await;
        let mut pairing = match begun {
            Ok(pairing) => pairing,
            Err(problem) => {
                let reason = problem.into();
                return self.stage(number, Stage::Failed { reason });
            }
        };
        loop {
            let digits = pairing.digits.clone();
            self.stage(number, Stage::Confirm { digits });
            match pairing.wait().await {
                Ok(Paired::Allowed { listed_twice, .. }) => {
                    return self.allowed(number, listed_twice).await
                }
                Ok(Paired::Refused) => return self.stage(number, Stage::Refused),
                Ok(Paired::Expired) => return self.stage(number, Stage::Expired),
                Err(_) => {
                    let digits = pairing.digits.clone();
                    self.stage(number, Stage::NoAnswer { digits });
                    again.notified().await;
                }
            }
        }
    }
    fn stage(&self, number: u64, stage: Stage) {
        let mut state = self.state.lock().unwrap();
        let attempt = state.attempt.as_mut();
        let Some(attempt) = attempt.filter(|attempt| attempt.number == number) else {
            return;
        };
        attempt.stage = stage;
        drop(state);
        (self.changed)();
    }
    async fn allowed(&self, number: u64, listed_twice: bool) {
        // From here on the new pairing is what `current` opens.
        let laptop = self.current().await.ok().flatten();
        let laptop = laptop.map(|companion| companion.view().borrow().name.clone());
        let mut state = self.state.lock().unwrap();
        // Another laptop entry is worth a word even if the user gave up.
        state.notice = laptop.filter(|_| listed_twice).map(|laptop| Notice {
            kind: NoticeKind::ListedTwice,
            laptop,
        });
        if let Some(attempt) = state.attempt.as_mut().filter(|a| a.number == number) {
            // This is that work, which must not end itself half-way.
            attempt.work = None;
            state.attempt = None;
        }
        drop(state);
        (self.changed)();
    }
    /// Asks once more about a pairing that got no answer.
    pub fn ask_again(&self) {
        let state = self.state.lock().unwrap();
        if let Some(attempt) = &state.attempt {
            if matches!(attempt.stage, Stage::NoAnswer { .. }) {
                attempt.again.notify_one();
            }
        }
    }
    /// Gives a pairing up, or puts its result away.
    pub fn end_pairing(&self) {
        let attempt = self.state.lock().unwrap().attempt.take();
        drop(attempt);
        (self.changed)();
    }
    pub fn dismiss_notice(&self) {
        self.state.lock().unwrap().notice = None;
        (self.changed)();
    }

    pub async fn refresh(&self) -> Result<(), Reason> {
        Ok(self.paired().await?.refresh().await?)
    }
    pub async fn older(&self) -> Result<(), Reason> {
        Ok(self.paired().await?.older().await?)
    }
    pub async fn folders(&self) -> Result<(), Reason> {
        Ok(self.paired().await?.folders().await?)
    }
    pub async fn watch(&self, task: &str) -> Result<(), Reason> {
        Ok(self.paired().await?.watch(task)?)
    }
    pub async fn unwatch(&self) -> Result<(), Reason> {
        self.paired().await?.unwatch();
        Ok(())
    }
    pub async fn stop(&self, task: &str) -> Result<(), Reason> {
        self.paired().await?.cancel(task).await?;
        Ok(())
    }
    pub async fn send(
        &self,
        text: String,
        after: Option<(String, String)>,
        folder: Option<String>,
    ) -> Result<Sent, Reason> {
        Ok(self.paired().await?.send(text, after, folder).await?)
    }
    pub async fn send_again(&self, operation: &str) -> Result<Sent, Reason> {
        Ok(self.paired().await?.send_again(operation).await?)
    }
    pub async fn review(&self, approval: &str) -> Result<Arc<Review>, Reason> {
        Ok(self.paired().await?.review(approval)?)
    }
    pub async fn end_review(&self) -> Result<(), Reason> {
        self.paired().await?.end_review();
        Ok(())
    }
    pub async fn approving(&self) -> Result<(), Reason> {
        Ok(self.paired().await?.approving().await?)
    }
    pub async fn set_up_approving(&self) -> Result<(), Reason> {
        Ok(self.paired().await?.set_up_approving().await?)
    }
    /// `confirm` shows a dialog of the system, which sends the answer.
    pub async fn approve(
        &self,
        review: &str,
        confirm: impl FnOnce(&str) -> oneshot::Receiver<bool>,
    ) -> Result<(), Reason> {
        Ok(self.paired().await?.approve(review, confirm).await?)
    }
    pub async fn deny(&self, approval: &str, binding: &str) -> Result<(), Reason> {
        Ok(self.paired().await?.deny(approval, binding).await?)
    }
    pub async fn renew(&self) -> Result<(), Reason> {
        Ok(self.paired().await?.renew().await?)
    }
    pub async fn dismiss(&self, operation: &str) -> Result<(), Reason> {
        Ok(self.paired().await?.dismiss(operation).await?)
    }
    /// Removes the laptop here. If the laptop may not know, a notice says so.
    pub async fn forget(&self) -> Result<(), Reason> {
        let companion = self.paired().await?;
        let laptop = companion.view().borrow().name.clone();
        let told = companion.forget().await?;
        let kind = match told {
            Told::Yes => None,
            Told::No => Some(NoticeKind::StillListed),
            Told::Unknown => Some(NoticeKind::MaybeListed),
        };
        {
            let mut state = self.state.lock().unwrap();
            // Not one that was opened for a newer pairing meanwhile.
            let open = state.open.as_ref();
            if open.is_some_and(|open| Arc::ptr_eq(&open.companion, &companion)) {
                state.open = None;
            }
            state.notice = kind.map(|kind| Notice { kind, laptop });
        }
        (self.changed)();
        Ok(())
    }

    /// The app went to the background, where connections don't survive.
    pub fn background(&self) {
        if let Some(open) = &self.state.lock().unwrap().open {
            open.companion.suspend();
        }
    }
    /// The app is in front again. It may have been stopped before it could say
    /// that it was leaving, so the old connections are given up first.
    pub async fn foreground(&self) -> Result<(), Reason> {
        let open = self.state.lock().unwrap().open.as_ref().map(|open| {
            open.companion.suspend();
            open.companion.clone()
        });
        match open {
            Some(companion) => Ok(companion.resume().await?),
            // Opening it asks for the tasks.
            None => Ok(self.current().await.map(|_| ())?),
        }
    }
}

/// The page's commands. A debug app on a phone is the only one that has them.
#[cfg(all(mobile, debug_assertions))]
pub mod commands {
    use super::*;
    use tauri::{AppHandle, Emitter, Manager};
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

    pub fn start(app: &tauri::App, host: Arc<Host>) {
        let Ok(data) = app.path().app_data_dir() else {
            return;
        };
        let keys = crate::keys::platform(&app.config().identifier, &data);
        let page = app.handle().clone();
        let laptops = Laptops::new(host, keys, options(), move || {
            let _ = page.emit("companion-changed", ());
        });
        app.manage(laptops);
    }
    fn options() -> Options {
        #[allow(unused_mut)]
        let mut options = Options::default();
        // Lets the Simulator reach the desktop app on the same Mac.
        #[cfg(all(target_os = "ios", target_abi = "sim"))]
        {
            let port = std::env::var("FLARE_DESK_LOOPBACK").ok();
            options.loopback = port.and_then(|port| port.parse().ok());
        }
        options
    }
    fn laptops(app: &AppHandle) -> Result<Arc<Laptops>, Reason> {
        let laptops = app.try_state::<Arc<Laptops>>();
        let laptops = laptops.ok_or_else(|| Reason::from(Problem::Storage))?;
        Ok(laptops.inner().clone())
    }
    /// The question before Face ID, which the page can neither write nor answer.
    pub(crate) fn confirm(
        app: &AppHandle,
        title: &str,
        yes: &str,
        question: &str,
    ) -> oneshot::Receiver<bool> {
        let (tell, told) = oneshot::channel();
        let (yes, no) = (yes.to_string(), "Cancel".to_string());
        app.dialog()
            .message(question)
            .title(title)
            .buttons(MessageDialogButtons::OkCancelCustom(yes, no))
            // Nobody listens any more to an answer that comes too late.
            .show(move |yes| {
                let _ = tell.send(yes);
            });
        told
    }
    /// Takes the dialog with this title off the screen, if its time ran out
    /// before anyone answered. It would cover the page.
    #[cfg(target_os = "ios")]
    pub(crate) fn close_question(app: &AppHandle, title: &'static str) {
        use core_foundation::{base::TCFType, string::CFString};
        use objc2::{class, msg_send, runtime::AnyObject};
        let Some(window) = app.get_webview_window("main") else {
            return;
        };
        let _ = window.with_webview(move |page| {
            let screen = page.view_controller() as *mut AnyObject;
            if screen.is_null() {
                return;
            }
            // SAFETY: this runs on the main thread, and `screen` lives as long as
            // the window. A message to null does nothing and returns null.
            unsafe {
                let shown: *mut AnyObject = msg_send![screen, presentedViewController];
                if shown.is_null() {
                    return;
                }
                let dialog: bool = msg_send![shown, isKindOfClass: class!(UIAlertController)];
                let leaves: bool = msg_send![shown, isBeingDismissed];
                if !dialog || leaves {
                    return;
                }
                let found: *mut AnyObject = msg_send![shown, title];
                let title = CFString::new(title);
                let title = title.as_concrete_TypeRef() as *const AnyObject;
                if !found.is_null() && msg_send![found, isEqual: title] {
                    let done: *mut AnyObject = std::ptr::null_mut();
                    let () = msg_send![
                        screen, dismissViewControllerAnimated: true, completion: done
                    ];
                }
            }
        });
    }
    #[tauri::command]
    pub async fn companion_status(app: AppHandle) -> Result<Status, Reason> {
        laptops(&app)?.status().await
    }
    #[tauri::command]
    pub async fn companion_pair(app: AppHandle, code: String, name: String) -> Result<(), Reason> {
        laptops(&app)?.pair(code, name).await
    }
    #[tauri::command]
    pub async fn companion_ask_again(app: AppHandle) -> Result<(), Reason> {
        laptops(&app)?.ask_again();
        Ok(())
    }
    #[tauri::command]
    pub async fn companion_end_pairing(app: AppHandle) -> Result<(), Reason> {
        laptops(&app)?.end_pairing();
        Ok(())
    }
    #[tauri::command]
    pub async fn companion_dismiss_notice(app: AppHandle) -> Result<(), Reason> {
        laptops(&app)?.dismiss_notice();
        Ok(())
    }
    #[tauri::command]
    pub async fn companion_refresh(app: AppHandle) -> Result<(), Reason> {
        laptops(&app)?.refresh().await
    }
    #[tauri::command]
    pub async fn companion_older(app: AppHandle) -> Result<(), Reason> {
        laptops(&app)?.older().await
    }
    #[tauri::command]
    pub async fn companion_folders(app: AppHandle) -> Result<(), Reason> {
        laptops(&app)?.folders().await
    }
    #[tauri::command]
    pub async fn companion_watch(app: AppHandle, task: String) -> Result<(), Reason> {
        laptops(&app)?.watch(&task).await
    }
    #[tauri::command]
    pub async fn companion_unwatch(app: AppHandle) -> Result<(), Reason> {
        laptops(&app)?.unwatch().await
    }
    #[tauri::command]
    pub async fn companion_stop(app: AppHandle, task: String) -> Result<(), Reason> {
        laptops(&app)?.stop(&task).await
    }
    #[tauri::command]
    pub async fn companion_send(
        app: AppHandle,
        text: String,
        after: Option<(String, String)>,
        folder: Option<String>,
    ) -> Result<Sent, Reason> {
        laptops(&app)?.send(text, after, folder).await
    }
    #[tauri::command]
    pub async fn companion_send_again(app: AppHandle, operation: String) -> Result<Sent, Reason> {
        laptops(&app)?.send_again(&operation).await
    }
    #[tauri::command]
    pub async fn companion_dismiss(app: AppHandle, operation: String) -> Result<(), Reason> {
        laptops(&app)?.dismiss(&operation).await
    }
    #[tauri::command]
    pub async fn companion_review(app: AppHandle, approval: String) -> Result<Review, Reason> {
        Ok((*laptops(&app)?.review(&approval).await?).clone())
    }
    #[tauri::command]
    pub async fn companion_end_review(app: AppHandle) -> Result<(), Reason> {
        laptops(&app)?.end_review().await
    }
    #[tauri::command]
    pub async fn companion_approving(app: AppHandle) -> Result<(), Reason> {
        laptops(&app)?.approving().await
    }
    #[tauri::command]
    pub async fn companion_set_up_approving(app: AppHandle) -> Result<(), Reason> {
        laptops(&app)?.set_up_approving().await
    }
    #[tauri::command]
    pub async fn companion_approve(app: AppHandle, review: String) -> Result<(), Reason> {
        let laptops = laptops(&app)?;
        const TITLE: &str = "Approve this note?";
        let mut asked = false;
        let ask = |question: &str| {
            asked = true;
            confirm(&app, TITLE, "Approve", question)
        };
        let approved = laptops.approve(&review, ask).await;
        // A call that was refused at once must not close another one's dialog.
        if asked {
            #[cfg(target_os = "ios")]
            close_question(&app, TITLE);
        }
        approved
    }
    #[tauri::command]
    pub async fn companion_deny(
        app: AppHandle,
        approval: String,
        binding: String,
    ) -> Result<(), Reason> {
        laptops(&app)?.deny(&approval, &binding).await
    }
    #[tauri::command]
    pub async fn companion_renew(app: AppHandle) -> Result<(), Reason> {
        laptops(&app)?.renew().await
    }
    #[tauri::command]
    pub async fn companion_forget(app: AppHandle) -> Result<(), Reason> {
        laptops(&app)?.forget().await
    }
    #[tauri::command]
    pub async fn companion_background(app: AppHandle) -> Result<(), Reason> {
        laptops(&app)?.background();
        Ok(())
    }
    #[tauri::command]
    pub async fn companion_foreground(app: AppHandle) -> Result<(), Reason> {
        laptops(&app)?.foreground().await
    }
}
