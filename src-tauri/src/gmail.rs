//! The connection to the user's Gmail: which account, its key in the
//! Keychain, and ending it. The design is in docs/gmail.md.
use crate::gmail_auth::{Google, OAuthClient, Problem, Secret, Waiting};
use serde::Serialize;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{oneshot, Mutex as AsyncMutex, Notify};

const SIGN_IN_TIME: Duration = Duration::from_secs(5 * 60);
/// A new access token is fetched when the old one has less left than this.
const SPARE: Duration = Duration::from_secs(60);

/// A place for secrets. A call can wait on the user (a Keychain prompt), so
/// `Gmail` makes each from a blocking thread.
pub trait Vault: Send + Sync {
    /// The names of what is stored. Never asks the user for anything.
    fn names(&self) -> Result<Vec<String>, String>;
    fn read(&self, name: &str) -> Result<Secret, String>;
    /// Makes a new item, never one that is there already: whoever made that
    /// one could have let others read it. If this fails, the old one may be gone.
    fn write(&self, name: &str, value: &Secret) -> Result<(), String>;
    /// Removing what isn't there succeeds. Never asks the user for the secret.
    fn delete(&self, name: &str) -> Result<(), String>;
}
const CLIENT: &str = "client";
/// The account's address follows, so that it can be shown without reading the
/// token, which macOS may ask the user about.
const ACCOUNT: &str = "account:";
/// Stored instead of a key that no longer works, so that the account is still
/// known. Google takes it for a key that has expired. It is never sent to end
/// access.
const ENDED: &str = "ended";
const CANCELLED: &str = "The sign-in was cancelled.";
const STILL_THERE: &str = "Disconnecting Gmail didn’t finish. Disconnect it again first.";
const NOT_REVOKED: &str = "Google didn’t confirm that the access has ended. Remove it at myaccount.google.com/connections.";
const OLDER_LEFT: &str = "Gmail is connected, but Google didn’t confirm that your earlier access has ended. If Flare Desk is listed twice at myaccount.google.com/connections, remove the older one.";

