//! Which shared folders a paired phone may ask about. The user allows one folder
//! for one phone, in the laptop's own dialog. Sharing a folder allows it for no
//! phone.
use crate::{
    contract::{Conversation, Grant, Message, Task, HOST_NOTE},
    devices::{shows_as_it_is, Capability, Device},
    remote::{folder_label, home, same_folder},
    store::Store,
};
use serde::Serialize;
use std::path::{Component, Path};

/// What the laptop asks the user about one folder and one phone.
#[derive(Clone, Debug)]
pub struct FolderQuestion {
    pub device: String,
    pub grant: String,
    pub name: String,
    pub login: String,
    pub folder: String,
    /// The whole path. It stays on the laptop.
    pub path: String,
}
/// A folder on the laptop's own page.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneFolder {
    pub id: String,
    /// The name that the phone shows.
    pub label: String,
    pub path: String,
}

/// Takes the place of an answer, so it stays in the conversation.
const FOLDER_TAKEN: &str =
    "This answer was stopped, because the phone that asked may not use the folder any more.";
/// In place of the line that names the file which the app opened.
const FILE_OPENED: &str = "Flare Desk read a file, because your message names it.";
fn last_question(c: &Conversation) -> usize {
    let asked = |m: &Message| m.role == "user" && !m.is_host_note();
    c.messages.iter().rposition(asked).unwrap_or(0)
}
/// Takes out all that the model has said since the last question, and which files
/// were read for it. What else the app itself said there stays, and so do the
/// files' contents, which no phone gets.
pub fn unsay(c: &mut Conversation) {
    let from = last_question(c);
    for m in &mut c.messages[from..] {
        m.sources.clear();
        if m.role != "assistant" {
            continue;
        }
        if m.name.as_deref() != Some(HOST_NOTE) {
            m.content.clear();
            m.cut_off = false;
        } else if m.tool_calls.is_some() {
            m.content = FILE_OPENED.into();
        }
    }
}
/// Ends the answer of a task that lost its folder: a line that says so takes the
/// place of everything that the model said for it.
pub fn stop_answer(task: &mut Task, c: &mut Conversation) {
    let from = last_question(c);
    unsay(c);
    let unfinished = |m: &Message| m.role == "assistant" && m.name.is_none();
    if !c.messages.last().is_some_and(unfinished) {
        c.messages.push(Message::new("assistant", String::new()));
    }
    let last = c.messages.last_mut().unwrap();
    last.content = FOLDER_TAKEN.into();
    last.interrupted = true;
    last.tool_calls = None;
    task.assistant_id = last.id.clone();
    let said = c.messages[from..].iter().filter(|m| m.role != "user");
    task.cleared = said.map(|m| m.id.clone()).collect();
}

