//! The phone's side of approving notes: setting up the key, asking the user,
//! and one decision that is sent once. The design is in docs/device-pairing.md.
use super::*;
use crate::{
    devices::OfferedKey,
    remote::{ApprovalKey, ApprovalKeyState, ApprovalKeyStatus, RemoteApprovalState, RemoteDeny},
    review::plain,
};
use serde::Deserialize;
use tokio::sync::oneshot;

const KEY: &str = "/v1/device/approval-key";

/// Whether this phone may approve notes, as the laptop last said.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Approving {
    Off,
    /// The laptop's user has to compare the digits. There are none when the
    /// laptop hasn't confirmed for some seconds that it still waits.
    Waiting {
        digits: Option<String>,
    },
    /// Another key waits there under this phone's name, so somebody else may
    /// have this phone's own key.
    Other,
    Refused,
    Allowed,
    /// The laptop allows a key that isn't here any more.
    KeyGone,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Decision {
    Approve,
    Deny,
}
/// What is stored of a decision while it has no answer. Never its signature: a
/// phone that was restarted only asks what became of the note.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Decided {
    pub task: String,
    approval: String,
    pub decision: Decision,
}
/// The exact request, while it can still count.
#[derive(Clone)]
pub(super) struct Deciding {
    operation: String,
    body: Vec<u8>,
    /// By the gateway's clock.
    until: u64,
}
pub(super) fn decided_in(operation: &Operation) -> Option<Decided> {
    operation.target.strip_prefix("/v1/approvals/")?;
    serde_json::from_str(&operation.body).ok()
}
pub(super) fn approval_key(name: &str) -> Result<KeyId, Problem> {
    KeyId::new(KeyRole::Approval, name).map_err(Problem::ApprovalKey)
}
/// The gateway's clock, as a greeting showed it.
struct Clock {
    time: u64,
    at: Instant,
}
/// The laptop's answer to a decision, if it says that this note was decided. The
/// answer isn't signed, so whoever has the laptop's address could still lie.
fn decided_task(task: RemoteTask, decided: &Decided) -> Result<RemoteTask, Problem> {
    let task = same_task(task, &decided.task)?;
    let note = task.approvals.iter().find(|a| a.id == decided.approval);
    if note.is_some_and(|a| a.state != RemoteApprovalState::Pending) {
        Ok(task)
    } else {
        Err(Problem::Unanswered)
    }
}
/// The same failure, of the other key.
fn of_approval(problem: Problem) -> Problem {
    match problem {
        Problem::Key(error) => Problem::ApprovalKey(error),
        other => other,
    }
}

impl View {
    pub(super) fn hide_digits(&mut self) {
        if let Some(Approving::Waiting { digits }) = &mut self.approving {
            *digits = None;
        }
    }
}
impl Client {
    /// The laptop's signed word on the approval key, and its time.
    async fn key_status(
        &self,
        greeting: Greeting,
        call: Call<'_>,
    ) -> Result<(ApprovalKeyStatus, Clock), Problem> {
        let clock = Clock {
            time: greeting.time,
            at: greeting.at,
        };
        let answered = self.exchange(greeting, call, Some(&self.key())).await?;
        if answered.response.status() != StatusCode::OK {
            let (code, _) = self.refusal(answered, MAX_SMALL).await?;
            return Err(Problem::Refused(code));
        }
        let body = timeout(self.limits.answer, read(answered.response, MAX_SMALL)).await;
        let status: ApprovalKeyStatus = json(body.map_err(|_| Problem::Unanswered)??)?;
        let nonce = answered.nonce.ok_or(Problem::Unanswered)?;
        status
            .verify(&self.host_id, &self.device, &nonce, &self.host_key)
            .map_err(|_| Problem::Unanswered)?;
        Ok((status, clock))
    }
}

