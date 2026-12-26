//! The connection to the user's Gmail: which account, its key in the
//! Keychain, and ending it. The design is in docs/gmail.md.
use crate::gmail_auth::{Google, OAuthClient, Problem, Secret, Waiting};
use serde::Serialize;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{oneshot, Mutex as AsyncMutex};

const SIGN_IN_TIME: Duration = Duration::from_secs(5 * 60);
/// A new access token is fetched when the old one has less left than this.
const SPARE: Duration = Duration::from_secs(60);

/// A place for secrets. A call can wait on the user (a Keychain prompt), so
/// `Gmail` makes each from a blocking thread.
pub trait Vault: Send + Sync {
    /// The names of what is stored. Never asks the user for anything.
    fn names(&self) -> Result<Vec<String>, String>;
    fn read(&self, name: &str) -> Result<Secret, String>;
    /// Adds or replaces.
    fn write(&self, name: &str, value: &Secret) -> Result<(), String>;
    /// Removing what isn't there succeeds.
    fn delete(&self, name: &str) -> Result<(), String>;
}
const CLIENT: &str = "client";
/// The account's address follows, so that it can be shown without reading the
/// token, which macOS may ask the user about.
const ACCOUNT: &str = "account:";

/// What the page may know. Never a token, a code or the client's secret.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// The user's own Google client is stored.
    pub client: bool,
    pub account: Option<String>,
    /// The account's sign-in no longer works.
    pub expired: bool,
    pub signing_in: bool,
    /// Why the last sign-in failed.
    pub problem: Option<String>,
}
/// How a disconnect ended. Everything here is deleted either way.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Disconnected {
    /// Google confirmed that the access has ended.
    pub revoked: bool,
}
#[derive(Default)]
struct State {
    /// The Keychain was looked at.
    loaded: bool,
    client: bool,
    account: Option<String>,
    expired: bool,
    problem: Option<String>,
    /// The sign-in under way. Dropping it ends the wait.
    attempt: Option<(u64, oneshot::Sender<()>)>,
    attempts: u64,
    access: Option<(Secret, Instant)>,
}
type OpenPage = Box<dyn Fn(&str) -> Result<(), String> + Send + Sync>;
pub struct Gmail {
    pub(crate) google: Google,
    vault: Arc<dyn Vault>,
    /// Opens a page in the user's browser.
    open: OpenPage,
    sign_in_time: Duration,
    /// How long to wait when Google is busy.
    pub(crate) pause: Duration,
    state: Mutex<State>,
    /// Held while the stored key changes or is used to get an access token, so
    /// that nothing brings back a key that a disconnect has just deleted.
    changing: AsyncMutex<()>,
}
impl Gmail {
    pub fn new(
        google: Google,
        vault: Arc<dyn Vault>,
        open: impl Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            google,
            vault,
            open: Box::new(open),
            sign_in_time: SIGN_IN_TIME,
            pause: crate::gmail_api::PAUSE,
            state: Mutex::default(),
            changing: AsyncMutex::default(),
        }
    }
    async fn vault<T: Send + 'static>(
        &self,
        act: impl FnOnce(&dyn Vault) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let vault = self.vault.clone();
        tokio::task::spawn_blocking(move || act(&*vault))
            .await
            .map_err(|_| "The Keychain can’t be used right now.".to_string())?
    }
    /// Reads what is stored, once per run.
    async fn load(&self) -> Result<(), String> {
        if self.state.lock().unwrap().loaded {
            return Ok(());
        }
        let names = self.vault(|vault| vault.names()).await?;
        let mut state = self.state.lock().unwrap();
        if !state.loaded {
            state.loaded = true;
            state.client = names.iter().any(|name| name == CLIENT);
            let account = names.iter().find_map(|name| name.strip_prefix(ACCOUNT));
            state.account = account.map(String::from);
        }
        Ok(())
    }
    pub async fn status(&self) -> Result<Status, String> {
        self.load().await?;
        let state = self.state.lock().unwrap();
        Ok(Status {
            client: state.client,
            account: state.account.clone(),
            expired: state.expired,
            signing_in: state.attempt.is_some(),
            problem: state.problem.clone(),
        })
    }
    /// Stores the user's own Google client. Not while an account is connected:
    /// its key works only with the client that it was made for.
    pub async fn set_client(&self, id: &str, secret: &str) -> Result<(), String> {
        let (id, secret) = (id.trim(), secret.trim());
        let plain =
            |s: &str| !s.is_empty() && s.len() <= 256 && s.bytes().all(|b| b.is_ascii_graphic());
        if !plain(id) || !id.ends_with(".apps.googleusercontent.com") {
            return Err("That isn’t a client ID. It ends in .apps.googleusercontent.com.".into());
        }
        if !plain(secret) {
            return Err("Enter the client secret as Google shows it.".into());
        }
        let _changing = self.changing.lock().await;
        self.load().await?;
        self.no_account()?;
        let stored = serde_json::json!({ "id": id, "secret": secret }).to_string();
        self.vault(move |vault| vault.write(CLIENT, &Secret::new(stored)))
            .await?;
        let mut state = self.state.lock().unwrap();
        state.client = true;
        state.problem = None;
        Ok(())
    }
    pub async fn remove_client(&self) -> Result<(), String> {
        let _changing = self.changing.lock().await;
        self.load().await?;
        self.no_account()?;
        self.vault(|vault| vault.delete(CLIENT)).await?;
        let mut state = self.state.lock().unwrap();
        state.client = false;
        state.problem = None;
        Ok(())
    }
    fn no_account(&self) -> Result<(), String> {
        let state = self.state.lock().unwrap();
        if state.account.is_some() {
            Err("Disconnect Gmail first.".into())
        } else if state.attempt.is_some() {
            Err("Finish or cancel the sign-in first.".into())
        } else {
            Ok(())
        }
    }
    async fn client(&self) -> Result<OAuthClient, String> {
        let stored = self.vault(|vault| vault.read(CLIENT)).await?;
        let damaged = || "The stored Google client is damaged. Enter it again.".to_string();
        let stored: serde_json::Value =
            serde_json::from_str(stored.expose()).map_err(|_| damaged())?;
        let field = |name: &str| stored[name].as_str().map(String::from).ok_or_else(damaged);
        Ok(OAuthClient {
            id: field("id")?,
            secret: Secret::new(field("secret")?),
        })
    }
    /// Opens Google's page in the browser and returns. How it ended is in the
    /// status.
    pub async fn sign_in(self: &Arc<Self>) -> Result<(), String> {
        self.load().await?;
        let (id, cancelled) = {
            let mut state = self.state.lock().unwrap();
            if !state.client {
                return Err("Enter your Google client first.".into());
            }
            if state.account.is_some() && !state.expired {
                return Err("Gmail is already connected.".into());
            }
            if state.attempt.is_some() {
                return Err("A sign-in is already open in your browser.".into());
            }
            state.problem = None;
            state.attempts += 1;
            let (cancel, cancelled) = oneshot::channel();
            state.attempt = Some((state.attempts, cancel));
            (state.attempts, cancelled)
        };
        let ready = async {
            let client = self.client().await?;
            let waiting = Waiting::start().await?;
            let page = waiting.page(&self.google, &client)?;
            if !self.current(id) {
                return Err("The sign-in was cancelled.".into());
            }
            (self.open)(&page)?;
            Ok::<_, String>((client, waiting))
        };
        let (client, waiting) = match ready.await {
            Ok(ready) => ready,
            Err(error) => {
                self.finish(id, None);
                return Err(error);
            }
        };
        let gmail = self.clone();
        tokio::spawn(async move {
            let (verifier, redirect) = (waiting.verifier.clone(), waiting.redirect.clone());
            let code = tokio::select! {
                _ = cancelled => return,
                code = tokio::time::timeout(gmail.sign_in_time, waiting.code()) => {
                    code.unwrap_or(Err(Problem::TimedOut))
                }
            };
            let connected = match code {
                Ok(code) => {
                    gmail
                        .connect(id, &client, &code, &verifier, &redirect)
                        .await
                }
                Err(problem) => Err(problem.to_string()),
            };
            gmail.finish(id, connected.err());
        });
        Ok(())
    }
    /// Trades the code for tokens and stores the key. Whatever goes wrong after
    /// Google gave access, that access is ended again.
    async fn connect(
        &self,
        id: u64,
        client: &OAuthClient,
        code: &Secret,
        verifier: &Secret,
        redirect: &str,
    ) -> Result<(), String> {
        let say = |problem: Problem| problem.to_string();
        let tokens = self
            .google
            .exchange(client, code, verifier, redirect)
            .await
            .map_err(|problem| match problem {
                // Here it is the code that Google didn't take.
                Problem::Expired => say(Problem::Unexpected),
                other => say(other),
            })?;
        let stored = async {
            if !tokens.only_read() {
                return Err(say(Problem::Scope));
            }
            let refresh = tokens
                .refresh
                .clone()
                .ok_or_else(|| say(Problem::Unexpected))?;
            let address = self.google.address(&tokens.access).await.map_err(say)?;
            let _changing = self.changing.lock().await;
            if !self.current(id) {
                return Err("The sign-in was cancelled.".into());
            }
            let before = self.state.lock().unwrap().account.clone();
            if before.is_some_and(|before| before != address) {
                return Err(
                    "That is another account. To change accounts, disconnect Gmail first.".into(),
                );
            }
            let name = format!("{ACCOUNT}{address}");
            self.vault(move |vault| vault.write(&name, &refresh))
                .await?;
            let mut state = self.state.lock().unwrap();
            state.account = Some(address);
            state.expired = false;
            state.access = Some((tokens.access.clone(), Instant::now() + tokens.lasts));
            Ok(())
        }
        .await;
        if stored.is_err() {
            let token = tokens.refresh.as_ref().unwrap_or(&tokens.access);
            let _ = self.google.revoke(token).await;
        }
        stored
    }
    /// Whether this sign-in is still the one the user is waiting for.
    fn current(&self, id: u64) -> bool {
        let state = self.state.lock().unwrap();
        state.attempt.as_ref().is_some_and(|(at, _)| *at == id)
    }
    fn finish(&self, id: u64, problem: Option<String>) {
        if self.current(id) {
            let mut state = self.state.lock().unwrap();
            state.attempt = None;
            state.problem = problem;
        }
    }
    pub fn cancel(&self) {
        self.state.lock().unwrap().attempt = None;
    }
    /// A token for the Gmail API, fetched again when the old one runs out.
    pub async fn access(&self) -> Result<Secret, String> {
        self.load().await?;
        let _changing = self.changing.lock().await;
        let account = {
            let state = self.state.lock().unwrap();
            if let Some((token, until)) = &state.access {
                if *until > Instant::now() + SPARE {
                    return Ok(token.clone());
                }
            }
            let account = state.account.clone().ok_or("Gmail isn’t connected.")?;
            if state.expired {
                return Err(Problem::Expired.to_string());
            }
            account
        };
        let name = format!("{ACCOUNT}{account}");
        let client = self.client().await?;
        let reading = name.clone();
        let stored = self.vault(move |vault| vault.read(&reading)).await?;
        let tokens = match self.google.refresh(&client, &stored).await {
            Ok(tokens) => tokens,
            Err(problem) => {
                let mut state = self.state.lock().unwrap();
                state.access = None;
                state.expired = problem == Problem::Expired;
                return Err(problem.to_string());
            }
        };
        // Google may replace the key.
        if let Some(next) = tokens.refresh.filter(|t| t.expose() != stored.expose()) {
            self.vault(move |vault| vault.write(&name, &next)).await?;
        }
        let until = Instant::now() + tokens.lasts;
        self.state.lock().unwrap().access = Some((tokens.access.clone(), until));
        Ok(tokens.access)
    }
    /// Drops an access token that Google no longer takes, unless there is a
    /// newer one already.
    pub(crate) fn forget_access(&self, token: &Secret) {
        let mut state = self.state.lock().unwrap();
        let same = |(kept, _): &(Secret, Instant)| kept.expose() == token.expose();
        if state.access.as_ref().is_some_and(same) {
            state.access = None;
        }
    }
    /// Ends the access at Google and deletes the key. What is here is deleted
    /// also when Google can't be reached.
    pub async fn disconnect(&self) -> Result<Disconnected, String> {
        self.cancel();
        let _changing = self.changing.lock().await;
        // What is stored counts, not what this run has seen.
        let names = self.vault(|vault| vault.names()).await?;
        let mut revoked = true;
        for name in names.into_iter().filter(|name| name.starts_with(ACCOUNT)) {
            let reading = name.clone();
            let token = self.vault(move |vault| vault.read(&reading)).await;
            revoked &= match token {
                Ok(token) => self.google.revoke(&token).await.is_ok(),
                Err(_) => false,
            };
            let deleted = self.vault(move |vault| vault.delete(&name)).await;
            if let Err(error) = deleted {
                let mut state = self.state.lock().unwrap();
                state.access = None;
                state.expired = true;
                return Err(error);
            }
        }
        let mut state = self.state.lock().unwrap();
        state.account = None;
        state.expired = false;
        state.problem = None;
        state.access = None;
        Ok(Disconnected { revoked })
    }
}