/// What the page may know. Never a token, a code or the client's secret.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// The user's own Google client is stored. It is used even if the build
    /// carries one.
    pub client: bool,
    /// The build carries a Google client.
    pub built_in: bool,
    pub account: Option<String>,
    /// The account's sign-in no longer works.
    pub expired: bool,
    pub signing_in: bool,
    /// What went wrong last.
    pub problem: Option<String>,
    /// The user disconnected the account, but its key couldn't be deleted.
    pub leftover: Option<Leftover>,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Leftover {
    /// Google confirmed that the access has ended.
    pub revoked: bool,
}
/// How a disconnect ended.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Disconnected {
    /// Google confirmed that the access has ended.
    pub revoked: bool,
    /// The key is gone from this Mac.
    pub deleted: bool,
}
/// A sign-in, from the click until nothing of it is left to clean up.
struct Attempt {
    id: u64,
    /// Dropping it ends the wait. Gone once the user has cancelled.
    cancel: Option<oneshot::Sender<()>>,
}
/// Why a sign-in failed, and whether access that Google gave has ended.
struct Failed {
    problem: String,
    revoked: bool,
}
/// What became of access that isn't in use, and that no stored key can end.
enum Unused {
    /// Google confirmed that it has ended.
    Ended,
    /// Google didn't. This token can still end it.
    Open(Secret),
}
/// What is noted about the client that the stored key was made with.
struct Noted {
    client: String,
    /// Not in the first notes.
    project: Option<String>,
    older_left: bool,
}
#[derive(Default)]
struct State {
    /// The Keychain was looked at.
    loaded: bool,
    client: bool,
    account: Option<String>,
    /// Why the sign-in no longer works, if so.
    expired: Option<Problem>,
    problem: Option<String>,
    leftover: Option<Leftover>,
    /// The next one can't start before this one is cleaned up: its late end at
    /// Google would end the new access too.
    attempt: Option<Attempt>,
    attempts: u64,
    access: Option<(Secret, Instant)>,
    unused: Option<Unused>,
    /// Keys for access through clients of other projects, which Google hasn't
    /// confirmed to have ended. The stored key can't end that.
    older: Vec<Secret>,
    /// There is such access, but no key for it any more.
    older_lost: bool,
}
type OpenPage = Box<dyn Fn(&str) -> Result<(), String> + Send + Sync>;
pub struct Gmail {
    pub(crate) google: Google,
    vault: Arc<dyn Vault>,
    /// Used if the user has no client of their own.
    built_in: Option<OAuthClient>,
    /// There from the start of a disconnect until the key is deleted. A file,
    /// because the Keychain may be what fails. It says whether Google confirmed.
    unfinished: PathBuf,
    /// Opens a page in the user's browser.
    open: OpenPage,
    sign_in_time: Duration,
    /// How long to wait when Google is busy.
    pub(crate) pause: Duration,
    state: Mutex<State>,
    /// Held while the stored key changes or is used to get an access token, so
    /// that nothing brings back a key that a disconnect has just deleted.
    changing: AsyncMutex<()>,
    /// Told whenever a sign-in has ended.
    ended: Notify,
}
impl Gmail {
    pub fn new(
        google: Google,
        vault: Arc<dyn Vault>,
        unfinished: PathBuf,
        open: impl Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            google,
            vault,
            built_in: None,
            unfinished,
            open: Box::new(open),
            sign_in_time: SIGN_IN_TIME,
            pause: crate::gmail_api::PAUSE,
            state: Mutex::default(),
            changing: AsyncMutex::default(),
            ended: Notify::new(),
        }
    }
    pub fn with_client(mut self, built_in: Option<OAuthClient>) -> Self {
        self.built_in = built_in;
        self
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
            let note = std::fs::read(&self.unfinished).ok();
            if account.is_none() {
                // Its key was deleted elsewhere. The next one is another key.
                let _ = self.forget();
            }
            let noted = self.noted().filter(|_| account.is_some());
            if noted.as_ref().is_some_and(|noted| noted.older_left) && state.older.is_empty() {
                state.older_lost = true;
            }
            if account.is_some() && !state.client {
                // The build's client may be another one now. A key is never sent
                // with a client that it wasn't made for.
                match &self.built_in {
                    None => state.expired = Some(Problem::NoClient),
                    Some(client) if noted.is_some_and(|noted| noted.client != client.mark()) => {
                        state.expired = Some(Problem::OtherClient);
                    }
                    Some(_) => {}
                }
            }
            state.leftover = note.filter(|_| account.is_some()).map(|note| Leftover {
                revoked: note == b"revoked",
            });
        }
        Ok(())
    }
    pub async fn status(&self) -> Result<Status, String> {
        self.load().await?;
        let state = self.state.lock().unwrap();
        Ok(Status {
            client: state.client,
            built_in: self.built_in.is_some(),
            account: state.account.clone(),
            expired: state.expired.is_some(),
            signing_in: state.attempt.as_ref().is_some_and(|a| a.cancel.is_some()),
            problem: state.problem.clone().or_else(|| {
                let more = state.expired.filter(|why| *why != Problem::Expired);
                more.map(|why| why.to_string())
            }),
            leftover: state.leftover,
        })
    }
    /// Stores the user's own Google client. Not while an account is connected:
    /// its key works only with the client that it was made for.
    pub async fn set_client(&self, id: &str, secret: &str) -> Result<(), String> {
        self.store_client(OAuthClient::new(id, secret)?).await
    }
    /// The same with the file that Google offers. False if none was chosen.
    pub async fn set_client_from(&self, file: Option<PathBuf>) -> Result<bool, String> {
        let Some(file) = file else {
            return Ok(false);
        };
        let read = tokio::task::spawn_blocking(move || OAuthClient::from_file(&file));
        let client = read
            .await
            .map_err(|_| "Flare Desk can’t open that file.")??;
        self.store_client(client).await?;
        Ok(true)
    }
    async fn store_client(&self, client: OAuthClient) -> Result<(), String> {
        let (id, secret) = (client.id, client.secret.expose());
        let _changing = self.changing.lock().await;
        self.load().await?;
        self.no_account()?;
        let stored = serde_json::json!({ "id": id, "secret": secret }).to_string();
        let stored = self.vault(move |vault| vault.write(CLIENT, &Secret::new(stored)));
        if let Err(error) = stored.await {
            // The old one may be gone.
            self.state.lock().unwrap().loaded = false;
            return Err(error);
        }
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
    /// The one to use. It can't change while an account is connected, except
    /// by another build. Then Google refuses the key.
    async fn client(&self) -> Result<OAuthClient, String> {
        if !self.state.lock().unwrap().client {
            if let Some(client) = &self.built_in {
                return Ok(client.clone());
            }
        }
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
            if !state.client && self.built_in.is_none() {
                return Err("Enter your Google client first.".into());
            }
            if state.leftover.is_some() {
                return Err(STILL_THERE.into());
            }
            if state.account.is_some() && state.expired.is_none() {
                return Err("Gmail is already connected.".into());
            }
            match &state.attempt {
                Some(Attempt { cancel: None, .. }) => {
                    return Err(
                        "The last sign-in is still being cancelled. Try again in a moment.".into(),
                    )
                }
                Some(_) => return Err("A sign-in is already open in your browser.".into()),
                None => {}
            }
            state.problem = None;
            state.attempts += 1;
            let (cancel, cancelled) = oneshot::channel();
            let id = state.attempts;
            state.attempt = Some(Attempt {
                id,
                cancel: Some(cancel),
            });
            (id, cancelled)
        };
        let ready = async {
            let client = {
                // One may just be being stored. From here on, none can be: this
                // sign-in is in the way.
                let _changing = self.changing.lock().await;
                self.load().await?;
                self.client().await?
            };
            let waiting = Waiting::start().await?;
            let page = waiting.page(&self.google, &client)?;
            if !self.current(id) {
                return Err(CANCELLED.into());
            }
            (self.open)(&page)?;
            Ok::<_, String>((client, waiting))
        };
        let (client, waiting) = match ready.await {
            Ok(ready) => ready,
            Err(error) => {
                self.finish(None);
                return Err(error);
            }
        };
        let gmail = self.clone();
        tokio::spawn(async move {
            let (verifier, redirect) = (waiting.verifier.clone(), waiting.redirect.clone());
            let nonce = waiting.nonce.clone();
            let code = tokio::select! {
                _ = cancelled => return gmail.finish(None),
                code = tokio::time::timeout(gmail.sign_in_time, waiting.code()) => {
                    code.unwrap_or(Err(Problem::TimedOut))
                }
            };
            let connected = match code {
                Ok(code) => {
                    gmail
                        .connect(id, &client, &code, &verifier, &redirect, &nonce)
                        .await
                }
                Err(problem) => Err(Failed {
                    problem: problem.to_string(),
                    revoked: true,
                }),
            };
            let current = gmail.current(id);
            gmail.finish(match connected {
                Ok(note) => note,
                Err(Failed { problem, revoked }) if !revoked => {
                    Some(format!("{problem} {NOT_REVOKED}"))
                }
                // The user knows that they cancelled it.
                Err(failed) => current.then_some(failed.problem),
            });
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
        nonce: &Secret,
    ) -> Result<Option<String>, Failed> {
        let say = |problem: Problem| problem.to_string();
        let tokens = self
            .google
            .exchange(client, code, verifier, redirect)
            .await
            .map_err(|problem| match problem {
                // Here it is the code that Google didn't take.
                Problem::Expired => say(Problem::Unexpected),
                other => say(other),
            })
            .map_err(|problem| Failed {
                problem,
                revoked: true,
            })?;
        // Whether this is access to the account that is known here.
        let mut same = false;
        // Whether the stored key is for access through another project, which
        // ending this one leaves as it is.
        let mut other = false;
        let stored = async {
            if !tokens.as_asked() {
                return Err(say(Problem::Scope));
            }
            let refresh = tokens
                .refresh
                .clone()
                .ok_or_else(|| say(Problem::Unexpected))?;
            let address = tokens
                .address(client, nonce, crate::contract::now() / 1000)
                .ok_or_else(|| say(Problem::Unexpected))?;
            let _changing = self.changing.lock().await;
            if !self.current(id) {
                return Err(CANCELLED.into());
            }
            let before = self.state.lock().unwrap().account.clone();
            let renewed = before.is_some();
            if before.is_some_and(|before| before != address) {
                return Err(
                    "That is another account. To change accounts, disconnect Gmail first.".into(),
                );
            }
            same = true;
            let changed = self.state.lock().unwrap().expired == Some(Problem::OtherClient);
            let project = self.noted().and_then(|noted| noted.project);
            other = changed && project.as_ref() != Some(&client.project_mark());
            let old = if other {
                self.old_key(&address).await
            } else {
                None
            };
            {
                // Under the lock, so that a disconnect can only write it later.
                let state = self.state.lock().unwrap();
                if !state.waits_for(id) {
                    return Err(CANCELLED.into());
                }
                self.forget()?;
            }
            let name = format!("{ACCOUNT}{address}");
            let writing = name.clone();
            let written = self.vault(move |vault| vault.write(&writing, &refresh));
            if let Err(error) = written.await {
                if let Some(old) = old {
                    self.put_back(&name, old).await;
                }
                return Err(error);
            }
            let connected = {
                // The write can wait on the user, who may have cancelled.
                let mut state = self.state.lock().unwrap();
                if state.waits_for(id) {
                    state.account = Some(address.clone());
                    state.expired = None;
                    state.access = Some((tokens.access.clone(), Instant::now() + tokens.lasts));
                    state.unused = None;
                    if other {
                        match &old {
                            // Without the project, ending it could end the new
                            // access too.
                            Some(old) if project.is_some() => state.older.push(old.clone()),
                            _ => state.older_lost = true,
                        }
                    }
                    true
                } else {
                    false
                }
            };
            if connected {
                // Before asking Google, so that quitting doesn't lose it.
                self.note_client(client);
                let ended = self.end_older().await;
                self.note_client(client);
                return Ok((other && !ended).then(|| OLDER_LEFT.to_string()));
            }
            if let Some(old) = old {
                self.put_back(&name, old).await;
                return Err(CANCELLED.into());
            }
            let undone = self.vault(move |vault| {
                if renewed && vault.write(&name, &Secret::new(ENDED)).is_ok() {
                    return Ok(());
                }
                vault.delete(&name)
            });
            if undone.await.is_err() {
                self.state.lock().unwrap().account = Some(address);
                self.leave(Leftover { revoked: false });
            }
            Err(CANCELLED.into())
        }
        .await;
        let problem = match stored {
            Ok(note) => return Ok(note),
            Err(problem) => problem,
        };
        let token = tokens.refresh.as_ref().unwrap_or(&tokens.access);
        let revoked = self.google.revoke(token).await.is_ok();
        if same && !other {
            self.state.lock().unwrap().unused = Some(Unused::after(revoked, token));
        } else if same && !revoked {
            self.state.lock().unwrap().older.push(token.clone());
        }
        if revoked && !other && self.state.lock().unwrap().leftover.is_some() {
            self.leave(Leftover { revoked });
        }
        Err(Failed { problem, revoked })
    }
    /// The key that the account had until now, if it can still end access.
    async fn old_key(&self, address: &str) -> Option<Secret> {
        if let Some(Unused::Open(token)) = &self.state.lock().unwrap().unused {
            return Some(token.clone());
        }
        let name = format!("{ACCOUNT}{address}");
        let key = self.vault(move |vault| vault.read(&name)).await.ok();
        key.filter(|key| key.expose() != ENDED)
    }
    /// Stores the old key again after a sign-in that came to nothing, so that a
    /// later one or a disconnect can end its access.
    async fn put_back(&self, name: &str, old: Secret) {
        let (name, key) = (name.to_string(), old.clone());
        let stored = self.vault(move |vault| {
            vault.write(&name, &key).inspect_err(|_| {
                // Not the new one either.
                let _ = vault.delete(&name);
            })
        });
        if stored.await.is_err() {
            self.state.lock().unwrap().unused = Some(Unused::Open(old));
        }
    }
    /// Ends access that the stored key can't end. Whether Google confirmed all.
    async fn end_older(&self) -> bool {
        let older = std::mem::take(&mut self.state.lock().unwrap().older);
        let mut left = Vec::new();
        for key in older {
            if self.google.revoke(&key).await.is_err() {
                left.push(key);
            }
        }
        let mut state = self.state.lock().unwrap();
        state.older = left;
        state.older.is_empty() && !state.older_lost
    }
    /// Whether the user is still waiting for this sign-in.
    fn current(&self, id: u64) -> bool {
        self.state.lock().unwrap().waits_for(id)
    }
    /// Every sign-in ends here, when nothing of it is left to do.
    fn finish(&self, problem: Option<String>) {
        let mut state = self.state.lock().unwrap();
        state.attempt = None;
        state.problem = problem;
        drop(state);
        self.ended.notify_waiters();
    }
    /// Tells the sign-in to stop.
    fn stop(&self) {
        if let Some(attempt) = &mut self.state.lock().unwrap().attempt {
            attempt.cancel = None;
        }
    }
    /// Stops the sign-in and waits until access that Google already gave has
    /// ended. The status says so if it didn't.
    pub async fn cancel(&self) {
        self.stop();
        loop {
            let ended = self.ended.notified();
            // A new one that was started meanwhile isn't meant.
            let cleaning = matches!(
                self.state.lock().unwrap().attempt,
                Some(Attempt { cancel: None, .. })
            );
            if !cleaning {
                return;
            }
            ended.await;
        }
    }
    /// Remembers, also after a restart, that a key is still to be deleted.
    fn leave(&self, leftover: Leftover) {
        self.state.lock().unwrap().leftover = Some(leftover);
        self.note(leftover);
    }
    fn note(&self, leftover: Leftover) {
        let note: &[u8] = if leftover.revoked { b"revoked" } else { b"" };
        // If this fails too, it is known until the app quits.
        let _ = std::fs::write(&self.unfinished, note);
    }
    /// The file that says which client the stored key was made with.
    fn made_with(&self) -> PathBuf {
        self.unfinished.with_file_name("gmail-client-used")
    }
    fn noted(&self) -> Option<Noted> {
        let note = std::fs::read_to_string(self.made_with()).ok()?;
        let mut lines = note.lines().map(String::from);
        Some(Noted {
            client: lines.next()?,
            project: lines.next(),
            older_left: lines.next().is_some(),
        })
    }
    /// Without the note, a changed client shows only when Google refuses.
    fn note_client(&self, client: &OAuthClient) {
        let state = self.state.lock().unwrap();
        let left = !state.older.is_empty() || state.older_lost;
        let mut note = format!("{}\n{}\n", client.mark(), client.project_mark());
        if left {
            note.push_str("older access left\n");
        }
        let _ = std::fs::write(self.made_with(), note);
    }
    fn forget(&self) -> Result<(), String> {
        match std::fs::remove_file(&self.unfinished) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err("Flare Desk couldn’t write to its own folder. Try again.".into())
            }
            _ => Ok(()),
        }
    }
    /// A token for the Gmail API, fetched again when the old one runs out.
    /// It goes on when the caller has given up: Google may just have replaced the
    /// key, and a disconnect has to wait until the new one is stored.
    pub async fn access(self: &Arc<Self>) -> Result<Secret, String> {
        let gmail = self.clone();
        let access = tokio::spawn(async move { gmail.current_access().await });
        access
            .await
            .unwrap_or_else(|_| Err(Problem::Unexpected.to_string()))
    }
    async fn current_access(&self) -> Result<Secret, String> {
        self.load().await?;
        let _changing = self.changing.lock().await;
        let account = {
            let state = self.state.lock().unwrap();
            if state.leftover.is_some() {
                return Err(STILL_THERE.into());
            }
            if let Some((token, until)) = &state.access {
                if *until > Instant::now() + SPARE {
                    return Ok(token.clone());
                }
            }
            let account = state.account.clone().ok_or("Gmail isn’t connected.")?;
            if let Some(why) = state.expired {
                return Err(why.to_string());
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
                state.expired = (problem == Problem::Expired).then_some(problem);
                return Err(problem.to_string());
            }
        };
        // Google took the key, so it was made with this client.
        self.note_client(&client);
        // Google may replace the key.
        if let Some(next) = tokens
            .refresh
            .clone()
            .filter(|t| t.expose() != stored.expose())
        {
            let storing = next.clone();
            let stored = self.vault(move |vault| vault.write(&name, &storing)).await;
            if stored.is_err() {
                // The old key may be gone, and the new one is known only here.
                let revoked = self.google.revoke(&next).await.is_ok();
                let mut said =
                    "The new key for Gmail couldn’t be stored in the Keychain. Sign in again."
                        .to_string();
                if !revoked {
                    said = format!("{said} {NOT_REVOKED}");
                }
                let mut state = self.state.lock().unwrap();
                state.access = None;
                state.unused = Some(Unused::after(revoked, &next));
                state.expired = Some(Problem::Expired);
                state.problem = Some(said.clone());
                return Err(said);
            }
        }
        // The permission may have changed since. Google may leave it out if not.
        if tokens.scope.is_some() && !tokens.as_asked() {
            let mut state = self.state.lock().unwrap();
            state.access = None;
            state.expired = Some(Problem::Scope);
            return Err(Problem::Scope.to_string());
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
    /// Google took neither the last access token nor this new one, so the user
    /// has to sign in again.
    pub(crate) fn expire(&self, token: &Secret) {
        let mut state = self.state.lock().unwrap();
        let same = |(kept, _): &(Secret, Instant)| kept.expose() == token.expose();
        if state.access.as_ref().is_some_and(same) {
            state.access = None;
            state.expired = Some(Problem::NotAccepted);
        }
    }
    /// Ends the access at Google and deletes the key. What is here is deleted
    /// also when Google can't be reached.
    pub async fn disconnect(&self) -> Result<Disconnected, String> {
        self.stop();
        let loaded = self.load().await;
        if loaded.is_ok() {
            // Before anything that takes time, so that quitting doesn't lose it.
            let earlier = self.state.lock().unwrap().leftover;
            self.note(earlier.unwrap_or(Leftover { revoked: false }));
        }
        self.cancel().await;
        let _changing = self.changing.lock().await;
        // First, so that nothing goes on with it whatever happens below.
        let access = self.state.lock().unwrap().access.take();
        let access = access.filter(|(_, until)| *until > Instant::now() + SPARE);
        loaded?;
        let (account, unused, earlier) = {
            let mut state = self.state.lock().unwrap();
            (state.account.clone(), state.unused.take(), state.leftover)
        };
        let older = self.end_older().await;
        // An earlier try may have got this far.
        let mut revoked = older
            && (earlier.is_some_and(|leftover| leftover.revoked)
                || matches!(unused, Some(Unused::Ended)));
        // What can end the access without the stored key.
        let newest = match unused {
            Some(Unused::Open(token)) => Some(token),
            _ => None,
        };
        let spare = access.map(|(token, _)| token);
        self.leave(Leftover { revoked });
        // What is stored counts, not what this run has seen.
        let names = self.vault(|vault| vault.names()).await;
        let mut deleted = names.is_ok();
        let mut names = names.unwrap_or_default();
        names.retain(|name| name.starts_with(ACCOUNT));
        if !revoked {
            let own = account.map(|address| format!("{ACCOUNT}{address}"));
            let mut asked = names.clone();
            // Its key is missing, or the Keychain can't be used.
            asked.extend(own.clone().filter(|own| !names.contains(own)));
            // Only what Google confirmed counts, so nothing sent is not enough.
            revoked = !asked.is_empty();
            for name in asked {
                let known = own.as_ref() == Some(&name);
                let key = self.vault(move |vault| vault.read(&name)).await.ok();
                let key = key.filter(|key| key.expose() != ENDED);
                // Google ends the whole access with any of them.
                let token = if known {
                    newest.clone().or(key).or_else(|| spare.clone())
                } else {
                    key
                };
                revoked &= match token {
                    Some(token) => self.google.revoke(&token).await.is_ok(),
                    None => false,
                };
            }
            revoked &= older;
            // Deleting can wait on the user, who may quit.
            self.leave(Leftover { revoked });
        }
        for name in names {
            let gone = self.vault(move |vault| vault.delete(&name)).await;
            deleted &= gone.is_ok();
        }
        if !deleted {
            // For the next try, if the key still can't be read then.
            let left = newest.or(spare);
            self.state.lock().unwrap().unused = left.map(|token| Unused::after(revoked, &token));
            self.leave(Leftover { revoked });
            return Ok(Disconnected { revoked, deleted });
        }
        // If this fails, the next start or sign-in does it.
        let _ = self.forget();
        let _ = std::fs::remove_file(self.made_with());
        let mut state = self.state.lock().unwrap();
        state.account = None;
        state.expired = None;
        state.problem = None;
        state.leftover = None;
        state.older.clear();
        state.older_lost = false;
        Ok(Disconnected { revoked, deleted })
    }
}
impl Unused {
    fn after(revoked: bool, token: &Secret) -> Self {
        if revoked {
            Self::Ended
        } else {
            Self::Open(token.clone())
        }
    }
}
impl State {
    fn waits_for(&self, id: u64) -> bool {
        let attempt = self.attempt.as_ref();
        attempt.is_some_and(|attempt| attempt.id == id && attempt.cancel.is_some())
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
impl Keychain {
    /// A search for the app's own items.
    fn items(&self) -> Result<security_framework::item::ItemSearchOptions, String> {
        use security_framework::item::{ItemClass, ItemSearchOptions};
        let keychain = (self.open)().map_err(keychain_error)?;
        let mut items = ItemSearchOptions::new();
        items
            .keychains(&[keychain])
            .class(ItemClass::generic_password())
            .service(&self.service);
        Ok(items)
    }
}
impl Vault for Keychain {
    fn names(&self) -> Result<Vec<String>, String> {
        use security_framework::item::Limit;
        // Only what the items are called, which macOS gives out freely.
        let found = self
            .items()?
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
        self.delete(name)?;
        // Adding fails when the item exists. Setting would keep its access list.
        let keychain = (self.open)().map_err(keychain_error)?;
        keychain
            .add_generic_password(&self.service, name, value.expose().as_bytes())
            .map_err(keychain_error)
    }
    fn delete(&self, name: &str) -> Result<(), String> {
        use security_framework::item::{Limit, Reference, SearchResult};
        // Only a reference. Reading the secret first, as the usual search does,
        // could make macOS ask the user. SecItemDelete refuses an item that
        // another program made, such as an earlier build of this app.
        let found = self
            .items()?
            .account(name)
            .load_refs(true)
            .limit(Limit::All)
            .search();
        match found {
            Err(error) if error.code() == NOT_FOUND => return Ok(()),
            Err(error) => return Err(keychain_error(error)),
            Ok(found) => {
                for item in found {
                    if let SearchResult::Ref(Reference::KeychainItem(item)) = item {
                        item.delete();
                    }
                }
            }
        }
        // The system call reports nothing useful, so look again.
        if self.names()?.iter().any(|left| left == name) {
            return Err(
                "The Keychain didn’t delete the key for Gmail. Delete it in Keychain Access."
                    .into(),
            );
        }
        Ok(())
    }
}

/// Google's page that makes a project and a client in one go, for the user's own
/// account only. The type and the mark for an AI-powered agent are chosen on it.
#[cfg_attr(test, allow(dead_code))]
const SETUP_PAGE: &str = "https://console.cloud.google.com/auth/overview/personal?apis=ws,wsmcp,tasksmcp&clientType=desktop&isAgent=true";

/// The files that the user dropped on the window last. The page learns that
/// there was a drop and can ask to use it, but can't name a file. It asks at
/// once if it shows the setup. Otherwise the drop is forgotten.
#[derive(Clone, Default)]
pub struct Dropped(Arc<Mutex<(u64, Vec<PathBuf>)>>);
impl Dropped {
    const KEPT: Duration = Duration::from_secs(2);
    /// Returns what forgets them again.
    pub fn put(&self, files: &[PathBuf]) -> impl std::future::Future<Output = ()> + Send {
        let mut kept = self.0.lock().unwrap();
        *kept = (kept.0 + 1, files.to_vec());
        let (dropped, number) = (self.clone(), kept.0);
        async move {
            tokio::time::sleep(Self::KEPT).await;
            let mut kept = dropped.0.lock().unwrap();
            // Not a later one.
            if kept.0 == number {
                kept.1.clear();
            }
        }
    }
    /// Once only.
    pub fn take(&self) -> Result<PathBuf, String> {
        let mut files = std::mem::take(&mut self.0.lock().unwrap().1);
        match files.len() {
            1 => Ok(files.remove(0)),
            _ => Err("Drop one file: the JSON file from Google’s setup page.".into()),
        }
    }
}

/// What the page may ask for. Only macOS debug builds have these.
#[cfg(not(test))]
pub mod commands {
    use super::*;
    use crate::{
        contract::{Submit, Task},
        host::{
            mail::{Ended, Mailbox},
            Host,
        },
        ManagedHost,
    };
    use tauri::{AppHandle, Manager, State};

    type Shared<'a> = State<'a, Arc<Gmail>>;
    pub fn start(app: &tauri::App, host: &Host) -> Result<(), String> {
        let handle = app.handle().clone();
        let vault = Arc::new(Keychain::login(&app.config().identifier));
        let data = app.path().app_data_dir().map_err(|e| e.to_string())?;
        let unfinished = data.join("gmail-disconnect-unfinished");
        let gmail = Gmail::new(Google::real()?, vault, unfinished, move |page| {
            open(&handle, page)
        });
        let gmail = Arc::new(gmail.with_client(OAuthClient::of_this_build()?));
        app.manage(gmail.clone());
        app.manage(Dropped::default());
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
        crate::phones::allowed(app, "Send text from your mail to this server?", text)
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
    /// Lets the user choose Google's file, and reads the client from it. The
    /// page learns only whether one was chosen.
    #[tauri::command]
    pub async fn gmail_choose_client(app: AppHandle, gmail: Shared<'_>) -> Result<bool, String> {
        let chosen = tokio::task::spawn_blocking(move || {
            crate::dialogs::choose(&app, |dialog| {
                let dialog = dialog.add_filter("Google client", &["json"]);
                dialog.blocking_pick_file()
            })
        });
        let unavailable = |_| "Flare Desk can’t show your files right now.";
        gmail
            .set_client_from(chosen.await.map_err(unavailable)??)
            .await
    }
    /// The same with the file that was dropped on the window.
    #[tauri::command]
    pub async fn gmail_drop_client(
        gmail: Shared<'_>,
        dropped: State<'_, Dropped>,
    ) -> Result<bool, String> {
        let file = dropped.take()?;
        gmail.set_client_from(Some(file)).await
    }
    pub fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
        if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
            if let Some(dropped) = window.try_state::<Dropped>() {
                tauri::async_runtime::spawn(dropped.put(paths));
            }
        }
    }
    #[tauri::command]
    pub async fn gmail_open_setup(app: AppHandle) -> Result<(), String> {
        let opened = tokio::task::spawn_blocking(move || open(&app, SETUP_PAGE));
        opened
            .await
            .map_err(|_| "Your browser couldn’t be opened.")?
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
        gmail.cancel().await;
        Ok(())
    }
    #[tauri::command]
    pub async fn gmail_disconnect(
        gmail: Shared<'_>,
        host: State<'_, ManagedHost>,
    ) -> Result<Ended, String> {
        if let Ok(host) = host.get().cloned() {
            return host.disconnect_mail().await;
        }
        // The history can't be opened. The access is ended all the same.
        let Disconnected { revoked, deleted } = gmail.disconnect().await?;
        Ok(Ended {
            revoked,
            deleted,
            cleared: false,
            compacted: false,
        })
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