const GONE: &str = "This folder isn’t shared any more.";
/// Why no phone may have this folder, if so.
fn refusal(grant: &Grant, home: Option<&Path>) -> Option<&'static str> {
    let root = Path::new(&grant.root);
    let hidden = |part: Component| part.as_os_str().as_encoded_bytes().starts_with(b".");
    // Without knowing the home folder, none can be told from it.
    let Some(home) = home else {
        return Some("Flare Desk can’t tell where your home folder is.");
    };
    // macOS has the home folder at a second path too, with folders around it that
    // aren't on the first. So folders are compared by what they are.
    let second = Path::new("/System/Volumes/Data").join(home.strip_prefix("/").unwrap_or(home));
    let mut around = home.ancestors().chain(second.ancestors());
    let library = home.join("Library");
    match () {
        _ if around.any(|folder| same_folder(root, folder)) => {
            Some("Your home folder, or one that contains it, can’t be used from a phone. Share a folder in it.")
        }
        _ if root.ancestors().any(|folder| same_folder(folder, &library)) => {
            Some("Your Library folder holds the data of your apps, so nothing in it can be used from a phone.")
        }
        _ if root.components().any(hidden) => Some("A hidden folder can’t be used from a phone."),
        // The dialog shows this path, so it has to look like what it is.
        _ if !shows_as_it_is(&grant.root) => {
            Some("This folder’s path has a line break or an invisible character in it.")
        }
        _ => None,
    }
}
impl Store {
    fn shared_now(&self) -> Result<Vec<Grant>, String> {
        let mut grants = self.grants()?;
        grants.retain(|grant| grant.device == self.device && grant.revoked_at.is_none());
        Ok(grants)
    }
    /// The folders that are shared on this laptop now and that a phone may have.
    fn folders_for_phones(&self) -> Result<Vec<Grant>, String> {
        let mut grants = self.shared_now()?;
        grants.retain(|grant| refusal(grant, home()).is_none());
        Ok(grants)
    }
    /// What the user allowed for this phone and hasn't taken away. It never looks
    /// at the disk: it is asked for every word that is stored.
    fn allowed(&self, device: &Device) -> Result<Vec<Grant>, String> {
        if !device.may(Capability::Submit) {
            return Ok(Vec::new());
        }
        let mut grants = self.shared_now()?;
        grants.retain(|grant| device.folders.contains(&grant.id));
        Ok(grants)
    }
    /// The folders that this phone may ask about now: for the list it gets, and
    /// for every message it sends.
    pub fn folders_of(&self, device: &Device) -> Result<Vec<Grant>, String> {
        let mut grants = self.allowed(device)?;
        grants.retain(|grant| refusal(grant, home()).is_none());
        Ok(grants)
    }
    fn shown(&self, folders: Vec<Grant>) -> Result<Vec<PhoneFolder>, String> {
        let all = self.grants()?;
        let shown = folders.into_iter().map(|grant| PhoneFolder {
            label: folder_label(&all, &grant),
            id: grant.id,
            path: grant.root,
        });
        Ok(shown.collect())
    }
    /// For the laptop's page: all that can be allowed, and what this phone has.
    pub fn shown_folders(&self) -> Result<Vec<PhoneFolder>, String> {
        self.shown(self.folders_for_phones()?)
    }
    pub fn shown_folders_of(&self, device: &Device) -> Result<Vec<PhoneFolder>, String> {
        self.shown(self.folders_of(device)?)
    }
    /// Whether a task that a phone started may no longer use its folder. True
    /// also for a task that was changed so that nobody knows whose it is.
    pub fn has_lost_folder(&self, task: &Task) -> Result<bool, String> {
        let Some(grant) = task.grant_id.as_ref().filter(|_| task.limited) else {
            return Ok(false);
        };
        let device = match &task.remote {
            Some(origin) => self.device_record(&origin.device)?,
            None => None,
        };
        let folders = device.map(|device| self.allowed(&device)).transpose()?;
        Ok(!folders.is_some_and(|folders| folders.iter().any(|g| g.id == *grant)))
    }
    pub(crate) fn folder_question(
        &self,
        device: &str,
        grant: &str,
    ) -> Result<FolderQuestion, String> {
        let device = self.device_record(device)?;
        let device = device.filter(|device| device.revoked_at.is_none());
        let device = device.ok_or("This phone is not paired any more.")?;
        let all = self.grants()?;
        let grant = all.iter().find(|known| {
            known.id == grant && known.device == self.device && known.revoked_at.is_none()
        });
        let grant = grant.ok_or(GONE)?;
        if let Some(refused) = refusal(grant, home()) {
            return Err(refused.into());
        }
        Ok(FolderQuestion {
            device: device.id,
            name: device.name,
            login: device.login,
            grant: grant.id.clone(),
            folder: folder_label(&all, grant),
            path: grant.root.clone(),
        })
    }
    pub(crate) fn allow_folder(&mut self, asked: &FolderQuestion) -> Result<(), String> {
        // It may have changed while the dialog was open.
        self.folder_question(&asked.device, &asked.grant)?;
        let live = self.folders_for_phones()?;
        self.change_device(&asked.device, |device| {
            device.folders.push(asked.grant.clone());
            // In the order they were shared, once each, without old ones.
            device.folders = live
                .into_iter()
                .map(|grant| grant.id)
                .filter(|id| device.folders.contains(id))
                .collect();
        })?;
        Ok(())
    }
}
#[cfg(test)]
#[path = "phone_folders_tests.rs"]
mod tests;
