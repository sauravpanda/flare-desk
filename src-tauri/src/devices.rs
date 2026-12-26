//! What this device remembers about the ones it is paired with. A laptop keeps
//! its phones (`devices`), and a phone its laptops (`laptops`). The design is
//! in docs/device-pairing.md.
//!
//! Only public keys are here. Private keys are named, never held: the system's
//! key storage has them.
use crate::{
    keys::{KeyError, KeyId, KeyRole, KeyStore},
    remote::unhex,
    store::{err, Store},
};
use rusqlite::{params, OptionalExtension};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::sync::Mutex;

/// Phones that can be paired at once. Removed ones don't count.
pub const MAX_DEVICES: usize = 5;
pub const DEFAULT_PORT: u16 = 47615;
/// How often a phone's last-seen time is written, at most.
const TOUCH_MS: u64 = 60_000;

/// One thing a phone may do. Widened only on the laptop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Capability {
    /// List and watch tasks.
    View,
    /// Start a task. Which folders it may read is in `Device::folders`.
    Submit,
    /// Stop a task, or deny an approval.
    Cancel,
    /// Approve a new note.
    Approve,
}
impl Capability {
    /// What a phone gets when it is paired, unless the user adds more.
    pub const DEFAULT: [Self; 3] = [Self::View, Self::Submit, Self::Cancel];
}
/// A phone paired with this laptop. Removing it sets `revoked_at`; the record
/// stays, so what it did can still be explained.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: String,
    pub name: String,
    /// Uncompressed P-256 points in hex.
    pub public_key: String,
    #[serde(default)]
    pub approval_key: Option<String>,
    pub capabilities: Vec<Capability>,
    /// The shared folders that its tasks may read, by the grant's ID. A folder
    /// that is shared again has another one, so it has to be allowed again.
    #[serde(default)]
    pub folders: Vec<String>,
    /// The Tailscale login seen at pairing. A second reason to refuse a
    /// request, never a reason to accept one.
    pub login: String,
    pub paired_at: u64,
    #[serde(default)]
    pub last_seen: Option<u64>,
    #[serde(default)]
    pub revoked_at: Option<u64>,
}
impl Device {
    /// The one question the gateway asks. A removed phone may do nothing.
    pub fn may(&self, capability: Capability) -> bool {
        self.revoked_at.is_none() && self.capabilities.contains(&capability)
    }
}
/// A laptop this phone is paired with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Laptop {
    /// The laptop's own ID, and the key the phone pinned when pairing.
    pub id: String,
    pub public_key: String,
    pub name: String,
    pub address: String,
    /// This phone's ID there, and the name its keys have in key storage.
    pub device_id: String,
    pub key_name: String,
    /// A key that may already have replaced that one there. Set before the
    /// laptop is asked, and until it has said so.
    #[serde(default)]
    pub next_key_name: Option<String>,
    /// The keys for approving that the laptop may know: the one that counts,
    /// and one that waits for its user.
    #[serde(default)]
    pub approval_key_names: Vec<String>,
    /// The one of them whose offer has no answer. It may still arrive.
    #[serde(default)]
    pub approval_key_offer: Option<OfferedKey>,
    /// Sent, or about to be, with no answer yet.
    #[serde(default)]
    pub unanswered: Option<Operation>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferedKey {
    pub name: String,
    /// By the gateway's clock.
    pub at: u64,
}
/// A request kept until the laptop answers, so that it can be asked about after
/// a restart. It is never sent again without the user.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Operation {
    pub id: String,
    /// The endpoint and the exact body. For a decision about a note, only what
    /// it takes to ask about it: its signature is never stored.
    pub target: String,
    pub body: String,
    /// When it was last sent, by the laptop's gateway's clock and not this
    /// phone's: it shows when the request can't be accepted any more.
    pub created_at: u64,
}
/// Phone access on this laptop. Off until the user turns it on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Gateway {
    pub enabled: bool,
    pub port: u16,
    /// The address phones use, which the user copies from Tailscale.
    pub address: Option<String>,
    /// The public half of this laptop's key. Once it is set, a missing private
    /// key is an error to show, not a first run.
    pub public_key: Option<String>,
    /// That key's name in key storage. None for the first one.
    pub key_name: Option<String>,
    /// A time, in milliseconds, that the gateway's own clock hasn't reached in
    /// any run. The next run starts from it, so no old request is new again.
    pub reserved: u64,
}
impl Default for Gateway {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_PORT,
            address: None,
            public_key: None,
            key_name: None,
            reserved: 0,
        }
    }
}

