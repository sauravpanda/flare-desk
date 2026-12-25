//! Curated on-device models: a pinned catalog, resumable verified downloads,
//! and the models installed in the app's data folder.
//!
//! Downloads run here rather than in the webview, so the page keeps its
//! loopback-only CSP. Every file comes from a pinned HTTPS URL on an allowed
//! host and must match the catalog's size and SHA-256 before it is moved into
//! place, so a half-written or tampered file never sits under its real name.
//! The approach (Range resume, Content-Range checks, restart on a full
//! response, verify then publish) follows flarellm's web model manager
//! (sauravpanda/flarellm#547), which is TypeScript and cannot be reused as is.
use crate::runtime::ModelFiles;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};
use tokio::io::AsyncWriteExt;

/// The catalog ships inside the app; adding a model is a data change.
const CATALOG_JSON: &str = include_str!("../models.json");

/// Hosts a catalog URL (or a redirect from it) may point at. Hugging Face
/// answers `resolve/` URLs with a redirect to its CDN under `hf.co`.
const ALLOWED_HOSTS: [&str; 1] = ["huggingface.co"];
const ALLOWED_HOST_SUFFIXES: [&str; 2] = [".huggingface.co", ".hf.co"];

/// What the on-device engine can load today (flare-native's allow-list).
/// Widen these together with flarellm, never ahead of it.
const ENGINE_ARCHITECTURES: [&str; 1] = ["qwen3"];
/// Q4_K_M files mix Q4_K and Q6_K tensors; Q4_0 files keep a few Q4_1 ones
/// (both run since sauravpanda/flarellm#568).
const ENGINE_QUANTIZATIONS: [&str; 4] = ["Q8_0", "Q4_K_M", "Q4_0", "F32"];
/// Dense Qwen3 up to 1.7B (hidden 2048, 28 layers).
const ENGINE_MAX_PARAMETERS: u64 = 2_000_000_000;

/// Free space to leave on the device beyond the download itself.
pub const STORAGE_HEADROOM: u64 = 200 * 1024 * 1024;
/// Partial downloads live here, named by their expected SHA-256.
const PARTIAL_DIR: &str = ".downloads";
/// Lists the files of an installed model that failed their checksum, so the
/// model stays out of use after a restart. Lives in the model's folder.
const DAMAGED_FILE: &str = ".damaged.json";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CatalogFile {
    /// File name inside the model's folder.
    pub file: String,
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EngineRequirements {
    pub architecture: String,
    pub parameters: u64,
    pub quantization: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CatalogModel {
    pub id: String,
    pub name: String,
    /// One word that sets the choices apart, such as "Fast" or "Better".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub summary: String,
    /// What the choice costs or gains next to the others, in one sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tradeoff: Option<String>,
    pub good_for: Vec<String>,
    #[serde(default)]
    pub recommended: bool,
    pub engine: EngineRequirements,
    pub model: CatalogFile,
    pub tokenizer: CatalogFile,
}
impl CatalogModel {
    pub fn bytes(&self) -> u64 {
        self.model.bytes + self.tokenizer.bytes
    }
    /// Small file first, so a bad connection fails fast.
    fn files(&self) -> [&CatalogFile; 2] {
        [&self.tokenizer, &self.model]
    }
}

/// The shipped catalog, parsed and validated once.
pub fn catalog() -> &'static [CatalogModel] {
    static CATALOG: OnceLock<Vec<CatalogModel>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let models: Vec<CatalogModel> =
            serde_json::from_str(CATALOG_JSON).expect("models.json is valid JSON");
        validate(&models).expect("models.json passes validation");
        models
    })
}

pub fn allowed_url(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.host_str().is_some_and(|host| {
            ALLOWED_HOSTS.contains(&host) || ALLOWED_HOST_SUFFIXES.iter().any(|s| host.ends_with(s))
        })
}