impl Link {
    async fn ask_key_status(&self) -> Result<(Option<KeyId>, Clock), Problem> {
        let greeting = self.learn(self.client.greet().await).await?;
        let asked = self.client.key_status(greeting, Call::get(KEY)).await;
        let (status, clock) = self.learn(asked).await?;
        Ok((self.key_status(status, clock.time).await?, clock))
    }
    /// Shows what the laptop said, deletes the keys that it has no use for, and
    /// returns the one that counts. One whose offer may still arrive is kept. The
    /// user would otherwise be told that somebody else's key waits.
    async fn key_status(
        &self,
        status: ApprovalKeyStatus,
        now: u64,
    ) -> Result<Option<KeyId>, Problem> {
        use ApprovalKeyState as Said;
        if status.state == Said::Unknown {
            return Err(Problem::UpdateNeeded(UpdateNeeded::Ours));
        }
        let (host, keys) = (self.host.clone(), self.client.keys.clone());
        let (id, device) = (self.client.host_id.clone(), self.client.device.clone());
        let host_key = hex(&self.client.host_key);
        let valid = self.client.limits.valid.as_millis() as u64;
        let (shown, allowed) = blocking(move || {
            let laptop = pairing(&host.store.lock().unwrap(), &id, &device)?;
            let names = laptop.approval_key_names;
            let offered = laptop.approval_key_offer;
            let mut late = offered.clone();
            late = late.filter(|offer| now < offer.at.saturating_add(valid));
            let (mut allowed, mut waiting) = (None, None);
            for name in &names {
                let public = match keys.public_key(&approval_key(name)?) {
                    Ok(public) => Some(hex(&public)),
                    // It went with the passcode.
                    Err(KeyError::Missing | KeyError::Damaged) => None,
                    Err(error) => return Err(Problem::ApprovalKey(error)),
                };
                // It arrived, or it is gone.
                if public.is_none() || public == status.public_key || public == status.allowed_key {
                    late = late.filter(|offer| offer.name != *name);
                }
                if public.is_none() {
                    continue;
                }
                if public == status.allowed_key {
                    allowed = Some(name.clone());
                } else if status.state == Said::Waiting && public == status.public_key {
                    waiting = Some((name.clone(), public.unwrap_or_default()));
                }
            }
            let shown = match (&status.state, &waiting) {
                (Said::Waiting, Some((_, own))) => Approving::Waiting {
                    digits: Some(
                        status
                            .digits(&id, &device, own, &host_key)
                            .map_err(|_| Problem::Unanswered)?,
                    ),
                },
                (Said::Waiting, None) => Approving::Other,
                (Said::Refused, _) => Approving::Refused,
                _ if allowed.is_some() => Approving::Allowed,
                _ if status.allowed_key.is_some() => Approving::KeyGone,
                _ => Approving::Off,
            };
            let kept = |name: &String| {
                Some(name) == allowed.as_ref()
                    || waiting.as_ref().is_some_and(|(w, _)| w == name)
                    || late.as_ref().is_some_and(|offer| offer.name == *name)
            };
            if late != offered || !names.iter().all(kept) {
                for name in names.iter().filter(|name| !kept(name)) {
                    keys.delete(&approval_key(name)?)
                        .map_err(Problem::ApprovalKey)?;
                }
                let mut store = host.store.lock().unwrap();
                let mut laptop = pairing(&store, &id, &device)?;
                laptop.approval_key_names.retain(kept);
                laptop.approval_key_offer = late.clone();
                store.save_laptop(&laptop).map_err(|_| Problem::Storage)?;
            }
            let allowed = allowed.as_deref().map(approval_key).transpose()?;
            Ok((shown, allowed))
        })
        .await??;
        let view = self.view.clone();
        let limit = self.client.limits.digits;
        let next = matches!(shown, Approving::Waiting { .. }).then(|| {
            tokio::spawn(async move {
                tokio::time::sleep(limit).await;
                view.send_modify(View::hide_digits);
            })
        });
        let before = std::mem::replace(&mut *self.comparing.lock().unwrap(), next);
        if let Some(before) = before {
            before.abort();
        }
        self.heard(|view| view.approving = Some(shown));
        Ok(allowed)
    }
    /// The laptop drops a waiting approval key when the device key changes, and
    /// takes no other for some minutes.
    pub(super) async fn no_approval_waits(&self) -> Result<(), Problem> {
        if self.view.borrow().approving.is_none() {
            // A laptop that can't say has none that waits.
            let asked = self.ask_key_status().await.map(|_| ());
            self.live().or(asked)?;
        }
        match self.view.borrow().approving {
            Some(Approving::Waiting { .. }) => Err(Problem::ApprovalWaiting),
            _ => Ok(()),
        }
    }
    /// Makes a key and has the user prove that it works. Its name is saved
    /// before the laptop hears of it. While an earlier offer may still arrive, its
    /// key is offered again, so there is never a second one.
    async fn new_approval_key(&self) -> Result<(String, ApprovalKey), Problem> {
        let (host, keys) = (self.host.clone(), self.client.keys.clone());
        let (id, device) = (self.client.host_id.clone(), self.client.device.clone());
        let reason = format!(
            "Let this phone approve notes on {}",
            plain(&self.view.borrow().name)
        );
        blocking(move || {
            let offered = pairing(&host.store.lock().unwrap(), &id, &device)?.approval_key_offer;
            if let Some(OfferedKey { name, .. }) = offered {
                let key = approval_key(&name)?;
                let public = keys.public_key(&key).map_err(Problem::ApprovalKey)?;
                let sign = |text: &[u8]| keys.sign(&key, text, Consent::Ask(&reason));
                let offer = ApprovalKey::new(&id, &device, &public, sign);
                return Ok((name, offer.map_err(Problem::ApprovalKey)?));
            }
            let name = crate::contract::id();
            let created = NewKey::create(keys.clone(), approval_key(&name)?);
            let (key, public) = created.map_err(of_approval)?;
            let sign = |text: &[u8]| keys.sign(&key.id, text, Consent::Ask(&reason));
            let offer = ApprovalKey::new(&id, &device, &public, sign);
            let offer = offer.map_err(Problem::ApprovalKey)?;
            let mut store = host.store.lock().unwrap();
            let mut laptop = pairing(&store, &id, &device)?;
            laptop.approval_key_names.push(name.clone());
            store.save_laptop(&laptop).map_err(|_| Problem::Storage)?;
            key.keep.store(true, Ordering::SeqCst);
            Ok((name, offer))
        })
        .await?
    }
    /// Saves which key's offer may still arrive, and returns what was saved.
    async fn offering(&self, offer: Option<OfferedKey>) -> Result<Option<OfferedKey>, Problem> {
        let host = self.host.clone();
        let (id, device) = (self.client.host_id.clone(), self.client.device.clone());
        blocking(move || {
            let mut store = host.store.lock().unwrap();
            let mut laptop = pairing(&store, &id, &device)?;
            let before = std::mem::replace(&mut laptop.approval_key_offer, offer);
            store.save_laptop(&laptop).map_err(|_| Problem::Storage)?;
            Ok(before)
        })
        .await?
    }
    /// Asks in a dialog of the system. No answer in time is a no, and a later
    /// one is ignored. `operating` is held meanwhile, so there is one question at
    /// a time.
    async fn confirmed(&self, answer: oneshot::Receiver<bool>) -> Result<(), Problem> {
        match timeout(self.client.limits.question, answer).await {
            Ok(Ok(true)) => Ok(()),
            _ => Err(Problem::ApprovalKey(KeyError::Cancelled)),
        }
    }
    /// Sends a decision. Without an answer it is repeated exactly, for as long as
    /// it can count, which the laptop answers with what it did the first time.
    async fn decide(
        self: &Arc<Self>,
        decided: Decided,
        operation: String,
        body: Vec<u8>,
    ) -> Result<(), Problem> {
        let greeting = self.learn(self.client.greet().await).await?;
        let word = match decided.decision {
            Decision::Approve => "approve",
            Decision::Deny => "deny",
        };
        let target = format!("/v1/approvals/{}/{word}", decided.approval);
        let valid = self.client.limits.valid.as_millis() as u64;
        *self.deciding.lock().unwrap() = Some(Deciding {
            operation: operation.clone(),
            body: body.clone(),
            until: greeting.time.saturating_add(valid),
        });
        self.record(Some(Operation {
            id: operation,
            target: target.clone(),
            body: serde_json::to_string(&decided).map_err(|_| Problem::Storage)?,
            created_at: greeting.time,
        }))
        .await?;
        let call = Call {
            method: Method::POST,
            target: &target,
            body,
        };
        let answer = self.client.answer(greeting, call, true, MAX_TASK).await;
        let problem = match answer.and_then(|task| decided_task(task, &decided)) {
            Ok(task) => {
                self.record(None).await?;
                self.stopped(&task.summary);
                return Ok(());
            }
            Err(problem) => problem,
        };
        // Without a signature it didn't leave the phone.
        if problem.says_not_done() || matches!(problem, Problem::Key(_)) {
            self.record(None).await?;
            return Err(self.why_not(problem).await);
        }
        match self.check().await {
            Ok(Checked::Settled(_)) => return Ok(()),
            Ok(Checked::TooEarly(wait)) => self.ask_later(Some(wait)),
            Ok(_) => {}
            Err(_) => self.ask_later(Some(self.client.limits.repeat)),
        }
        Err(Problem::Unanswered)
    }
    /// Repeats a decision. Only its answer counts here: after a refusal, the
    /// first one may still have been carried out.
    async fn decide_again(
        &self,
        operation: &mut Operation,
        decided: &Decided,
        body: Vec<u8>,
        greeting: Greeting,
    ) -> Result<Option<RemoteSummary>, Problem> {
        if decided.decision == Decision::Deny {
            // Without a signature of its own, each one counts from when it was
            // sent. An approval only counts from when it was signed.
            operation.created_at = greeting.time;
            self.record(Some(operation.clone())).await?;
        }
        let call = Call {
            method: Method::POST,
            target: &operation.target,
            body,
        };
        let answer = self.client.answer(greeting, call, true, MAX_TASK).await;
        let task = answer.and_then(|task| decided_task(task, decided));
        Ok(task.ok().map(|task| task.summary))
    }
    /// Repeats the decision, or asks the laptop whether the note still waits. If
    /// it does once the decision can't arrive any more, the user can decide again.
    pub(super) async fn check_decision(
        &self,
        mut operation: Operation,
        decided: Decided,
    ) -> Result<Checked, Problem> {
        self.delivery(&operation, Delivery::Checking);
        let mut greeting = self.learn(self.client.greet().await).await?;
        let deciding = self.deciding.lock().unwrap().clone();
        let deciding = deciding.filter(|d| d.operation == operation.id && greeting.time < d.until);
        let repeats = deciding.is_some();
        if let Some(Deciding { body, .. }) = deciding {
            let answer = self.decide_again(&mut operation, &decided, body, greeting);
            if let Some(task) = answer.await? {
                self.record(None).await?;
                self.stopped(&task);
                return Ok(Checked::Settled(Some(task)));
            }
            self.delivery(&operation, Delivery::Checking);
            greeting = self.learn(self.client.greet().await).await?;
        }
        // The time comes first, as for the other requests.
        let left = self.left(&operation, greeting.time);
        let task = match self.learn(self.client.task(&decided.task).await).await {
            Ok(task) => {
                let pending = |a: &RemoteApproval| {
                    a.id == decided.approval && a.state == RemoteApprovalState::Pending
                };
                if task.approvals.iter().any(pending) {
                    return Ok(match left {
                        Some(wait) if repeats => {
                            Checked::TooEarly(wait.min(self.client.limits.repeat))
                        }
                        Some(wait) => Checked::TooEarly(wait),
                        None => {
                            self.delivery(&operation, Delivery::NotSent);
                            Checked::NotSent
                        }
                    });
                }
                Some(task.summary)
            }
            // The phone could show it while the note waited, so it went on.
            Err(Problem::TooLarge) => None,
            Err(Problem::Refused(ErrorCode::NotFound | ErrorCode::Deleted)) => None,
            Err(problem) => return Err(problem),
        };
        self.record(None).await?;
        if let Some(task) = &task {
            self.stopped(task);
        }
        Ok(Checked::Settled(task))
    }
}

