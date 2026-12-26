//! One note that waits for the user's yes, as it is put on the phone's screen.
//! What is signed is this copy and never a newer answer, so a change on the
//! laptop can't slip in between reading and Face ID. The design is in
//! docs/device-pairing.md.
use crate::{
    companion::{Problem, View},
    contract::id,
    devices::unseen,
    keys::{Consent, KeyError, KeyId, KeyStore},
    remote::{ErrorCode, RemoteApproval, RemoteApprovalState, RemoteApprove},
};
use serde::Serialize;

/// Characters of a name in the system's question, which has room for little.
const NAME: usize = 60;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    /// Names this copy. The page approves it by this ID.
    pub id: String,
    pub task: String,
    pub laptop: String,
    pub folder: String,
    pub approval: RemoteApproval,
    /// What the system asks before Face ID or the passcode.
    pub question: String,
    /// The note or a name has characters that can't be seen, or that change the
    /// order of the text around them.
    pub hidden_characters: bool,
}
impl Review {
    /// The approval as `view` shows it now, if this phone may approve it.
    pub fn of(view: &View, approval: &str) -> Result<Self, Problem> {
        let not_offered = Problem::Refused(ErrorCode::Forbidden);
        let task = view.task.as_ref().ok_or(Problem::Unreachable)?;
        let shown = task.approvals.iter().find(|a| a.id == approval);
        let shown = shown.ok_or(not_offered)?;
        offered(view, shown)?;
        let folder = task.summary.folder.clone().ok_or(not_offered)?;
        let names = [&view.name, &folder, &shown.target];
        let names = names.into_iter().chain(&shown.read_files);
        Ok(Self {
            id: id(),
            task: task.summary.id.clone(),
            question: format!(
                "Create {} in {} on {}",
                plain(&shown.target),
                plain(&folder),
                plain(&view.name)
            ),
            hidden_characters: names.flat_map(|name| name.chars()).any(unseen)
                || shown.content.chars().any(unseen_in_text),
            laptop: view.name.clone(),
            folder,
            approval: shown.clone(),
        })
    }
    /// Whether the laptop still holds what is on the screen. It decides that
    /// itself; this keeps the user from being asked for nothing.
    pub fn still_waits(&self, view: &View) -> Result<(), Problem> {
        let changed = Problem::Refused(ErrorCode::ApprovalChanged);
        let task = view.task.as_ref().filter(|t| t.summary.id == self.task);
        let task = task.ok_or(Problem::Unreachable)?;
        let now = task.approvals.iter().find(|a| a.id == self.approval.id);
        let now = now.ok_or(changed)?;
        if now.state != RemoteApprovalState::Pending {
            return Err(Problem::Refused(ErrorCode::AlreadyDecided));
        }
        offered(view, now)?;
        if *now != self.approval || task.summary.folder.as_ref() != Some(&self.folder) {
            return Err(changed);
        }
        Ok(())
    }
    /// Has the user prove that they are there, and signs this copy. Waits for
    /// them, so it needs a blocking thread. The question comes first, in a dialog
    /// of the system: Face ID shows no text. `time` is the gateway's, taken after
    /// that, because the laptop accepts a signature only for a minute.
    pub fn sign(
        &self,
        time: u64,
        keys: &dyn KeyStore,
        key: &KeyId,
        host: &str,
        device: &str,
        operation: &str,
    ) -> Result<RemoteApprove, Problem> {
        let sign = |text: &[u8]| keys.sign(key, text, Consent::Ask(&self.question));
        RemoteApprove::sign::<KeyError>(
            host,
            device,
            operation,
            time,
            &self.folder,
            &self.approval,
            sign,
        )
        .map_err(Problem::ApprovalKey)
    }
}
fn offered(view: &View, approval: &RemoteApproval) -> Result<(), Problem> {
    if !view.live {
        return Err(Problem::Unreachable);
    }
    if !view.actions().approve.contains(&approval.id) {
        return Err(Problem::Refused(ErrorCode::Forbidden));
    }
    Ok(())
}

/// The same for a text, which has lines. Some languages need direction marks
/// there, and those can't turn a line around.
fn unseen_in_text(c: char) -> bool {
    unseen(c) && !matches!(c, '\n' | '\r' | '\t' | '\u{61c}' | '\u{200e}' | '\u{200f}')
}
/// A name as the system's question can show it: one line that can't be mistaken
/// for the rest of the question. A long one keeps its end, where a file's type is.
pub(crate) fn plain(name: &str) -> String {
    let show = |c| match c {
        // The marks around each name.
        '“' | '”' => '"',
        c if unseen(c) => '\u{fffd}',
        c => c,
    };
    let name: Vec<char> = name.chars().map(show).collect();
    if name.len() <= NAME {
        return format!("“{}”", String::from_iter(name));
    }
    let end = NAME / 3;
    let start = String::from_iter(&name[..NAME - end - 1]);
    format!("“{start}…{}”", String::from_iter(&name[name.len() - end..]))
}
#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