fn safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Rejects entries the app could not download safely or the engine would
/// refuse to load.
pub fn validate(models: &[CatalogModel]) -> Result<(), String> {
    if models.is_empty() {
        return Err("the catalog is empty".into());
    }
    let mut ids = std::collections::HashSet::new();
    for m in models {
        let id_ok = !m.id.is_empty()
            && m.id.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_')
            })
            && !m.id.starts_with('.');
        if !id_ok {
            return Err(format!(
                "{:?}: ids use lowercase letters, digits, '.', '-' and '_'",
                m.id
            ));
        }
        if !ids.insert(&m.id) {
            return Err(format!("{}: duplicate id", m.id));
        }
        if m.name.trim().is_empty() || m.summary.trim().is_empty() {
            return Err(format!("{}: name and summary are required", m.id));
        }
        if m.label
            .as_deref()
            .is_some_and(|l| l.trim().is_empty() || l.len() > 16)
            || m.tradeoff.as_deref().is_some_and(|t| t.trim().is_empty())
        {
            return Err(format!(
                "{}: a label is one short word and a tradeoff is not empty",
                m.id
            ));
        }
        let e = &m.engine;
        if !ENGINE_ARCHITECTURES.contains(&e.architecture.as_str())
            || !ENGINE_QUANTIZATIONS.contains(&e.quantization.as_str())
            || e.parameters == 0
            || e.parameters > ENGINE_MAX_PARAMETERS
        {
            return Err(format!(
                "{}: the on-device engine cannot run this model",
                m.id
            ));
        }
        for f in m.files() {
            let url = reqwest::Url::parse(&f.url).map_err(|_| format!("{}: invalid URL", m.id))?;
            if !allowed_url(&url) || url.query().is_some() || url.fragment().is_some() {
                return Err(format!(
                    "{}: {} is not a pinned HTTPS URL on an allowed host",
                    m.id, f.url
                ));
            }
            // Hugging Face URLs must name a commit, not a branch that can move.
            if url.host_str() == Some("huggingface.co") {
                let pinned = url
                    .path_segments()
                    .and_then(|mut s| s.position(|p| p == "resolve").and_then(|_| s.next()))
                    .is_some_and(|rev| {
                        rev.len() == 40 && rev.chars().all(|c| c.is_ascii_hexdigit())
                    });
                if !pinned {
                    return Err(format!("{}: {} must resolve a commit SHA", m.id, f.url));
                }
            }
            if f.bytes == 0 {
                return Err(format!("{}: {} has no size", m.id, f.file));
            }
            if f.sha256.len() != 64
                || !f
                    .sha256
                    .chars()
                    .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
            {
                return Err(format!("{}: {} needs a lowercase SHA-256", m.id, f.file));
            }
            if !safe_file_name(&f.file) {
                return Err(format!("{}: {:?} is not a plain file name", m.id, f.file));
            }
        }
        if m.model.file == m.tokenizer.file {
            return Err(format!("{}: model and tokenizer share a file name", m.id));
        }
        if !m.model.file.ends_with(".gguf") || m.tokenizer.file != "tokenizer.json" {
            return Err(format!(
                "{}: expected a .gguf model and a tokenizer.json",
                m.id
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DownloadState {
    Downloading,
    Verifying,
    Paused,
    Installed,
    Failed,
    Cancelled,
    /// Hashing an installed model; `received` counts the bytes checked.
    Checking,
    /// A check found files that don't match the catalog.
    Damaged,
}

/// Sent to the UI as the `model-download` event, and returned by `list`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub id: String,
    pub state: DownloadState,
    pub received: u64,
    pub total: u64,
    pub bytes_per_sec: f64,
    /// Why it stopped (failed, or paused by the system) or what a check found,
    /// in the user's words.
    pub message: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledPaths {
    pub model: String,
    pub tokenizer: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Damage {
    pub message: String,
    /// Where the model is, so the UI can tell whether it was in use.
    pub paths: InstalledPaths,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelEntry {
    #[serde(flatten)]
    pub catalog: CatalogModel,
    /// Present once both files are verified and in place, until a check finds
    /// one of them damaged.
    pub installed: Option<InstalledPaths>,
    pub damaged: Option<Damage>,
    pub download: Option<Progress>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsView {
    pub models: Vec<ModelEntry>,
    /// Free space where models are stored, when the OS reports it.
    pub free_bytes: Option<u64>,
}

const RUN: u8 = 0;
const PAUSE: u8 = 1;
const CANCEL: u8 = 2;
/// Paused because the app left the foreground; resumes when it returns.
const SUSPEND: u8 = 3;

#[derive(Clone, Copy, Debug)]
pub struct RetryPolicy {
    /// Consecutive failures without progress before giving up.
    pub attempts: u32,
    pub base: Duration,
}
impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            attempts: 5,
            base: Duration::from_secs(1),
        }
    }
}

enum Stop {
    Paused(u8),
    Failed(String),
}

type Emit = Arc<dyn Fn(&Progress) + Send + Sync>;
type FreeSpace = fn(&Path) -> std::io::Result<u64>;

/// Owns the models folder: what is installed, partial files, and running jobs.
pub struct Downloads {
    root: PathBuf,
    catalog: Vec<CatalogModel>,
    client: reqwest::Client,
    retry: RetryPolicy,
    free_space: FreeSpace,
    emit: Emit,
    jobs: Mutex<HashMap<String, Arc<AtomicU8>>>,
    /// Running checks and their stop flags. Lock `jobs` first when taking both:
    /// a model is downloaded, deleted or checked, never two at once.
    checks: Mutex<HashMap<String, Arc<AtomicBool>>>,
    /// Files that failed their checksum, by model. Also saved in
    /// `DAMAGED_FILE`; this copy still counts if that can't be written.
    damaged: Mutex<HashMap<String, Vec<String>>>,
    /// Models that passed a full check this run, so an engine that cannot load
    /// intact files does not hash them again for every message.
    intact: Mutex<HashSet<String>>,
    /// Last state of each download this run (finished ones included).
    status: Mutex<HashMap<String, Progress>>,
    #[cfg_attr(desktop, allow(dead_code))]
    suspended: Mutex<Vec<String>>,
    /// Runs just before partial files are deleted, so tests can force the order.
    #[cfg(test)]
    before_discard: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

/// HTTPS only, and redirects only to allowed hosts.
pub fn pinned_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                attempt.error("too many redirects")
            } else if allowed_url(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("redirect to a host outside the catalog")
            }
        }))
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| "Downloads are unavailable on this device.".to_string())
}

pub fn format_size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1e9)
    } else {
        format!("{} MB", (bytes as f64 / 1e6).round() as u64)
    }
}

