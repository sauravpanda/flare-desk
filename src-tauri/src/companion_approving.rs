//! The phone's side of approving notes: setting up the key, asking the user,
//! and one decision that is sent once. The design is in docs/device-pairing.md.
use super::*;
use crate::{
    remote::{ApprovalKey, ApprovalKeyState, ApprovalKeyStatus, RemoteApprovalState, RemoteDeny},
    review::plain,
};
use serde::Deserialize;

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
    async fn key_status(&self, call: Call<'_>) -> Result<(ApprovalKeyStatus, Clock), Problem> {
        let greeting = self.greet().await?;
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
        let asked = self.client.key_status(Call::get(KEY)).await;
        let (status, clock) = self.learn(asked).await?;
        Ok((self.key_status(status).await?, clock))
    }
    /// Shows what the laptop said, deletes the keys that it has no use for, and
    /// returns the one that counts.
    async fn key_status(&self, status: ApprovalKeyStatus) -> Result<Option<KeyId>, Problem> {
        use ApprovalKeyState as Said;
        if status.state == Said::Unknown {
            return Err(Problem::UpdateNeeded(UpdateNeeded::Ours));
        }
        let (host, keys) = (self.host.clone(), self.client.keys.clone());
        let (id, device) = (self.client.host_id.clone(), self.client.device.clone());
        let host_key = hex(&self.client.host_key);
        let (shown, allowed) = blocking(move || {
            let names = pairing(&host.store.lock().unwrap(), &id, &device)?.approval_key_names;
            let (mut allowed, mut waiting) = (None, None);
            for name in &names {
                let public = match keys.public_key(&approval_key(name)?) {
                    Ok(public) => Some(hex(&public)),
                    // It went with the passcode.
                    Err(KeyError::Missing | KeyError::Damaged) => continue,
                    Err(error) => return Err(Problem::ApprovalKey(error)),
                };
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
                Some(name) == allowed.as_ref() || waiting.as_ref().is_some_and(|(w, _)| w == name)
            };
            if !names.iter().all(kept) {
                for name in names.iter().filter(|name| !kept(name)) {
                    keys.delete(&approval_key(name)?)
                        .map_err(Problem::ApprovalKey)?;
                }
                let mut store = host.store.lock().unwrap();
                let mut laptop = pairing(&store, &id, &device)?;
                laptop.approval_key_names.retain(kept);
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
    /// before the laptop hears of it.
    async fn new_approval_key(&self) -> Result<ApprovalKey, Problem> {
        let (host, keys) = (self.host.clone(), self.client.keys.clone());
        let (id, device) = (self.client.host_id.clone(), self.client.device.clone());
        let reason = format!(
            "Let this phone approve notes on {}",
            plain(&self.view.borrow().name)
        );
        blocking(move || {
            let name = crate::contract::id();
            let created = NewKey::create(keys.clone(), approval_key(&name)?);
            let (key, public) = created.map_err(of_approval)?;
            let sign = |text: &[u8]| keys.sign(&key.id, text, Consent::Ask(&reason));
            let offer = ApprovalKey::new(&id, &device, &public, sign);
            let offer = offer.map_err(Problem::ApprovalKey)?;
            let mut store = host.store.lock().unwrap();
            let mut laptop = pairing(&store, &id, &device)?;
            laptop.approval_key_names.push(name);
            store.save_laptop(&laptop).map_err(|_| Problem::Storage)?;
            key.keep.store(true, Ordering::SeqCst);
            Ok(offer)
        })
        .await?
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
        let problem = match answer.and_then(|task| same_task(task, &decided.task)) {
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
        let task = answer.and_then(|task| same_task(task, &decided.task));
        Ok(task.ok().map(|task| task.summary))
    }
    /// Repeats the decision, or asks the laptop whether the note still waits. If it does once the decision
    /// can't arrive any more, the user can decide again.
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
        let offer = link.new_approval_key().await?;
        let call = Call {
            method: Method::POST,
            target: KEY,
            body: serde_json::to_vec(&offer).map_err(|_| Problem::Storage)?,
        };
        let problem = match link.client.key_status(call).await {
            Ok((status, _)) => return link.key_status(status).await.map(|_| ()),
            Err(problem) => problem,
        };
        // It may have arrived. If not, this deletes the key.
        if link.ask_key_status().await.is_ok() && settled(&link.view.borrow()) {
            return Ok(());
        }
        link.learn(Err(problem)).await
    }
    /// Asks the user, and approves the copy of the note that was on the screen.
    /// `confirm` shows the question in a dialog of the system, and waits.
    pub async fn approve(
        &self,
        review: &str,
        confirm: impl FnOnce(&str) -> bool + Send + 'static,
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
        let operation = id();
        let (keys, copy) = (link.client.keys.clone(), shown.clone());
        let (host, device) = (link.client.host_id.clone(), link.client.device.clone());
        let named = operation.clone();
        let signed = blocking(move || {
            let time = || {
                let since = clock.at.elapsed().as_millis() as u64;
                clock.time.saturating_add(since)
            };
            copy.sign(confirm, time, &*keys, &key, &host, &device, &named)
        });
        let signed = signed.await??;
        // The laptop may have moved on while the user was asked.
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