/// The macOS login keychain. macOS lets the app that made an item read it, and
/// asks the user before another app may.
pub struct Keychain {
    service: String,
    open: OpenKeychain,
}
type OpenKeychain = Box<
    dyn Fn() -> Result<
            security_framework::os::macos::keychain::SecKeychain,
            security_framework::base::Error,
        > + Send
        + Sync,
>;
const NOT_FOUND: i32 = -25300; // errSecItemNotFound
fn keychain_error(error: security_framework::base::Error) -> String {
    match error.code() {
        NOT_FOUND => "The key for Gmail is missing from the Keychain. Connect Gmail again.".into(),
        // The user said no, or the keychain is locked.
        -128 | -25293 | -25308 | -25315 | -25243 => {
            "Flare Desk wasn’t allowed to use the Keychain.".into()
        }
        code => format!("The Keychain can’t be used right now (error {code})."),
    }
}
impl Keychain {
    /// `identifier` is the app's, which keeps a test copy apart from the
    /// installed app.
    #[cfg(not(test))]
    pub fn login(identifier: &str) -> Self {
        use security_framework::os::macos::keychain::SecKeychain;
        Self {
            service: format!("{identifier}.gmail"),
            open: Box::new(SecKeychain::default),
        }
    }
}
impl Vault for Keychain {
    fn names(&self) -> Result<Vec<String>, String> {
        use security_framework::item::{ItemClass, ItemSearchOptions, Limit};
        let keychain = (self.open)().map_err(keychain_error)?;
        // Only what the items are called, which macOS gives out freely.
        let found = ItemSearchOptions::new()
            .keychains(&[keychain])
            .class(ItemClass::generic_password())
            .service(&self.service)
            .load_attributes(true)
            .limit(Limit::All)
            .search();
        match found {
            Err(error) if error.code() == NOT_FOUND => Ok(Vec::new()),
            Err(error) => Err(keychain_error(error)),
            Ok(found) => Ok(found
                .iter()
                .filter_map(|item| item.simplify_dict()?.remove("acct"))
                .collect()),
        }
    }
    fn read(&self, name: &str) -> Result<Secret, String> {
        let keychain = (self.open)().map_err(keychain_error)?;
        let found = keychain.find_generic_password(&self.service, name);
        let (value, _) = found.map_err(keychain_error)?;
        let value = std::str::from_utf8(&value).map_err(|_| "The key for Gmail is damaged.")?;
        Ok(Secret::new(value))
    }
    fn write(&self, name: &str, value: &Secret) -> Result<(), String> {
        let keychain = (self.open)().map_err(keychain_error)?;
        keychain
            .set_generic_password(&self.service, name, value.expose().as_bytes())
            .map_err(keychain_error)
    }
    fn delete(&self, name: &str) -> Result<(), String> {
        let keychain = (self.open)().map_err(keychain_error)?;
        let find = || keychain.find_generic_password(&self.service, name);
        match find() {
            Ok((_, item)) => item.delete(),
            Err(error) if error.code() == NOT_FOUND => return Ok(()),
            Err(error) => return Err(keychain_error(error)),
        }
        // The system call reports nothing useful, so look again.
        match find() {
            Err(error) if error.code() == NOT_FOUND => Ok(()),
            Err(error) => Err(keychain_error(error)),
            Ok(_) => Err(
                "The Keychain didn’t delete the key for Gmail. Delete it in Keychain Access."
                    .into(),
            ),
        }
    }
}