impl Downloads {
    pub fn new(
        root: PathBuf,
        catalog: Vec<CatalogModel>,
        client: reqwest::Client,
        emit: Emit,
    ) -> Self {
        Self {
            root,
            catalog,
            client,
            retry: RetryPolicy::default(),
            free_space: |path| fs2::available_space(path),
            emit,
            jobs: Mutex::new(HashMap::new()),
            checks: Mutex::new(HashMap::new()),
            damaged: Mutex::new(HashMap::new()),
            intact: Mutex::new(HashSet::new()),
            status: Mutex::new(HashMap::new()),
            suspended: Mutex::new(Vec::new()),
            #[cfg(test)]
            before_discard: Mutex::new(None),
        }
    }
    #[cfg(test)]
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }
    #[cfg(test)]
    pub fn with_free_space(mut self, free_space: FreeSpace) -> Self {
        self.free_space = free_space;
        self
    }

    fn model(&self, id: &str) -> Result<&CatalogModel, String> {
        self.catalog
            .iter()
            .find(|m| m.id == id)
            .ok_or_else(|| "That model is not in Flare's catalog.".to_string())
    }
    pub fn model_dir(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }
    fn partial(&self, model: &CatalogModel, file: &CatalogFile) -> PathBuf {
        // Models share a tokenizer. Each fetches its own copy, so that one
        // finishing or being cancelled never takes it from another.
        let name = if file.sha256 == model.tokenizer.sha256 {
            format!("{}-{}.part", model.id, file.sha256)
        } else {
            format!("{}.part", file.sha256)
        };
        self.root.join(PARTIAL_DIR).join(name)
    }
    fn final_path(&self, model: &CatalogModel, file: &CatalogFile) -> PathBuf {
        self.model_dir(&model.id).join(&file.file)
    }
    fn file_len(path: &Path) -> u64 {
        std::fs::metadata(path).map_or(0, |m| m.len())
    }
    fn file_done(&self, model: &CatalogModel, file: &CatalogFile) -> bool {
        Self::file_len(&self.final_path(model, file)) == file.bytes
    }
    /// Bytes already on disk for this model, installed or partial.
    fn have(&self, model: &CatalogModel) -> u64 {
        model
            .files()
            .iter()
            .map(|f| {
                if self.file_done(model, f) {
                    f.bytes
                } else {
                    Self::file_len(&self.partial(model, f)).min(f.bytes)
                }
            })
            .sum()
    }
    fn paths(&self, model: &CatalogModel) -> InstalledPaths {
        let path = |file| self.final_path(model, file).to_string_lossy().into_owned();
        InstalledPaths {
            model: path(&model.model),
            tokenizer: path(&model.tokenizer),
        }
    }
    pub fn installed(&self, id: &str) -> Option<InstalledPaths> {
        let model = self.model(id).ok()?;
        (model.files().iter().all(|f| self.file_done(model, f))
            && self.damaged_files(model).is_empty())
        .then(|| self.paths(model))
    }

    /// Installed files known to be bad: the wrong size now, or a checksum that
    /// failed earlier. Cheap, so it runs before every load.
    fn damaged_files<'a>(&self, model: &'a CatalogModel) -> Vec<&'a CatalogFile> {
        let mut failed = self
            .damaged
            .lock()
            .unwrap()
            .get(&model.id)
            .cloned()
            .unwrap_or_default();
        if let Ok(saved) = std::fs::read(self.model_dir(&model.id).join(DAMAGED_FILE)) {
            failed.extend(serde_json::from_slice::<Vec<String>>(&saved).unwrap_or_default());
        }
        model
            .files()
            .into_iter()
            .filter(|f| {
                failed.contains(&f.file)
                    || std::fs::metadata(self.final_path(model, f))
                        .is_ok_and(|m| m.len() != f.bytes)
            })
            .collect()
    }
    fn record_damage(&self, model: &CatalogModel, files: Vec<String>) {
        let marker = self.model_dir(&model.id).join(DAMAGED_FILE);
        let mut damaged = self.damaged.lock().unwrap();
        if files.is_empty() {
            damaged.remove(&model.id);
            let _ = std::fs::remove_file(marker);
        } else {
            if let Ok(json) = serde_json::to_vec(&files) {
                let _ = std::fs::write(marker, json);
            }
            damaged.insert(model.id.clone(), files);
        }
    }
    fn damage_message(model: &CatalogModel, files: &[&CatalogFile]) -> String {
        let names: Vec<_> = files.iter().map(|f| f.file.as_str()).collect();
        format!(
            "{} is damaged, so Flare won't use it: {} {} the original.",
            model.name,
            names.join(" and "),
            if names.len() == 1 {
                "doesn't match"
            } else {
                "don't match"
            },
        )
    }

    /// Starts a full checksum of an installed model in the background. Progress
    /// and the result arrive through `emit`.
    pub fn check(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let model = self.model(id)?.clone();
        let stop = self.begin_check(&model)?;
        let this = self.clone();
        tauri::async_runtime::spawn_blocking(move || this.run_check(&model, &stop));
        Ok(())
    }
    fn begin_check(&self, model: &CatalogModel) -> Result<Arc<AtomicBool>, String> {
        let jobs = self.jobs.lock().unwrap();
        if jobs.contains_key(&model.id) {
            return Err("Wait for the download to finish, then verify the model.".into());
        }
        let present = |f: &&CatalogFile| self.final_path(model, f).is_file();
        if !model.files().iter().all(present) {
            return Err(format!("{} isn't fully downloaded.", model.name));
        }
        let mut checks = self.checks.lock().unwrap();
        if checks.contains_key(&model.id) {
            return Err(format!("Flare is already checking {}.", model.name));
        }
        let stop = Arc::new(AtomicBool::new(false));
        checks.insert(model.id.clone(), stop.clone());
        Ok(stop)
    }
    /// Hashes every file and records the outcome. A stopped or unfinished check
    /// proves nothing, so it leaves the model as it was.
    fn run_check(&self, model: &CatalogModel, stop: &AtomicBool) -> DownloadState {
        self.status.lock().unwrap().remove(&model.id);
        let total = model.bytes();
        let progress = |state, received, message| Progress {
            id: model.id.clone(),
            state,
            received,
            total,
            bytes_per_sec: 0.0,
            message,
        };
        let mut checked = 0;
        let mut shown: Option<Instant> = None;
        let mut bad = Vec::new();
        let mut unreadable = None;
        for file in model.files() {
            let digest = hash_file(&self.final_path(model, file), |bytes| {
                checked += bytes;
                if shown.is_none_or(|at| at.elapsed() >= Duration::from_millis(250)) {
                    shown = Some(Instant::now());
                    self.publish(progress(DownloadState::Checking, checked.min(total), None));
                }
                !stop.load(Ordering::SeqCst)
            });
            match digest {
                Ok(Some(digest)) if digest == file.sha256 => {}
                Ok(Some(_)) => bad.push(file.file.clone()),
                Ok(None) => break,
                Err(_) => unreadable = Some(file.file.clone()),
            }
        }
        let end = if stop.load(Ordering::SeqCst) {
            progress(DownloadState::Cancelled, 0, None)
        } else if !bad.is_empty() {
            self.record_damage(model, bad);
            let files = self.damaged_files(model);
            let message = Self::damage_message(model, &files);
            progress(DownloadState::Damaged, 0, Some(message))
        } else if let Some(file) = unreadable {
            let message = format!("Flare couldn't read {file}, so the check didn't finish.");
            progress(DownloadState::Failed, 0, Some(message))
        } else {
            self.record_damage(model, Vec::new());
            self.intact.lock().unwrap().insert(model.id.clone());
            let message = "Verified: the files match the original.".to_string();
            progress(DownloadState::Installed, total, Some(message))
        };
        let state = end.state;
        // Release the model before announcing the result, so the UI can act on it.
        self.checks.lock().unwrap().remove(&model.id);
        self.publish(end);
        state
    }
    pub fn stop_check(&self, id: &str) {
        if let Some(stop) = self.checks.lock().unwrap().get(id) {
            stop.store(true, Ordering::SeqCst);
        }
    }
    fn not_checking(&self, id: &str) -> Result<(), String> {
        if self.checks.lock().unwrap().contains_key(id) {
            return Err("Flare is checking this model. Stop the check first.".into());
        }
        Ok(())
    }

    /// Replaces a damaged model after an explicit tap: deletes only the bad
    /// files, then downloads them like any other.
    pub fn repair(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let model = self.model(id)?.clone();
        {
            let jobs = self.jobs.lock().unwrap();
            if jobs.contains_key(id) {
                return Ok(());
            }
            self.not_checking(id)?;
            let bad = self.damaged_files(&model);
            if bad.is_empty() {
                return Err(format!("{} isn't damaged.", model.name));
            }
            self.unlink_dir(&model)
                .and_then(|()| {
                    bad.iter()
                        .try_for_each(|file| remove_if_there(&self.final_path(&model, file)))
                })
                .map_err(|_| "Flare couldn't replace the damaged file.")?;
            self.record_damage(&model, Vec::new());
            self.intact.lock().unwrap().remove(id);
        }
        self.start(id).inspect_err(|message| {
            // The damaged file is gone; say why nothing is replacing it yet.
            let message = Some(message.clone());
            self.publish(self.progress(&model, DownloadState::Failed, 0.0, message));
        })
    }

    /// The catalog model and file at `path`; `None` for a file the user chose.
    fn owner(&self, path: &Path) -> Option<(&CatalogModel, &CatalogFile)> {
        self.catalog.iter().find_map(|m| {
            m.files()
                .into_iter()
                .find(|f| self.final_path(m, f) == path)
                .map(|f| (m, f))
        })
    }

    pub fn list(&self) -> ModelsView {
        let status = self.status.lock().unwrap();
        let models = self
            .catalog
            .iter()
            .map(|m| {
                let installed = self.installed(&m.id);
                let bad = self.damaged_files(m);
                let damaged = (!bad.is_empty()).then(|| Damage {
                    message: Self::damage_message(m, &bad),
                    paths: self.paths(m),
                });
                let download = match (status.get(&m.id), &installed) {
                    (Some(p), _)
                        if p.state != DownloadState::Installed || p.message.is_some() =>
                    {
                        Some(p.clone())
                    }
                    // Not a stopped download: the entry says what is wrong.
                    (_, None) if damaged.is_some() => None,
                    (_, Some(_)) => None,
                    // A download from an earlier run (the app was closed or
                    // killed) can pick up where it stopped.
                    (_, None) => {
                        let have = self.have(m);
                        (have > 0).then(|| Progress {
                            id: m.id.clone(),
                            state: DownloadState::Paused,
                            received: have,
                            total: m.bytes(),
                            bytes_per_sec: 0.0,
                            message: Some("The download stopped when Flare closed. Resume to pick up where it left off.".into()),
                        })
                    }
                };
                ModelEntry {
                    catalog: m.clone(),
                    installed,
                    damaged,
                    download,
                }
            })
            .collect();
        let _ = std::fs::create_dir_all(&self.root);
        ModelsView {
            models,
            free_bytes: (self.free_space)(&self.root).ok(),
        }
    }

    /// Refuses before any byte is fetched when the device is short on space.
    pub fn check_space(&self, model: &CatalogModel) -> Result<(), String> {
        std::fs::create_dir_all(&self.root).map_err(|_| "Flare can't create its models folder.")?;
        let needed = model.bytes().saturating_sub(self.have(model));
        let free = (self.free_space)(&self.root)
            .map_err(|_| "Flare can't check this device's free storage.")?;
        if free < needed + STORAGE_HEADROOM {
            return Err(format!(
                "{} needs {} of free storage and this device has {}. Free up some space, then try again.",
                model.name,
                format_size(needed + STORAGE_HEADROOM),
                format_size(free),
            ));
        }
        Ok(())
    }

    fn publish(&self, progress: Progress) {
        (self.emit)(&progress);
        self.status
            .lock()
            .unwrap()
            .insert(progress.id.clone(), progress);
    }
    fn progress(
        &self,
        model: &CatalogModel,
        state: DownloadState,
        speed: f64,
        message: Option<String>,
    ) -> Progress {
        Progress {
            id: model.id.clone(),
            state,
            received: self.have(model),
            total: model.bytes(),
            bytes_per_sec: speed,
            message,
        }
    }

    /// Starts (or resumes) a download in the background. Returns once the
    /// space check passed; progress arrives through `emit`.
    pub fn start(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let model = self.model(id)?.clone();
        let control = {
            let mut jobs = self.jobs.lock().unwrap();
            if jobs.contains_key(id) {
                return Ok(());
            }
            self.not_checking(id)?;
            let bad = self.damaged_files(&model);
            if !bad.is_empty() {
                // Replacing files takes its own tap; see `repair`.
                return Err(Self::damage_message(&model, &bad));
            }
            if self.installed(id).is_some() {
                drop(jobs);
                self.publish(self.progress(&model, DownloadState::Installed, 0.0, None));
                return Ok(());
            }
            self.check_space(&model)?;
            let control = Arc::new(AtomicU8::new(RUN));
            jobs.insert(id.to_string(), control.clone());
            control
        };
        self.publish(self.progress(&model, DownloadState::Downloading, 0.0, None));
        let this = self.clone();
        tauri::async_runtime::spawn(async move { this.run(model, control).await });
        Ok(())
    }

    /// Runs one job to its end and records the outcome.
    pub async fn run(&self, model: CatalogModel, control: Arc<AtomicU8>) -> DownloadState {
        let result = self.download(&model, &control).await;
        self.finish(&model, &control, result)
    }
    /// Installs, keeps or deletes what `download` fetched, and says which.
    fn finish(
        &self,
        model: &CatalogModel,
        control: &AtomicU8,
        result: Result<(), Stop>,
    ) -> DownloadState {
        // Held until the cleanup and the final state are done: once the job is
        // gone, a new download may start on the same partial files.
        let mut jobs = self.jobs.lock().unwrap();
        jobs.remove(&model.id);
        // A cancel wins however far the download got, and nothing can cancel it
        // after this point.
        let cancelled = control.load(Ordering::SeqCst) == CANCEL;
        let result = match result {
            Ok(()) if !cancelled => self.install(model),
            other => other,
        };
        let (state, message) = match result {
            _ if cancelled => {
                self.discard_partials(model);
                (DownloadState::Cancelled, None)
            }
            Ok(()) => (DownloadState::Installed, None),
            Err(Stop::Paused(SUSPEND)) => (
                DownloadState::Paused,
                Some(
                    "Paused while Flare was in the background. It resumes when you come back."
                        .into(),
                ),
            ),
            Err(Stop::Paused(_)) => (DownloadState::Paused, None),
            Err(Stop::Failed(message)) => (DownloadState::Failed, Some(message)),
        };
        self.publish(self.progress(model, state, 0.0, message));
        state
    }

    /// Fetches and verifies every missing file, leaving each as a partial file
    /// for `install`.
    async fn download(&self, model: &CatalogModel, control: &Arc<AtomicU8>) -> Result<(), Stop> {
        let partials = self.root.join(PARTIAL_DIR);
        std::fs::create_dir_all(&partials)
            .map_err(|_| Stop::Failed("Flare can't create its models folder.".into()))?;
        exclude_from_backup(&partials);
        let mut meter = Meter::new();
        for file in model.files() {
            if self.file_done(model, file) {
                continue;
            }
            let part = self.partial(model, file);
            self.fetch(model, file, &part, control, &mut meter).await?;
            self.publish(self.progress(model, DownloadState::Verifying, 0.0, None));
            let (path, signal) = (part.clone(), control.clone());
            let digest = tokio::task::spawn_blocking(move || {
                hash_file(&path, |_| signal.load(Ordering::SeqCst) == RUN)
            })
            .await
            .map_err(|_| Stop::Failed("Checking the download failed.".into()))?
            .map_err(|_| Stop::Failed("Flare can't read the downloaded file.".into()))?;
            let Some(digest) = digest else {
                return Err(Stop::Paused(control.load(Ordering::SeqCst)));
            };
            if digest != file.sha256 {
                let _ = std::fs::remove_file(&part);
                return Err(Stop::Failed(format!(
                    "The downloaded {} didn't match its checksum, so Flare deleted it. Try the download again.",
                    file.file
                )));
            }
        }
        Ok(())
    }
    /// Moves the verified files into place. Call with `jobs` locked.
    fn install(&self, model: &CatalogModel) -> Result<(), Stop> {
        let dir = self.model_dir(&model.id);
        for file in model.files() {
            if self.file_done(model, file) {
                continue;
            }
            std::fs::create_dir_all(&dir)
                .and_then(|()| std::fs::rename(self.partial(model, file), dir.join(&file.file)))
                .map_err(|_| {
                    Stop::Failed("Flare couldn't save the model. Check your free storage.".into())
                })?;
        }
        exclude_from_backup(&dir);
        Ok(())
    }

    /// Fetches `file` into `part`, resuming from what is there and retrying
    /// with backoff. Never writes past the catalog size.
    async fn fetch(
        &self,
        model: &CatalogModel,
        file: &CatalogFile,
        part: &Path,
        control: &AtomicU8,
        meter: &mut Meter,
    ) -> Result<(), Stop> {
        let mut failures = 0;
        loop {
            let before = Self::file_len(part);
            match self.attempt(model, file, part, control, meter).await {
                Ok(()) => return Ok(()),
                Err(Attempt::Stop(stop)) => return Err(stop),
                Err(Attempt::Retry(reason)) => {
                    if Self::file_len(part) > before {
                        failures = 0;
                    }
                    failures += 1;
                    if failures > self.retry.attempts {
                        return Err(Stop::Failed(reason));
                    }
                    let delay = self.retry.base * 2u32.pow(failures - 1);
                    let deadline = Instant::now() + delay;
                    while Instant::now() < deadline {
                        let signal = control.load(Ordering::SeqCst);
                        if signal != RUN {
                            return Err(Stop::Paused(signal));
                        }
                        tokio::time::sleep(Duration::from_millis(50).min(delay)).await;
                    }
                }
            }
        }
    }

    async fn attempt(
        &self,
        model: &CatalogModel,
        file: &CatalogFile,
        part: &Path,
        control: &AtomicU8,
        meter: &mut Meter,
    ) -> Result<(), Attempt> {
        let io_failed = |_| {
            Attempt::Stop(Stop::Failed(
                "Flare couldn't write the download. Check your free storage.".into(),
            ))
        };
        let mut have = Self::file_len(part);
        if have > file.bytes {
            std::fs::remove_file(part).map_err(io_failed)?;
            have = 0;
        }
        if have == file.bytes {
            return Ok(());
        }
        let offline =
            "Flare lost its connection while downloading. Check your connection and resume.";
        let mut request = self.client.get(&file.url);
        if have > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={have}-"));
        }
        let mut response = request
            .send()
            .await
            .map_err(|_| Attempt::Retry(offline.into()))?;
        let status = response.status();
        let append = match status.as_u16() {
            206 => {
                let range = response
                    .headers()
                    .get(reqwest::header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_content_range);
                if range != Some((have, file.bytes)) {
                    // The server sent a different slice than asked; start over.
                    std::fs::remove_file(part).map_err(io_failed)?;
                    return Err(Attempt::Retry(offline.into()));
                }
                true
            }
            200 => {
                if response.content_length().is_some_and(|n| n != file.bytes) {
                    return Err(Attempt::Stop(Stop::Failed(format!(
                        "The download server sent a different {} than Flare expected.",
                        file.file
                    ))));
                }
                false
            }
            // Asked past the end: the partial is wrong; start it again.
            416 => {
                std::fs::remove_file(part).map_err(io_failed)?;
                return Err(Attempt::Retry(offline.into()));
            }
            429 | 500..=599 => {
                return Err(Attempt::Retry(format!(
                    "The download server is busy (HTTP {}). Try again in a little while.",
                    status.as_u16()
                )))
            }
            code => {
                return Err(Attempt::Stop(Stop::Failed(format!(
                    "The download server refused the request (HTTP {code})."
                ))))
            }
        };
        let mut out = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(part)
            .await
            .map_err(io_failed)?;
        if !append {
            have = 0;
        }
        let base = self.have(model) - Self::file_len(part).min(file.bytes);
        loop {
            let signal = control.load(Ordering::SeqCst);
            if signal != RUN {
                out.flush().await.map_err(io_failed)?;
                return Err(Attempt::Stop(Stop::Paused(signal)));
            }
            let chunk = match response.chunk().await {
                Ok(Some(chunk)) => chunk,
                Ok(None) => break,
                Err(_) => {
                    out.flush().await.map_err(io_failed)?;
                    return Err(Attempt::Retry(offline.into()));
                }
            };
            if have + chunk.len() as u64 > file.bytes {
                drop(out);
                let _ = std::fs::remove_file(part);
                return Err(Attempt::Stop(Stop::Failed(format!(
                    "The download server sent more of {} than Flare expected.",
                    file.file
                ))));
            }
            out.write_all(&chunk).await.map_err(io_failed)?;
            have += chunk.len() as u64;
            if let Some(speed) = meter.add(chunk.len() as u64) {
                (self.emit)(&Progress {
                    id: model.id.clone(),
                    state: DownloadState::Downloading,
                    received: base + have,
                    total: model.bytes(),
                    bytes_per_sec: speed,
                    message: None,
                });
            }
        }
        out.flush().await.map_err(io_failed)?;
        out.sync_all().await.map_err(io_failed)?;
        if have == file.bytes {
            Ok(())
        } else {
            Err(Attempt::Retry(offline.into()))
        }
    }

    pub fn pause(&self, id: &str) {
        if let Some(control) = self.jobs.lock().unwrap().get(id) {
            // A cancel that is still stopping the download wins.
            let _ = control.compare_exchange(RUN, PAUSE, Ordering::SeqCst, Ordering::SeqCst);
        }
    }
    /// Stops the download and deletes what it fetched.
    pub fn cancel(&self, id: &str) -> Result<(), String> {
        let model = self.model(id)?.clone();
        let jobs = self.jobs.lock().unwrap();
        if let Some(control) = jobs.get(id) {
            control.store(CANCEL, Ordering::SeqCst);
        } else {
            // Not running: drop leftovers from a paused or earlier download.
            // `jobs` stays locked, so no download starts on them meanwhile.
            self.discard_partials(&model);
            // The download may have finished just before the tap.
            let state = match self.installed(id) {
                Some(_) => DownloadState::Installed,
                None => DownloadState::Cancelled,
            };
            self.publish(self.progress(&model, state, 0.0, None));
        }
        Ok(())
    }
    /// Call with `jobs` locked.
    fn discard_partials(&self, model: &CatalogModel) {
        #[cfg(test)]
        if let Some(hook) = &*self.before_discard.lock().unwrap() {
            hook();
        }
        for f in model.files() {
            let _ = std::fs::remove_file(self.partial(model, f));
        }
    }

    /// If the model's folder is a link, removes the link. Desk never makes one,
    /// so the files behind it are the user's.
    fn unlink_dir(&self, model: &CatalogModel) -> std::io::Result<()> {
        let dir = self.model_dir(&model.id);
        match std::fs::symlink_metadata(&dir) {
            // Windows removes a link to a folder as a folder.
            Ok(m) if m.is_symlink() && cfg!(windows) => std::fs::remove_dir(dir),
            Ok(m) if m.is_symlink() => std::fs::remove_file(dir),
            _ => Ok(()),
        }
    }
    /// Deletes the files Desk downloaded for a model, and nothing else.
    pub fn delete(&self, id: &str) -> Result<(), String> {
        let model = self.model(id)?.clone();
        // Held to the end, so no download or check starts on vanishing files.
        let jobs = self.jobs.lock().unwrap();
        if let Some(control) = jobs.get(id) {
            control.store(CANCEL, Ordering::SeqCst);
            return Err("Wait for the download to stop, then delete the model.".into());
        }
        self.not_checking(id)?;
        self.discard_partials(&model);
        let dir = self.model_dir(id);
        self.unlink_dir(&model)
            .and_then(|()| {
                // By name, never the whole folder: the user may keep files there.
                for file in model.files() {
                    remove_if_there(&dir.join(&file.file))?;
                }
                remove_if_there(&dir.join(DAMAGED_FILE))
            })
            .map_err(|_| "Flare couldn't delete the model files.")?;
        // Fails, as it should, when something else is left in it.
        let _ = std::fs::remove_dir(&dir);
        self.status.lock().unwrap().remove(id);
        self.damaged.lock().unwrap().remove(id);
        self.intact.lock().unwrap().remove(id);
        Ok(())
    }

    #[cfg_attr(desktop, allow(dead_code))]
    /// The app is leaving the foreground: iOS suspends it and drops its
    /// sockets, so stop cleanly now and keep what was fetched.
    pub fn suspend(&self) {
        let jobs = self.jobs.lock().unwrap();
        let mut suspended = self.suspended.lock().unwrap();
        for (id, control) in jobs.iter() {
            if control.load(Ordering::SeqCst) == RUN {
                control.store(SUSPEND, Ordering::SeqCst);
                suspended.push(id.clone());
            }
        }
    }
    #[cfg_attr(desktop, allow(dead_code))]
    /// Back in the foreground: resume what `suspend` stopped.
    pub fn resume_suspended(self: &Arc<Self>) {
        let ids = std::mem::take(&mut *self.suspended.lock().unwrap());
        let this = self.clone();
        tauri::async_runtime::spawn(async move {
            for id in ids {
                // The stopped job may still be flushing; wait for it to end.
                for _ in 0..100 {
                    if !this.jobs.lock().unwrap().contains_key(&id) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                if let Err(message) = this.start(&id) {
                    if let Ok(model) = this.model(&id) {
                        let model = model.clone();
                        this.publish(this.progress(
                            &model,
                            DownloadState::Failed,
                            0.0,
                            Some(message),
                        ));
                    }
                }
            }
        });
    }
    #[cfg(test)]
    pub fn control(&self, id: &str) -> Option<Arc<AtomicU8>> {
        self.jobs.lock().unwrap().get(id).cloned()
    }
    #[cfg(test)]
    pub fn register(&self, id: &str) -> Arc<AtomicU8> {
        let control = Arc::new(AtomicU8::new(RUN));
        self.jobs.lock().unwrap().insert(id.into(), control.clone());
        control
    }
}