impl Companion {
    /// Asks the laptop whether this phone may approve.
    pub async fn approving(&self) -> Result<(), Problem> {
        let _operating = self.link.operating.lock().await;
        self.link.live()?;
        self.link.key_before_sending().await?;
        self.link.ask_key_status().await.map(|_| ())
    }
    /// Offers a new key to the laptop, unless one already waits or counts. The
    /// view then has the digits for the user to compare.
    pub async fn set_up_approving(&self) -> Result<(), Problem> {
        let link = &self.link;
        let _operating = link.operating.lock().await;
        link.live()?;
        link.key_before_sending().await?;
        link.ask_key_status().await?;
        let settled = |view: &View| {
            use Approving::*;
            matches!(view.approving, Some(Waiting { .. } | Other | Allowed))
        };
        if settled(&link.view.borrow()) {
            return Ok(());
        }
        if link.client.key.lock().unwrap().other.is_some() {
            return Err(Problem::Renewing);
        }
        let (name, offer) = link.new_approval_key().await?;
        let call = Call {
            method: Method::POST,
            target: KEY,
            body: serde_json::to_vec(&offer).map_err(|_| Problem::Storage)?,
        };
        let greeting = link.learn(link.client.greet().await).await?;
        let at = greeting.time;
        let before = link.offering(Some(OfferedKey { name, at })).await?;
        let problem = match link.client.key_status(greeting, call).await {
            Ok((status, clock)) => {
                return link.key_status(status, clock.time).await.map(|_| ());
            }
            Err(problem) => problem,
        };
        if problem.says_not_done() || matches!(problem, Problem::Key(_)) {
            // This one never counts. An earlier one may still arrive.
            link.offering(before).await?;
        }
        // It may have arrived. If it can't any more, this deletes the key.
        if link.ask_key_status().await.is_ok() && settled(&link.view.borrow()) {
            return Ok(());
        }
        link.learn(Err(problem)).await
    }
    /// Asks the user, and approves the copy of the note that was on the screen.
    /// `confirm` shows the question in a dialog of the system.
    pub async fn approve(
        &self,
        review: &str,
        confirm: impl FnOnce(&str) -> oneshot::Receiver<bool>,
    ) -> Result<(), Problem> {
        let link = &self.link;
        let _operating = link.operating.lock().await;
        let shown = self.reviewed(review)?;
        if link.unanswered().await?.is_some() {
            return Err(Problem::Unsettled);
        }
        link.key_before_sending().await?;
        let (key, clock) = link.ask_key_status().await?;
        let Some(key) = key else {
            let gone = link.view.borrow().approving == Some(Approving::KeyGone);
            return Err(if gone {
                Problem::ApprovalKey(KeyError::Missing)
            } else {
                Problem::Refused(ErrorCode::Forbidden)
            });
        };
        link.confirmed(confirm(&shown.question)).await?;
        // The laptop may have moved on while the user was asked.
        self.reviewed(review)?;
        let operation = id();
        let (keys, copy) = (link.client.keys.clone(), shown.clone());
        let (host, device) = (link.client.host_id.clone(), link.client.device.clone());
        let named = operation.clone();
        let signed = blocking(move || {
            let since = clock.at.elapsed().as_millis() as u64;
            let time = clock.time.saturating_add(since);
            copy.sign(time, &*keys, &key, &host, &device, &named)
        });
        let signed = signed.await??;
        self.reviewed(review)?;
        let decided = Decided {
            task: shown.task.clone(),
            approval: shown.approval.id.clone(),
            decision: Decision::Approve,
        };
        let body = serde_json::to_vec(&signed).map_err(|_| Problem::Storage)?;
        link.decide(decided, operation, body).await
    }
    /// Refuses a note. `binding` is that of the one on the screen. This writes
    /// nothing, so nobody is asked.
    pub async fn deny(&self, approval: &str, binding: &str) -> Result<(), Problem> {
        let link = &self.link;
        let _operating = link.operating.lock().await;
        let task = {
            let view = link.view.borrow();
            let task = view.task.as_ref().filter(|_| view.live);
            let task = task.ok_or(Problem::Unreachable)?;
            let same = |a: &RemoteApproval| a.id == approval && a.binding == binding;
            if !task.approvals.iter().any(same) {
                return Err(Problem::Refused(ErrorCode::ApprovalChanged));
            }
            if !view.actions().deny.iter().any(|id| id == approval) {
                return Err(Problem::Refused(ErrorCode::Forbidden));
            }
            task.summary.id.clone()
        };
        if link.unanswered().await?.is_some() {
            return Err(Problem::Unsettled);
        }
        link.key_before_sending().await?;
        let deny = RemoteDeny {
            operation_id: id(),
            binding: binding.into(),
        };
        let body = serde_json::to_vec(&deny).map_err(|_| Problem::Storage)?;
        let decided = Decided {
            task,
            approval: approval.into(),
            decision: Decision::Deny,
        };
        link.decide(decided, deny.operation_id, body).await
    }
}