/// The name is shown in a system dialog, so it is one short line, without the
/// invisible characters that reorder or break the text around them.
pub(crate) fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 64 && shows_as_it_is(name)
}
/// Whether text looks like what it is: one line, with nothing invisible in it
/// that reorders, breaks or hides something. The zero-width joiners are fine:
/// some scripts and emoji need them.
pub(crate) fn shows_as_it_is(text: &str) -> bool {
    !text.chars().any(unseen)
}
/// A character that shows nothing, or that changes how the text around it reads.
/// The one list for names, and for the phone's warning about a note.
pub(crate) fn unseen(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{ad}'
                | '\u{34f}'
                | '\u{61c}'
                | '\u{115f}'
                | '\u{1160}'
                | '\u{17b4}'
                | '\u{17b5}'
                | '\u{180e}'
        )
        || matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}')
        || matches!(
            c,
            '\u{3164}' | '\u{feff}' | '\u{ffa0}' | '\u{e0000}'..='\u{e007f}'
        )
}
pub(crate) fn valid_key(key: &str) -> bool {
    unhex(key).is_some_and(|bytes| bytes.len() == 65 && bytes[0] == 4)
}
const INVALID: &str = "This phone's details are not valid.";
fn validate(device: &Device) -> Result<(), String> {
    let keys = [Some(&device.public_key), device.approval_key.as_ref()];
    if device.id.is_empty()
        || !valid_name(&device.name)
        || !keys.into_iter().flatten().all(|key| valid_key(key))
        || device.approval_key.as_ref() == Some(&device.public_key)
    {
        return Err(INVALID.into());
    }
    Ok(())
}

impl Store {
    pub fn devices(&self) -> Result<Vec<Device>, String> {
        self.records("devices")
    }
    pub fn device_record(&self, id: &str) -> Result<Option<Device>, String> {
        self.record("devices", id)
    }
    /// Adds a phone the user has just confirmed.
    pub fn add_device(&mut self, device: &Device) -> Result<(), String> {
        validate(device)?;
        let known = self.devices()?;
        if device.revoked_at.is_some() || known.iter().any(|d| d.id == device.id) {
            return Err(INVALID.into());
        }
        if known.iter().filter(|d| d.revoked_at.is_none()).count() >= MAX_DEVICES {
            return Err(format!(
                "{MAX_DEVICES} phones are already paired. Remove one first."
            ));
        }
        no_shared_key(device, &known)?;
        self.put("devices", &device.id, device)?;
        self.changed();
        Ok(())
    }
    /// Changes a paired phone's name, capabilities or keys. Who it is, its
    /// Tailscale login, when it was paired or last seen and whether it is
    /// removed can't be changed here, and nothing about a removed phone can.
    pub fn change_device(
        &mut self,
        id: &str,
        change: impl FnOnce(&mut Device),
    ) -> Result<Device, String> {
        let before = self.live_device(id)?;
        let mut after = before.clone();
        change(&mut after);
        after.id = before.id;
        after.login = before.login;
        after.paired_at = before.paired_at;
        after.last_seen = before.last_seen;
        after.revoked_at = None;
        // A key lasts as long as the right it is for. So if the user takes the
        // right away and gives it again, the phone can register a new one.
        if !after.capabilities.contains(&Capability::Approve) {
            after.approval_key = None;
        }
        validate(&after)?;
        let others: Vec<_> = self.devices()?.into_iter().filter(|d| d.id != id).collect();
        no_shared_key(&after, &others)?;
        self.put("devices", id, &after)?;
        self.changed();
        Ok(after)
    }
    /// Removes a phone. Repeating it keeps the first time.
    pub fn revoke_device(&mut self, id: &str, now: u64) -> Result<(), String> {
        let mut device = self.device_record(id)?.ok_or(NOT_PAIRED)?;
        if device.revoked_at.is_none() {
            device.revoked_at = Some(now);
            self.put("devices", id, &device)?;
            self.changed();
        }
        Ok(())
    }
    /// Removes every phone, turns phone access off and records the laptop's new
    /// key, or none of it. For a laptop whose old key can't be trusted any more.
    pub fn reset_phone_access(
        &mut self,
        public_key: &str,
        key_name: &str,
        now: u64,
    ) -> Result<(), String> {
        let mut gateway = self.gateway()?;
        gateway.enabled = false;
        gateway.public_key = Some(public_key.into());
        gateway.key_name = Some(key_name.into());
        validate_gateway(&gateway)?;
        let devices = self.devices()?;
        let tx = self.db.transaction().map_err(err)?;
        for mut device in devices {
            if device.revoked_at.is_none() {
                device.revoked_at = Some(now);
                put(&tx, "devices", &device.id, &device)?;
            }
        }
        put_gateway(&tx, &gateway)?;
        tx.commit().map_err(err)?;
        self.changed();
        Ok(())
    }
    /// Notes that a phone made a valid request. It is written once a minute at
    /// most, and isn't a change anyone waits for.
    pub fn touch_device(&mut self, id: &str, now: u64) -> Result<(), String> {
        let mut device = self.live_device(id)?;
        if device.last_seen.is_none_or(|t| now.abs_diff(t) >= TOUCH_MS) {
            device.last_seen = Some(now);
            self.put("devices", id, &device)?;
        }
        Ok(())
    }
    fn live_device(&self, id: &str) -> Result<Device, String> {
        self.device_record(id)?
            .filter(|device| device.revoked_at.is_none())
            .ok_or(NOT_PAIRED.into())
    }