/// Keeps damaged catalog models out of the engine, and checks a catalog model
/// the engine fails to load. Files the user chose have no known checksum, so
/// they always pass through untouched.
pub struct CatalogGuard(pub Arc<Downloads>);
impl crate::runtime::LoadGuard for CatalogGuard {
    fn refuse(&self, files: &ModelFiles) -> Option<String> {
        [&files.model, &files.tokenizer]
            .into_iter()
            .filter_map(|path| self.0.owner(path))
            .find_map(|(model, file)| {
                let bad = self.0.damaged_files(model);
                if bad.contains(&file) {
                    Some(format!(
                        "{} Open Settings and choose Download again.",
                        Downloads::damage_message(model, &bad)
                    ))
                } else if !self.0.file_done(model, file) {
                    Some(format!(
                        "{} isn't fully downloaded. Finish the download in Settings.",
                        model.name
                    ))
                } else {
                    None
                }
            })
    }
    fn load_failed(&self, files: &ModelFiles) -> Option<String> {
        let mut started = false;
        for path in [&files.model, &files.tokenizer] {
            let Some((model, _)) = self.0.owner(path) else {
                continue;
            };
            let known_good = self.0.intact.lock().unwrap().contains(&model.id);
            started |= !known_good && self.0.check(&model.id).is_ok();
        }
        started.then(|| {
            "Flare is checking the model's files for damage. Open Settings to see the result."
                .into()
        })
    }
}