/// What the page may ask for. Only macOS debug builds have these.
#[cfg(not(test))]
pub mod commands {
    use super::*;
    use crate::{
        contract::{Submit, Task},
        host::{mail::Mailbox, Host},
        ManagedHost,
    };
    use tauri::{AppHandle, Manager, State};
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

    type Shared<'a> = State<'a, Arc<Gmail>>;
    pub fn start(app: &tauri::App, host: &Host) -> Result<(), String> {
        let handle = app.handle().clone();
        let vault = Arc::new(Keychain::login(&app.config().identifier));
        let gmail = Gmail::new(Google::real()?, vault, move |page| open(&handle, page));
        let gmail = Arc::new(gmail);
        app.manage(gmail.clone());
        let handle = app.handle().clone();
        host.connect_mail(Mailbox::new(gmail, move |address| {
            let handle = handle.clone();
            Box::pin(async move {
                let asked = tokio::task::spawn_blocking(move || may_send(&handle, &address));
                asked.await.unwrap_or(false)
            })
        }));
        Ok(())
    }
    /// Asks in a system dialog, which the page can neither answer nor imitate.
    fn may_send(app: &AppHandle, address: &str) -> bool {
        let text = format!(
            "The answer is made by the model server at {address}. For that, it gets the text of the emails that Flare Desk found.\n\nIf this server passes text on to another computer, your mail goes there too. A model that runs inside Flare Desk keeps it on this Mac.\n\nThis counts until you quit Flare Desk."
        );
        let dialog = app.dialog().message(text);
        dialog
            .title("Send text from your mail to this server?")
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Send".into(),
                "Don’t Send".into(),
            ))
            .blocking_show()
    }
    /// Opens a page in the user's default browser, without starting a program
    /// whose arguments others could read.
    fn open(app: &AppHandle, page: &str) -> Result<(), String> {
        use objc2::{class, msg_send, runtime::AnyObject};
        let page = std::ffi::CString::new(page).map_err(|_| "The address is invalid.")?;
        let (done, opened) = std::sync::mpsc::channel();
        app.run_on_main_thread(move || {
            // SAFETY: plain calls to documented AppKit and Foundation methods, on
            // the main thread, with a string that ends in a zero.
            let ok: bool = unsafe {
                let text: *mut AnyObject =
                    msg_send![class!(NSString), stringWithUTF8String: page.as_ptr()];
                let url: *mut AnyObject = msg_send![class!(NSURL), URLWithString: text];
                let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
                !url.is_null() && msg_send![workspace, openURL: url]
            };
            let _ = done.send(ok);
        })
        .map_err(|_| "Your browser couldn’t be opened.")?;
        match opened.recv_timeout(Duration::from_secs(10)) {
            Ok(true) => Ok(()),
            _ => Err("Your browser couldn’t be opened.".into()),
        }
    }
    #[tauri::command]
    pub async fn gmail_status(gmail: Shared<'_>) -> Result<Status, String> {
        gmail.status().await
    }
    #[tauri::command]
    pub async fn gmail_set_client(
        gmail: Shared<'_>,
        id: String,
        secret: String,
    ) -> Result<(), String> {
        gmail.set_client(&id, &secret).await
    }
    #[tauri::command]
    pub async fn gmail_remove_client(gmail: Shared<'_>) -> Result<(), String> {
        gmail.remove_client().await
    }
    #[tauri::command]
    pub async fn gmail_sign_in(gmail: Shared<'_>) -> Result<(), String> {
        gmail.sign_in().await
    }
    #[tauri::command]
    pub async fn gmail_cancel(gmail: Shared<'_>) -> Result<(), String> {
        gmail.cancel();
        Ok(())
    }
    #[tauri::command]
    pub async fn gmail_disconnect(
        gmail: Shared<'_>,
        host: State<'_, ManagedHost>,
    ) -> Result<Ended, String> {
        let Disconnected { revoked } = gmail.disconnect().await?;
        // The access is gone by now, whatever happens to the answers.
        let host = host.get().cloned();
        let cleared = match host {
            Ok(host) => host.forget_mail().await.is_ok(),
            Err(_) => false,
        };
        Ok(Ended { revoked, cleared })
    }
    #[derive(serde::Serialize)]
    pub struct Ended {
        revoked: bool,
        /// The answers that came from mail are gone too.
        cleared: bool,
    }
    /// The same as `desk_submit`, for a question about the user's mail.
    #[tauri::command]
    pub fn gmail_ask(host: State<'_, ManagedHost>, input: Submit) -> Result<Task, String> {
        host.get()?.submit_about_mail(input)
    }
    /// Opens an email that an answer used, in the user's browser.
    #[tauri::command]
    pub async fn gmail_open(
        app: AppHandle,
        host: State<'_, ManagedHost>,
        conversation_id: String,
        id: String,
    ) -> Result<(), String> {
        let host = host.get()?.clone();
        let page = host.mail_page(&conversation_id, &id).await?;
        let opened = tokio::task::spawn_blocking(move || open(&app, &page));
        opened
            .await
            .map_err(|_| "Your browser couldn’t be opened.")?
    }
}

#[cfg(test)]
#[path = "gmail_tests.rs"]
pub(crate) mod tests;