    pub fn laptops(&self) -> Result<Vec<Laptop>, String> {
        self.records("laptops")
    }
    pub fn laptop(&self, id: &str) -> Result<Option<Laptop>, String> {
        self.record("laptops", id)
    }
    pub fn save_laptop(&mut self, laptop: &Laptop) -> Result<(), String> {
        if laptop.id.is_empty() || !valid_name(&laptop.name) || !valid_key(&laptop.public_key) {
            return Err("This laptop's details are not valid.".into());
        }
        self.put("laptops", &laptop.id, laptop)?;
        self.changed();
        Ok(())
    }
    /// Forgets a laptop and any unanswered request to it.
    pub fn forget_laptop(&mut self, id: &str) -> Result<(), String> {
        self.db
            .execute("DELETE FROM laptops WHERE id=?1", [id])
            .map_err(err)?;
        self.changed();
        Ok(())
    }

    pub fn gateway(&self) -> Result<Gateway, String> {
        let raw: Option<String> = self
            .db
            .query_row("SELECT value FROM meta WHERE key='gateway'", [], |r| {
                r.get(0)
            })
            .optional()
            .map_err(err)?;
        raw.map_or(Ok(Gateway::default()), |raw| {
            serde_json::from_str(&raw).map_err(err)
        })
    }
    pub fn save_gateway(&mut self, gateway: &Gateway) -> Result<(), String> {
        validate_gateway(gateway)?;
        put_gateway(&self.db, gateway)?;
        self.changed();
        Ok(())
    }

    fn records<T: DeserializeOwned>(&self, table: &str) -> Result<Vec<T>, String> {
        let sql = format!("SELECT data FROM {table} ORDER BY rowid");
        let mut stmt = self.db.prepare(&sql).map_err(err)?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(err)?;
        rows.map(|row| serde_json::from_str(&row.map_err(err)?).map_err(err))
            .collect()
    }
    fn record<T: DeserializeOwned>(&self, table: &str, id: &str) -> Result<Option<T>, String> {
        let sql = format!("SELECT data FROM {table} WHERE id=?1");
        let raw: Option<String> = self
            .db
            .query_row(&sql, [id], |r| r.get(0))
            .optional()
            .map_err(err)?;
        raw.map(|raw| serde_json::from_str(&raw).map_err(err))
            .transpose()
    }
    fn put(&self, table: &str, id: &str, value: &impl Serialize) -> Result<(), String> {
        put(&self.db, table, id, value)
    }
}
/// Deletes this phone's keys that no record of a laptop names: a pairing or a
/// change of keys was cut short, or the app was deleted and installed again. To
/// be called before a pairing can begin, because a new key has no record yet.
pub fn delete_unused_keys(store: &Mutex<Store>, keys: &dyn KeyStore) -> Result<(), String> {
    // Without the records, any key could be in use.
    let laptops = store.lock().unwrap().laptops()?;
    let used = |key: &KeyId| {
        let name = Some(key.name());
        laptops.iter().any(|l| match key.role() {
            KeyRole::Approval => l.approval_key_names.iter().any(|n| n == key.name()),
            _ => name == Some(&l.key_name) || name == l.next_key_name.as_deref(),
        })
    };
    let mut found = keys.list(KeyRole::Device).map_err(|e| e.to_string())?;
    found.extend(keys.list(KeyRole::Approval).map_err(|e| e.to_string())?);
    let unused = found.iter().filter(|key| !used(key));
    // One that can't be deleted doesn't keep the others.
    let results: Vec<_> = unused.map(|key| keys.delete(key)).collect();
    let result: Result<(), KeyError> = results.into_iter().collect();
    result.map_err(|e| e.to_string())
}
const NOT_PAIRED: &str = "This phone is not paired with this laptop.";
fn put(
    db: &rusqlite::Connection,
    table: &str,
    id: &str,
    value: &impl Serialize,
) -> Result<(), String> {
    let sql = format!(
        "INSERT INTO {table} VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET data=excluded.data"
    );
    db.execute(
        &sql,
        params![id, serde_json::to_string(value).map_err(err)?],
    )
    .map_err(err)?;
    Ok(())
}
fn put_gateway(db: &rusqlite::Connection, gateway: &Gateway) -> Result<(), String> {
    db.execute(
        "INSERT INTO meta VALUES('gateway',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [serde_json::to_string(gateway).map_err(err)?],
    )
    .map_err(err)?;
    Ok(())
}
fn validate_gateway(gateway: &Gateway) -> Result<(), String> {
    if gateway.port < 1024 || gateway.public_key.as_deref().is_some_and(|k| !valid_key(k)) {
        return Err("These phone access settings are not valid.".into());
    }
    Ok(())
}
/// A key belongs to one phone and one purpose, for good. A removed phone's key
/// doesn't come back under another name.
fn no_shared_key(device: &Device, others: &[Device]) -> Result<(), String> {
    let keys = |d: &Device| [Some(d.public_key.clone()), d.approval_key.clone()];
    let ours = keys(device);
    let taken = others
        .iter()
        .flat_map(keys)
        .flatten()
        .any(|key| ours.contains(&Some(key)));
    if taken {
        return Err("Another phone already uses this key.".into());
    }
    Ok(())
}
#[cfg(test)]
#[path = "devices_tests.rs"]
mod tests;