enum Attempt {
    Retry(String),
    Stop(Stop),
}

/// `bytes start-end/total` → (start, total), only when the slice runs to the end.
fn parse_content_range(value: &str) -> Option<(u64, u64)> {
    let (range, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let (start, end, total) = (
        start.parse().ok()?,
        end.parse::<u64>().ok()?,
        total.parse().ok()?,
    );
    (end + 1 == total && start <= end).then_some((start, total))
}

/// Deletes a file, or a link without touching what it points to.
fn remove_if_there(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}
/// SHA-256 of a file. `step` gets the size of each chunk read and returns
/// whether to go on; `None` means it stopped.
fn hash_file(path: &Path, mut step: impl FnMut(u64) -> bool) -> std::io::Result<Option<String>> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
        if !step(n as u64) {
            return Ok(None);
        }
    }
    let digest = hasher.finalize();
    Ok(Some(digest.iter().map(|b| format!("{b:02x}")).collect()))
}

/// Throttles progress events and smooths the speed readout.
struct Meter {
    last: Instant,
    bytes: u64,
    speed: f64,
}
impl Meter {
    fn new() -> Self {
        Self {
            last: Instant::now(),
            bytes: 0,
            speed: 0.0,
        }
    }
    fn add(&mut self, bytes: u64) -> Option<f64> {
        self.bytes += bytes;
        let elapsed = self.last.elapsed();
        if elapsed < Duration::from_millis(250) {
            return None;
        }
        let now = self.bytes as f64 / elapsed.as_secs_f64();
        self.speed = if self.speed == 0.0 {
            now
        } else {
            self.speed * 0.7 + now * 0.3
        };
        self.bytes = 0;
        self.last = Instant::now();
        Some(self.speed)
    }
}

/// Downloaded models can be fetched again, so keep them out of iCloud and
/// device backups (Apple's storage guidelines for re-downloadable data).
#[cfg(target_os = "ios")]
pub fn exclude_from_backup(path: &Path) {
    use objc2::{class, msg_send, rc::autoreleasepool, runtime::AnyObject};
    let Ok(path) = std::ffi::CString::new(path.to_string_lossy().as_bytes()) else {
        return;
    };
    autoreleasepool(|_| unsafe {
        let string: *mut AnyObject =
            msg_send![class!(NSString), stringWithUTF8String: path.as_ptr()];
        let key: *mut AnyObject = msg_send![class!(NSString), stringWithUTF8String: c"NSURLIsExcludedFromBackupKey".as_ptr()];
        if string.is_null() || key.is_null() {
            return;
        }
        let url: *mut AnyObject = msg_send![class!(NSURL), fileURLWithPath: string];
        let yes: *mut AnyObject = msg_send![class!(NSNumber), numberWithBool: true];
        if url.is_null() || yes.is_null() {
            return;
        }
        let _: bool = msg_send![url, setResourceValue: yes, forKey: key, error: std::ptr::null_mut::<*mut AnyObject>()];
    });
}
#[cfg(not(target_os = "ios"))]
pub fn exclude_from_backup(_: &Path) {}

#[cfg(test)]
#[path = "models_tests.rs"]
mod models_tests;
